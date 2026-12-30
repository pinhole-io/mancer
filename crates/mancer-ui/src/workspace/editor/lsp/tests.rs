use std::cell::RefCell;

use gpui_kit::component::Rope;
use gpui_kit::component::input::Lsp;

use super::document::DocHandle;
use super::*;

const ALL: Features = Features {
    servers: true,
    completion: true,
    actions: true,
    hover: true,
    definition: true,
};

fn fake(servers: &mut Servers, folder: &str, program: &str, args: &'static [&'static str]) {
    let spec: &'static ServerSpec = Box::leak(Box::new(ServerSpec {
        program: "fake",
        args,
    }));
    servers.found.insert(
        (folder.to_string(), "rust"),
        Some((spec, PathBuf::from(program))),
    );
}

fn frame(body: &str) -> String {
    format!(
        "printf 'Content-Length: {}\\r\\n\\r\\n%s' '{body}'; ",
        body.len()
    )
}

/// A server that answers `initialize`, publishes one diagnostic, and answers request 2.
fn script(uri: &str) -> &'static [&'static str] {
    let init = r#"{"jsonrpc":"2.0","id":1,"result":{"capabilities":{"hoverProvider":true,"completionProvider":{}}}}"#;
    let diag = format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{{"uri":"{uri}","diagnostics":[{{"range":{{"start":{{"line":0,"character":0}},"end":{{"line":0,"character":1}}}},"message":"bad"}}]}}}}"#
    );
    let answer = r#"{"jsonrpc":"2.0","id":2,"result":"answered"}"#;
    let script = format!(
        "{}{}while IFS= read -r header; do \
         len=$(printf %s \"$header\" | tr -dc 0-9); read -r blank; \
         body=$(dd bs=1 count=\"$len\" 2>/dev/null); \
         case \"$body\" in *textDocument/hover*) {};; esac; done",
        frame(init),
        frame(&diag),
        frame(answer)
    );
    Box::leak(Box::new(["-c", &*script.leak()]))
}

fn running(name: &str) -> (Servers, PathBuf, Started) {
    let root = std::env::temp_dir().join(format!("mancer-fake-lsp-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let folder = root.to_str().unwrap();
    let mut servers = Servers::default();
    fake(
        &mut servers,
        folder,
        "/bin/sh",
        script(&file_uri(&root.join("a.rs"))),
    );
    servers.set_enabled(true);
    let mut started = servers
        .sync(folder, "a.rs", "rust", "x".to_string())
        .unwrap();
    let Some(ServerEvent::Ready(capabilities)) = started.events.blocking_recv() else {
        panic!("expected the server to start");
    };
    servers.ready(&started.key, capabilities);
    (servers, root, started)
}

#[test]
fn servers_stay_off_until_enabled() {
    let mut servers = Servers::default();
    fake(&mut servers, "/work", "/bin/false", &[]);
    assert_eq!(servers.state("/work", "rust"), ServerState::Off);
    assert!(
        servers
            .sync("/work", "a.rs", "rust", String::new())
            .is_none()
    );
    assert!(servers.processes.is_empty());
}

#[test]
fn an_enabled_server_sends_diagnostics() {
    let (mut servers, root, mut started) = running("diagnostics");
    let Some(ServerEvent::Diagnostics(published)) = started.events.blocking_recv() else {
        panic!("expected diagnostics");
    };
    assert_eq!(
        servers.target(&started.key, &published),
        Some(("a.rs", "x"))
    );
    servers.remember(&started.key, &published);
    assert_eq!(servers.documents["a.rs"].diagnostics.len(), 1);
    servers.close("a.rs");
    assert!(!servers.is_live(&started.key));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_request_sends_the_latest_text_and_gets_its_reply() {
    let (servers, root, started) = running("request");
    let shared: SharedServers = Rc::new(RefCell::new(servers));
    let doc = DocHandle::open(&shared, "a.rs").unwrap();
    let text = Rope::from("xy");
    let request = doc
        .request(&text, "textDocument/hover", |_| doc.at(&text, 1))
        .unwrap();
    assert!(doc.holds(&text));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let reply = runtime
        .block_on(async { tokio::time::timeout(std::time::Duration::from_secs(10), request).await })
        .unwrap();
    assert_eq!(reply, Ok(json!("answered")));
    shared.borrow_mut().set_enabled(false);
    assert!(!shared.borrow().is_live(&started.key));
    assert!(
        doc.request(&text, "textDocument/hover", |_| json!({}))
            .is_err()
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn only_enabled_and_supported_providers_attach() {
    let (servers, root, _started) = running("attach");
    let shared: SharedServers = Rc::new(RefCell::new(servers));
    let navigate: definition::Navigate = Rc::new(|_, _, _| {});
    let hover: hover::ShowHover = Rc::new(|_, _| {});
    let mut lsp = Lsp::default();
    attach(
        &mut lsp,
        &shared,
        "a.rs",
        ALL,
        navigate.clone(),
        hover.clone(),
    );
    assert!(lsp.hover_provider.is_some() && lsp.completion_provider.is_some());
    assert!(lsp.definition_provider.is_none() && lsp.code_action_providers.is_empty());
    let no_hover = Features {
        hover: false,
        ..ALL
    };
    attach(
        &mut lsp,
        &shared,
        "a.rs",
        no_hover,
        navigate.clone(),
        hover.clone(),
    );
    assert!(lsp.hover_provider.is_none() && lsp.completion_provider.is_some());
    attach(
        &mut lsp,
        &shared,
        "a.rs",
        Features::default(),
        navigate,
        hover,
    );
    assert!(lsp.completion_provider.is_none());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_missing_program_is_reported_as_failed() {
    let mut servers = Servers::default();
    fake(&mut servers, "/tmp", "/nonexistent/fake", &[]);
    servers.set_enabled(true);
    assert!(
        servers
            .sync("/tmp", "a.rs", "rust", String::new())
            .is_none()
    );
    assert_eq!(servers.state("/tmp", "rust"), ServerState::Failed("fake"));
    servers.retry("/tmp", "rust");
    assert_eq!(servers.state("/tmp", "rust"), ServerState::Starting("fake"));
    servers.set_enabled(false);
    assert_eq!(servers.state("/tmp", "rust"), ServerState::Off);
}

/// Install the fake server for Rust files in `folder`.
pub(crate) fn install_fake(servers: &SharedServers, folder: &Path) {
    let uri = file_uri(&folder.join("a.rs"));
    fake(
        &mut servers.borrow_mut(),
        folder.to_str().unwrap(),
        "/bin/sh",
        script(&uri),
    );
}
