//! Socket accept loop, one session, and the prompt path.

mod desk;
mod dispatch;
mod hub;
mod mcp_sessions;
mod socket;
mod turn;

pub(crate) use hub::Hub;
pub(crate) use socket::serve;

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};

    use super::desk::{DeskCall, open_folder, shown_preview};
    use super::hub::Hub;
    use super::mcp_sessions::McpSessions;
    use super::turn::{
        DYNAMIC_PROMPT_BYTES, choose_context, decide_permission, desk_owns_mcp, dynamic_context,
        kind_for, memory_preamble, permission_title, wait_for_decision,
    };
    use harn::runtime::ToolAsk;
    use mancer_acp::PermissionAsk;
    use mancer_lua::{InMemoryStore, MemoryStore, Runtime};
    use mancer_protocol::{Decision, MAX_FRAME_BYTES, ToolKind};

    use crate::agents::Roster;
    use crate::jobs::JobHost;
    use crate::mcp::SessionDesk;

    #[test]
    fn an_empty_dynamic_prompt_is_not_primed() {
        assert!(dynamic_context("").is_none());
        assert!(dynamic_context("   \n").is_none());
    }

    #[test]
    fn porque_context_is_a_reference_not_this_conversation() {
        let markdown = "\
### Retrieved memory and goals

**Retrieval degraded:** `none`

## Recent conversation

**User:** Whats this project?

**Assistant:** I can't see any project files.
";
        let primed = dynamic_context(markdown).expect("primed");
        assert!(primed.contains("This block is a retrieved reference."));
        assert!(
            primed.contains(
                "Do not assume the workspace, the files, or this thread from this block."
            )
        );
        assert!(!primed.contains("## Recent conversation"));
        assert!(primed.contains("## Stored turns (reference only)"));
        assert!(primed.contains("They are not the messages in this thread."));
        assert!(primed.contains("**User:** Whats this project?"));
        let prompt = format!("{primed}\n\nWhats this project?");
        assert_eq!(mancer_acp::strip_memory(&prompt), "Whats this project?");
    }

    #[test]
    fn a_dynamic_prompt_is_capped_and_wraps_the_typed_text() {
        let primed = dynamic_context(&"x".repeat(70_000)).expect("a prompt");
        assert!(primed.starts_with(mancer_acp::MEMORY_OPEN));
        assert!(primed.ends_with(mancer_acp::MEMORY_CLOSE));
        let body = primed
            .split_once("The text after this block is the user request.")
            .expect("notice")
            .1
            .trim_end_matches(mancer_acp::MEMORY_CLOSE)
            .trim();
        assert_eq!(body.len(), DYNAMIC_PROMPT_BYTES);
        assert!(primed.contains("This block is a retrieved reference."));
        let prompt = format!("{primed}\n\nWhats my name?\nline two");
        assert_eq!(
            mancer_acp::strip_memory(&prompt),
            "Whats my name?\nline two"
        );
    }

    #[test]
    fn an_empty_engine_primes_nothing() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let memory = InMemoryStore::default();
        let chosen = choose_context(
            &None,
            runtime.handle(),
            &memory,
            "window",
            "thread-a",
            "hi",
            false,
        );
        assert!(chosen.is_none());
        assert_eq!(memory.recall("window", "hi"), "");
        let skipped = choose_context(
            &None,
            runtime.handle(),
            &memory,
            "window",
            "thread-a",
            "hi",
            true,
        );
        assert!(skipped.is_none());
    }

    #[test]
    fn a_memory_preamble_round_trips_to_the_typed_text() {
        let block = memory_preamble("Nick");
        let prompt = format!("{block}\n\nWhats my name?\nline two");
        assert_eq!(
            mancer_acp::strip_memory(&prompt),
            "Whats my name?\nline two"
        );
        assert_eq!(shown_preview(&prompt), "Whats my name?\nline two");
        assert_eq!(shown_preview(""), "New thread");
    }

    #[test]
    fn a_system_block_is_removed_from_the_preview() {
        let prompt = mancer_acp::wrap_system(
            "Desk rule.",
            &format!("{block}\n\nWhats my name?", block = memory_preamble("Nick")),
        );
        assert!(prompt.starts_with(mancer_acp::SYSTEM_OPEN));
        assert_eq!(shown_preview(&prompt), "Whats my name?");
        assert_eq!(
            mancer_acp::strip_system(&mancer_acp::wrap_system("Desk rule.", "typed")),
            "typed"
        );
    }

    #[test]
    fn a_new_thread_uses_a_directory_and_rejects_the_root() {
        let project = std::env::temp_dir();
        let opened = open_folder(&project, None, None).expect("project");
        assert!(opened.is_dir());
        let kept = open_folder(&project, Some("t1"), Some("/missing")).expect("existing");
        assert_eq!(kept, project);
        assert!(open_folder(&project, None, Some("/")).is_err());
        assert!(open_folder(&project, None, Some("/no/such/mancer-folder")).is_err());
    }

    #[test]
    fn a_delete_keeps_the_open_agent() {
        let open = DeskCall::Open {
            agent: Some("claude-code".to_string()),
            thread_id: None,
            folder: None,
        };
        let delete = DeskCall::Delete {
            agent: Some("harn".to_string()),
            thread_id: "h1".to_string(),
        };
        assert!(open.sets_open_agent());
        assert!(!delete.sets_open_agent());
    }

    #[test]
    fn an_older_open_does_not_replace_the_agent() {
        let hub = Hub::new(
            PathBuf::from("/tmp"),
            Arc::new(crate::titles::Titles::open(None)),
        );
        let first = hub.begin_open();
        let second = hub.begin_open();
        hub.finish_open(
            first,
            "harn".to_string(),
            "t1".to_string(),
            PathBuf::from("/tmp"),
        );
        assert!(hub.open_agent().is_empty());
        assert!(hub.open_thread().is_empty());
        hub.finish_open(
            second,
            "claude-code".to_string(),
            "t2".to_string(),
            PathBuf::from("/tmp"),
        );
        assert_eq!(hub.open_agent(), "claude-code");
        assert_eq!(hub.open_thread(), "t2");
        hub.finish_open(
            first,
            "harn".to_string(),
            "t1".to_string(),
            PathBuf::from("/tmp"),
        );
        assert_eq!(hub.open_agent(), "claude-code");
        assert_eq!(hub.open_thread(), "t2");
    }

    #[test]
    fn silence_for_the_timeout_yields_deny() {
        let (tx, rx) = std::sync::mpsc::channel();
        let decision = wait_for_decision(&rx, std::time::Duration::from_millis(30), Decision::Deny);
        drop(tx);
        assert_eq!(decision, Decision::Deny);
    }

    #[test]
    fn an_unknown_tool_name_asks() {
        assert!(kind_for("dispatch", None).is_none());
        assert_eq!(
            kind_for("read", Some("cargo test")),
            Some(ToolKind::Execute)
        );
        assert_eq!(kind_for("grep", None), Some(ToolKind::Read));
    }

    #[test]
    fn the_desk_allows_its_own_mcp_tool() {
        let dir = std::env::temp_dir().join(format!(
            "mancer-own-mcp-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("config dir");
        std::fs::write(
            dir.join("config.lua"),
            "mancer.permissions({ preset = \"strict\", fallback = \"me\", timeout = \"200ms\" })\n",
        )
        .expect("config");
        let runtime =
            Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default())).expect("runtime");
        let hub = Hub::new(
            PathBuf::from("/tmp"),
            Arc::new(crate::titles::Titles::open(None)),
        );
        let project = PathBuf::from("/tmp");
        let started = std::time::Instant::now();
        let owned = decide_permission(
            &runtime,
            &hub,
            &project,
            ask("Approve tool call: mancer_services"),
        );
        assert_eq!(owned, Decision::Allow);
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        assert!(desk_owns_mcp("mancer_automations"));
        assert!(desk_owns_mcp("mcp__mancer__services"));
        let other = decide_permission(&runtime, &hub, &project, ask("Approve tool call: dispatch"));
        assert_eq!(other, Decision::Deny);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_oversized_mcp_ask_is_denied() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let lua = Runtime::open(None, Arc::new(InMemoryStore::default())).expect("lua");
        let jobs = Arc::new(JobHost::open(&lua, None).expect("jobs"));
        let desk = McpSessions {
            roster: Arc::new(Mutex::new(Roster::pending(
                Vec::new(),
                false,
                None,
                PathBuf::from("/tmp"),
                Arc::new(|_ask| Decision::Deny),
                None,
            ))),
            hub: Arc::new(Hub::new(
                PathBuf::from("/tmp"),
                Arc::new(crate::titles::Titles::open(None)),
            )),
            lua: Arc::new(lua),
            memory: Arc::new(InMemoryStore::default()),
            porque: None,
            jobs,
            turn_runtime: runtime.handle().clone(),
            stop: Arc::new(AtomicBool::new(false)),
        };
        let started = std::time::Instant::now();
        let decision = desk.ask_permission(PermissionAsk {
            title: "x".repeat(MAX_FRAME_BYTES + 1),
            kind: ToolKind::Execute,
            command: Some("reviews.open".to_string()),
            paths: Vec::new(),
            allow_id: "allow".to_string(),
            deny_id: "deny".to_string(),
        });
        assert_eq!(decision, Decision::Deny);
        assert!(started.elapsed() < std::time::Duration::from_millis(500));
    }

    fn ask(title: &str) -> PermissionAsk {
        PermissionAsk {
            title: title.to_string(),
            kind: ToolKind::Execute,
            command: None,
            paths: Vec::new(),
            allow_id: "allow".to_string(),
            deny_id: "deny".to_string(),
        }
    }

    #[test]
    fn a_permission_names_the_tool() -> Result<(), String> {
        let title = permission_title(&ToolAsk {
            tool: "dispatch".to_string(),
            detail: "This tool is not in the default read-only set.".to_string(),
            command: None,
            path: None,
        });
        if title != "dispatch: This tool is not in the default read-only set." {
            return Err(title);
        }
        Ok(())
    }
}
