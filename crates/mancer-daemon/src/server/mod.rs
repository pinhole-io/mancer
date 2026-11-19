//! Socket accept loop, one session, and the prompt path.

mod desk;
mod dispatch;
mod hub;
mod mcp_sessions;
mod socket;
mod turn;

pub(crate) use socket::serve;

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::desk::{DeskCall, open_folder, shown_preview};
    use super::hub::Hub;
    use super::turn::{
        DYNAMIC_PROMPT_BYTES, choose_context, dynamic_context, kind_for, memory_preamble,
        permission_title, wait_for_decision,
    };
    use harn::runtime::ToolAsk;
    use mancer_lua::{InMemoryStore, MemoryStore};
    use mancer_protocol::{Decision, ToolKind};

    #[test]
    fn an_empty_dynamic_prompt_is_not_primed() {
        assert!(dynamic_context("").is_none());
        assert!(dynamic_context("   \n").is_none());
    }

    #[test]
    fn a_dynamic_prompt_is_capped_and_wraps_the_typed_text() {
        let primed = dynamic_context(&"x".repeat(70_000)).expect("a prompt");
        assert!(primed.starts_with(mancer_acp::MEMORY_OPEN));
        assert!(primed.ends_with(mancer_acp::MEMORY_CLOSE));
        let inner = primed
            .trim_start_matches(mancer_acp::MEMORY_OPEN)
            .trim_end_matches(mancer_acp::MEMORY_CLOSE)
            .trim();
        assert!(inner.len() <= DYNAMIC_PROMPT_BYTES);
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
        hub.finish_open(first, "harn".to_string(), "t1".to_string());
        assert!(hub.open_agent().is_empty());
        assert!(hub.open_thread().is_empty());
        hub.finish_open(second, "claude-code".to_string(), "t2".to_string());
        assert_eq!(hub.open_agent(), "claude-code");
        assert_eq!(hub.open_thread(), "t2");
        hub.finish_open(first, "harn".to_string(), "t1".to_string());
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
