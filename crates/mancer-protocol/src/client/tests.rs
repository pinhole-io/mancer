use super::*;
use crate::codec::{ClientFrame, decode_client_frame, encode_error, encode_event, encode_result};
use crate::error::CODE_METHOD;
use crate::message::{
    BotPresence, BotVmMode, MemoryMarker, RequestSource, ServerNotice, SessionStarted, ToolKind,
};
use crate::socket::prepare_socket_dir;
use std::io::BufReader;
use std::os::unix::net::UnixListener;

#[test]
fn client_receives_typed_events_and_bot_summaries() -> Result<(), ProtocolError> {
    let dir = std::env::temp_dir().join(format!("mancer-protocol-{}", std::process::id()));
    prepare_socket_dir(&dir)?;
    let path = dir.join("test.sock");
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).map_err(|source| ProtocolError::Io {
        path: path.clone(),
        source,
    })?;
    let server = std::thread::spawn(move || serve_one(listener));
    let client = Arc::new(Client::connect(&path)?);
    let started = client.session_start()?;
    assert_eq!(started.session_id.as_str(), "s-1");
    assert_eq!(started.project, "/tmp/work");

    let target = TurnSource::Agent {
        agent: "harn".to_string(),
        thread_id: "t-1".to_string(),
    };
    let waiter = Arc::clone(&client);
    let wait = std::thread::spawn(move || wait_for_event(&waiter));
    client.prompt(&started.session_id, &target, "hello")?;
    let notice = wait.join().map_err(|_| ProtocolError::Stopped)??;
    match notice {
        ServerNotice::Assistant { source, text } => {
            assert_eq!(source, target);
            assert_eq!(text, "hello back");
        }
        other => {
            return Err(ProtocolError::Message(format!(
                "unexpected event {other:?}"
            )));
        }
    }

    let approvals = client.approvals(&started.session_id)?;
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0].title, "Run cargo test");

    let bots = client.bots(&started.session_id)?;
    assert_eq!(bots.len(), 1);
    assert_eq!(bots[0].config.id.as_str(), "qa-1");

    client.cancel(&started.session_id, &target)?;
    drop(client);
    server.join().map_err(|_| ProtocolError::Stopped)??;
    let _ = std::fs::remove_file(&path);
    Ok(())
}

fn wait_for_event(client: &Client) -> Result<ServerNotice, ProtocolError> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if let Some(notice) = client.wait_event(Duration::from_millis(200))? {
            return Ok(notice);
        }
    }
    Err(ProtocolError::Message(
        "timed out waiting for an event".to_string(),
    ))
}

fn serve_one(listener: UnixListener) -> Result<(), ProtocolError> {
    let (stream, _) = listener.accept().map_err(|source| ProtocolError::Io {
        path: std::path::PathBuf::from("socket"),
        source,
    })?;
    let mut write = stream.try_clone().map_err(|source| ProtocolError::Io {
        path: std::path::PathBuf::from("socket"),
        source,
    })?;
    let mut read = BufReader::new(stream);
    loop {
        let bytes = match read_frame(&mut read) {
            Ok(bytes) => bytes,
            Err(ProtocolError::Disconnected) => return Ok(()),
            Err(error) => return Err(error),
        };
        match decode_client_frame(&bytes) {
            ClientFrame::Start { id } => {
                let started = SessionStarted {
                    session_id: SessionId::new("s-1")?,
                    project: "/tmp/work".to_string(),
                };
                write_frame(&mut write, &encode_result(id, &started)?)?;
            }
            ClientFrame::Prompt { id, target, .. } => {
                let notice = ServerNotice::Assistant {
                    source: target.clone(),
                    text: "hello back".to_string(),
                };
                write_frame(&mut write, &encode_event(&notice)?)?;
                write_frame(
                    &mut write,
                    &encode_event(&ServerNotice::Memory {
                        source: target,
                        marker: MemoryMarker::Saved,
                        text: "memory saved".to_string(),
                    })?,
                )?;
                write_frame(&mut write, &encode_result(id, &json!({}))?)?;
            }
            ClientFrame::ApprovalList { id, .. } => {
                let list = ApprovalList {
                    approvals: vec![PermissionRequest {
                        id: RequestId::new("req-1")?,
                        source: RequestSource::Chief {
                            thread_id: "main".to_string(),
                        },
                        kind: ToolKind::Execute,
                        title: "Run cargo test".to_string(),
                        command: Some("cargo test".to_string()),
                        path: None,
                        project: Some("/tmp/work".to_string()),
                        resource: None,
                        input: "cargo test".to_string(),
                        expires_unix: Some(1_700_000_000),
                        requires_human: false,
                    }],
                };
                write_frame(&mut write, &encode_result(id, &list)?)?;
            }
            ClientFrame::BotList { id, .. } => {
                let list = BotList {
                    bots: vec![BotSummary {
                        config: BotConfig {
                            id: BotId::new("qa-1")?,
                            name: "QA".to_string(),
                            role_prompt: "Test".to_string(),
                            vm_mode: BotVmMode::Browser,
                            model: "gpt-5".to_string(),
                            thinking: "low".to_string(),
                            profile_id: None,
                            credential_aliases: Vec::new(),
                            project: None,
                        },
                        presence: BotPresence::Idle,
                    }],
                };
                write_frame(&mut write, &encode_result(id, &list)?)?;
            }
            ClientFrame::Cancel { id, .. } => {
                write_frame(&mut write, &encode_result(id, &json!({}))?)?;
                return Ok(());
            }
            ClientFrame::Reject { id, code, message } => {
                write_frame(&mut write, &encode_error(id, code, &message)?)?;
            }
            other => {
                let id = frame_id(&other);
                write_frame(
                    &mut write,
                    &encode_error(id, CODE_METHOD, "unknown method")?,
                )?;
            }
        }
    }
}

fn frame_id(frame: &ClientFrame) -> Option<u64> {
    match frame {
        ClientFrame::Start { id }
        | ClientFrame::Prompt { id, .. }
        | ClientFrame::Cancel { id, .. }
        | ClientFrame::Decide { id, .. }
        | ClientFrame::Answer { id, .. }
        | ClientFrame::ApprovalList { id, .. }
        | ClientFrame::QuestionList { id, .. }
        | ClientFrame::Threads { id, .. }
        | ClientFrame::Open { id, .. }
        | ClientFrame::Models { id, .. }
        | ClientFrame::Model { id, .. }
        | ClientFrame::Thinking { id, .. }
        | ClientFrame::Paths { id, .. }
        | ClientFrame::Delete { id, .. }
        | ClientFrame::Clear { id, .. }
        | ClientFrame::ServiceList { id, .. }
        | ClientFrame::ServiceLogs { id, .. }
        | ClientFrame::ServiceStart { id, .. }
        | ClientFrame::ServiceStop { id, .. }
        | ClientFrame::ServiceRestart { id, .. }
        | ClientFrame::ServicePersist { id, .. }
        | ClientFrame::ServiceSet { id, .. }
        | ClientFrame::ReviewList { id, .. }
        | ClientFrame::ReviewDiff { id, .. }
        | ClientFrame::ReviewAccept { id, .. }
        | ClientFrame::ReviewToss { id, .. }
        | ClientFrame::JobList { id, .. }
        | ClientFrame::JobRun { id, .. }
        | ClientFrame::JobPause { id, .. }
        | ClientFrame::JobResume { id, .. }
        | ClientFrame::JobSave { id, .. }
        | ClientFrame::JobRemove { id, .. }
        | ClientFrame::BotList { id, .. }
        | ClientFrame::BotSave { id, .. }
        | ClientFrame::BotDelete { id, .. }
        | ClientFrame::BotWake { id, .. }
        | ClientFrame::BotPause { id, .. }
        | ClientFrame::BotLiveView { id, .. }
        | ClientFrame::BotReleaseTakeover { id, .. }
        | ClientFrame::ConfigGet { id, .. }
        | ClientFrame::ConfigSet { id, .. }
        | ClientFrame::FeaturesGet { id, .. }
        | ClientFrame::FeaturesSet { id, .. }
        | ClientFrame::PermissionsGet { id, .. }
        | ClientFrame::PermissionsSet { id, .. }
        | ClientFrame::RulesList { id, .. }
        | ClientFrame::RulesPut { id, .. }
        | ClientFrame::RulesDelete { id, .. }
        | ClientFrame::SetupStatus { id, .. }
        | ClientFrame::SetupSaveKey { id, .. }
        | ClientFrame::FsList { id, .. }
        | ClientFrame::FsRead { id, .. }
        | ClientFrame::FsWrite { id, .. }
        | ClientFrame::TerminalOpen { id, .. }
        | ClientFrame::TerminalWrite { id, .. }
        | ClientFrame::TerminalResize { id, .. }
        | ClientFrame::TerminalClose { id, .. }
        | ClientFrame::GitRepos { id, .. }
        | ClientFrame::GitStatus { id, .. }
        | ClientFrame::GitStage { id, .. }
        | ClientFrame::GitUnstage { id, .. }
        | ClientFrame::GitDiscard { id, .. }
        | ClientFrame::GitDiff { id, .. }
        | ClientFrame::GitCommit { id, .. }
        | ClientFrame::GitSync { id, .. }
        | ClientFrame::GitFetch { id, .. }
        | ClientFrame::GitPull { id, .. }
        | ClientFrame::GitPush { id, .. }
        | ClientFrame::GitBranches { id, .. }
        | ClientFrame::GitCheckout { id, .. }
        | ClientFrame::GitGraph { id, .. }
        | ClientFrame::GitGenerateCommitMessage { id, .. }
        | ClientFrame::ThreadLog { id, .. }
        | ClientFrame::ThreadRewind { id, .. }
        | ClientFrame::ThreadComment { id, .. }
        | ClientFrame::ThreadMount { id, .. }
        | ClientFrame::WorktreeGet { id, .. }
        | ClientFrame::WorktreeCleanup { id, .. } => Some(*id),
        ClientFrame::Reject { id, .. } => *id,
    }
}

#[test]
fn service_set_round_trips_the_restart_policy() -> Result<(), ProtocolError> {
    let dir = std::env::temp_dir().join(format!("mancer-protocol-set-{}", std::process::id()));
    prepare_socket_dir(&dir)?;
    let path = dir.join("test.sock");
    let _ = std::fs::remove_file(&path);
    let io = |source| ProtocolError::Io {
        path: path.clone(),
        source,
    };
    let listener = UnixListener::bind(&path).map_err(io)?;
    let server = std::thread::spawn(move || -> Result<(), ProtocolError> {
        let io = |source| ProtocolError::Io {
            path: std::path::PathBuf::from("socket"),
            source,
        };
        let (stream, _) = listener.accept().map_err(io)?;
        let mut write = stream.try_clone().map_err(io)?;
        let mut read = BufReader::new(stream);
        let bytes = read_frame(&mut read)?;
        let ClientFrame::ServiceSet {
            id,
            service_id,
            restart,
            ..
        } = decode_client_frame(&bytes)
        else {
            return Err(ProtocolError::Message("expected service/set".to_string()));
        };
        let row = ServiceStatus {
            id: service_id,
            name: "api".to_string(),
            state: "running".to_string(),
            port: 41000,
            on_crash: "report".to_string(),
            restart,
        };
        write_frame(&mut write, &encode_result(id, &row)?)?;
        let _ = read_frame(&mut read);
        Ok(())
    });
    let client = Client::connect(&path)?;
    let session = SessionId::new("s-1")?;
    let row = client.service_set(&session, "local/api", ServiceRestart::Never)?;
    assert_eq!(row.id, "local/api");
    assert_eq!(row.restart, ServiceRestart::Never);
    drop(client);
    server.join().map_err(|_| ProtocolError::Stopped)??;
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
