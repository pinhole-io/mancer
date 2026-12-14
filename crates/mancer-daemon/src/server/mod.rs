//! Multi-client socket server, durable approvals, and concurrent turn execution.

use mancer_protocol::{ServerNotice, cap};

pub(crate) mod approvals;
mod desk;
mod dispatch;
mod hub;
mod mcp_sessions;
mod socket;
mod turn;

pub(crate) use hub::Hub;
pub(crate) use socket::serve;

pub(crate) fn lua_config_event(issues: Vec<String>) -> ServerNotice {
    let issues = issues
        .into_iter()
        .flat_map(|issue| {
            issue
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(cap)
                .collect::<Vec<_>>()
        })
        .collect();
    ServerNotice::LuaConfig { issues }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::approvals::{
        ApprovalSpec, decide_permission, desk_owns_mcp, evaluate_approval_async, wait_for_decision,
    };
    use super::desk::{DeskCall, open_folder, shown_preview};
    use super::hub::Hub;
    use super::mcp_sessions::McpSessions;
    use super::turn::{
        DYNAMIC_PROMPT_BYTES, choose_context, dynamic_context, kind_for, memory_preamble,
        permission_title,
    };
    use harn::runtime::ToolAsk;
    use mancer_acp::PermissionAsk;
    use mancer_lua::{InMemoryStore, MemoryStore, Runtime};
    use mancer_protocol::{
        BotId, Decision, MAX_FRAME_BYTES, OpenTarget, RequestSource, SessionId, ToolKind,
        TurnSource,
    };
    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;

    use crate::agents::Roster;
    use crate::jobs::JobHost;
    use crate::mcp::SessionDesk;

    type TestResult = Result<(), String>;

    fn build_rt() -> Result<tokio::runtime::Runtime, String> {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|err| err.to_string())
    }

    #[test]
    fn an_empty_dynamic_prompt_is_not_primed() {
        assert!(dynamic_context("").is_none());
        assert!(dynamic_context("   \n").is_none());
    }

    #[test]
    fn porque_context_is_a_reference_not_this_conversation() -> TestResult {
        let markdown = "\
### Retrieved memory and goals

**Retrieval degraded:** `none`

## Recent conversation

**User:** Whats this project?

**Assistant:** I can't see any project files.
";
        let primed = dynamic_context(markdown).ok_or_else(|| "missing primed".to_string())?;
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
        Ok(())
    }

    #[test]
    fn a_dynamic_prompt_is_capped_and_wraps_the_typed_text() -> TestResult {
        let primed =
            dynamic_context(&"x".repeat(70_000)).ok_or_else(|| "missing prompt".to_string())?;
        assert!(primed.starts_with(mancer_acp::MEMORY_OPEN));
        assert!(primed.ends_with(mancer_acp::MEMORY_CLOSE));
        let body = primed
            .split_once("The text after this block is the user request.")
            .ok_or_else(|| "missing notice".to_string())?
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
        Ok(())
    }

    #[test]
    fn an_empty_engine_primes_nothing() -> TestResult {
        let runtime = build_rt()?;
        let memory = InMemoryStore::default();
        let source = TurnSource::Agent {
            agent: "harn".to_string(),
            thread_id: "thread-a".to_string(),
        };
        let chosen = choose_context(
            &None,
            runtime.handle(),
            &memory,
            "window:1",
            &source,
            "hi",
            false,
        );
        assert!(chosen.is_none());
        assert_eq!(memory.recall("window:1", "hi"), "");
        let skipped = choose_context(
            &None,
            runtime.handle(),
            &memory,
            "window:1",
            &source,
            "hi",
            true,
        );
        assert!(skipped.is_none());
        Ok(())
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
    fn a_new_thread_uses_a_directory_and_rejects_the_root() -> TestResult {
        let project = std::env::temp_dir();
        let opened = open_folder(&project, None, None)?;
        assert!(opened.is_dir());
        let kept = open_folder(&project, Some("t1"), Some("/missing"))?;
        assert_eq!(kept, project);
        assert!(open_folder(&project, None, Some("/")).is_err());
        assert!(open_folder(&project, None, Some("/no/such/mancer-folder")).is_err());
        Ok(())
    }

    #[test]
    fn a_delete_keeps_the_open_agent() {
        let open = DeskCall::Open {
            target: OpenTarget::Agent {
                agent: Some("claude-code".to_string()),
                thread_id: None,
            },
            folder: None,
            workspace: None,
        };
        let delete = DeskCall::Delete {
            target: TurnSource::Agent {
                agent: "harn".to_string(),
                thread_id: "h1".to_string(),
            },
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
        let decision = wait_for_decision(&rx, Duration::from_millis(30), Decision::Deny);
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
    fn the_desk_allows_its_own_mcp_tool() -> TestResult {
        let rt = build_rt()?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("mancer-own-mcp-{}-{stamp}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
        std::fs::write(
            dir.join("config.lua"),
            "mancer.permissions({ preset = \"strict\", fallback = \"me\", timeout = \"200ms\" })\n",
        )
        .map_err(|err| err.to_string())?;
        let runtime = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
            .map_err(|err| err.to_string())?;
        let hub = Arc::new(Hub::new(
            PathBuf::from("/tmp"),
            Arc::new(crate::titles::Titles::open(None)),
        ));
        let project = PathBuf::from("/tmp");
        let source = RequestSource::Agent {
            agent: "harn".to_string(),
            thread_id: "t1".to_string(),
        };
        let owned = decide_permission(
            &runtime,
            &hub,
            rt.handle(),
            source.clone(),
            &project,
            ask("Approve tool call: mancer_services"),
        );
        assert_eq!(owned, Decision::Allow);
        assert!(desk_owns_mcp("mancer_automations"));
        assert!(desk_owns_mcp("mcp__mancer__services"));
        let other = decide_permission(
            &runtime,
            &hub,
            rt.handle(),
            source,
            &project,
            ask("Approve tool call: dispatch"),
        );
        assert_eq!(other, Decision::Deny);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn requires_human_never_auto_allows_or_persists_allow_always() -> TestResult {
        let rt = build_rt()?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("mancer-human-gate-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
        std::fs::write(
            dir.join("config.lua"),
            "mancer.permissions({ preset = \"trusting\", fallback = \"me\" })\n",
        )
        .map_err(|err| err.to_string())?;
        let runtime = Arc::new(
            Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
                .map_err(|err| err.to_string())?,
        );
        let hub = Arc::new(Hub::new(
            PathBuf::from("/tmp"),
            Arc::new(crate::titles::Titles::open(None)),
        ));

        let (tx, mut rx) = mpsc::channel(64);
        let conn_id = hub.attach_conn(tx, CancellationToken::new());
        hub.start_session(conn_id, 1);
        let started_frame = rt
            .block_on(rx.recv())
            .ok_or_else(|| "missing SessionStarted".to_string())?;
        let started_json: serde_json::Value =
            serde_json::from_slice(&started_frame).map_err(|e| e.to_string())?;
        let sid = SessionId::new(
            started_json["result"]["session_id"]
                .as_str()
                .unwrap_or("")
                .to_string(),
        )
        .map_err(|e| e.to_string())?;

        let bot_id = BotId::new("sec-bot").map_err(|e| e.to_string())?;
        let eval_hub = Arc::clone(&hub);
        let eval_lua = Arc::clone(&runtime);
        let decision_task = rt.spawn(async move {
            evaluate_approval_async(
                &eval_lua,
                &eval_hub,
                std::path::Path::new("/tmp"),
                ApprovalSpec {
                    source: RequestSource::Bot {
                        bot_id,
                        thread_id: "main".to_string(),
                    },
                    kind: ToolKind::Execute,
                    title: "Inject credential".to_string(),
                    command: None,
                    path: None,
                    project: Some("/tmp".to_string()),
                    resource: Some("credential://github".to_string()),
                    input: "{}".to_string(),
                    requires_human: true,
                },
            )
            .await
        });

        // Wait until `PermissionRequested` arrives despite `preset = "trusting"`!
        let perm_frame = rt
            .block_on(rx.recv())
            .ok_or_else(|| "missing PermissionRequested".to_string())?;
        let perm_text = String::from_utf8_lossy(&perm_frame);
        assert!(perm_text.contains("permission_requested"), "{perm_text}");
        let listed = hub.list_approvals();
        assert_eq!(listed.approvals.len(), 1);
        let req_id = listed.approvals[0].id.clone();

        // Answer with `AllowAlways` and verify it downgrades to `Decision::Allow`!
        hub.answer(conn_id, 2, &sid, &req_id, Decision::AllowAlways);
        let resolved = rt.block_on(decision_task).map_err(|e| e.to_string())?;
        assert_eq!(resolved, Decision::Allow);

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn an_oversized_mcp_ask_is_denied() -> TestResult {
        let rt = build_rt()?;
        let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let lua = Arc::new(
            Runtime::open(None, Arc::new(InMemoryStore::default()))
                .map_err(|err| err.to_string())?,
        );
        let jobs = Arc::new(JobHost::open(&lua, None)?);
        let hub = Arc::new(Hub::new(
            tmp.path().to_path_buf(),
            Arc::new(crate::titles::Titles::open(None)),
        ));
        let desk = McpSessions {
            roster: Arc::new(Mutex::new(Roster::pending(
                Vec::new(),
                false,
                None,
                tmp.path().to_path_buf(),
                Arc::new(|_, _, _, _| Decision::Deny),
                None,
            ))),
            hub,
            lua,
            memory: Arc::new(InMemoryStore::default()),
            porque: None,
            jobs,
            turn_runtime: rt.handle().clone(),
            cancel: CancellationToken::new(),
        };
        let decision = rt.block_on(desk.ask_permission(PermissionAsk {
            title: "x".repeat(MAX_FRAME_BYTES + 1),
            kind: ToolKind::Execute,
            command: Some("reviews.open".to_string()),
            paths: Vec::new(),
            input: String::new(),
            allow_once_id: "allow".to_string(),
            allow_always_id: "allow_always".to_string(),
            deny_id: "deny".to_string(),
        }));
        assert_eq!(decision, Decision::Deny);
        Ok(())
    }

    fn ask(title: &str) -> PermissionAsk {
        PermissionAsk {
            title: title.to_string(),
            kind: ToolKind::Execute,
            command: None,
            paths: Vec::new(),
            input: String::new(),
            allow_once_id: "allow".to_string(),
            allow_always_id: "allow_always".to_string(),
            deny_id: "deny".to_string(),
        }
    }

    #[test]
    fn a_permission_names_the_tool() -> TestResult {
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

    #[test]
    fn a_broken_config_starts_and_reports_lua_config_on_start() -> TestResult {
        let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
        let config_dir = temp.path().join("config");
        std::fs::create_dir_all(&config_dir).map_err(|error| error.to_string())?;
        std::fs::write(config_dir.join("config.lua"), "this is not lua (\n")
            .map_err(|error| error.to_string())?;
        let project = temp.path().join("project");
        std::fs::create_dir_all(&project).map_err(|error| error.to_string())?;
        let settings = crate::Settings::new(project, temp.path().join("mancerd.sock"))
            .with_config_dir(Some(config_dir));
        let daemon = crate::Daemon::spawn(settings).map_err(|error| error.to_string())?;
        let client = mancer_protocol::Client::connect(daemon.socket_path())
            .map_err(|error| error.to_string())?;
        let started = client.session_start().map_err(|error| error.to_string())?;
        if started.project.is_empty() {
            return Err("the session did not name a project".to_string());
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            match client
                .wait_event(Duration::from_millis(200))
                .map_err(|error| error.to_string())?
            {
                Some(mancer_protocol::ServerNotice::LuaConfig { issues })
                    if issues.iter().any(|issue| issue.contains("config.lua")) =>
                {
                    return Ok(());
                }
                Some(_) | None => {}
            }
        }
        Err("the start frame did not send a lua config notice".to_string())
    }

    #[test]
    fn missing_porque_does_not_stall_deny_expiry_or_cancel() -> TestResult {
        let rt = build_rt()?;
        let hub = Arc::new(Hub::new(
            PathBuf::from("/tmp"),
            Arc::new(crate::titles::Titles::open(None)),
        ));
        let (tx, mut rx) = mpsc::channel(16);
        let conn_id = hub.attach_conn(tx, CancellationToken::new());
        hub.start_session(conn_id, 1);
        let started = rt
            .block_on(rx.recv())
            .ok_or_else(|| "missing session".to_string())?;
        let started_json: serde_json::Value =
            serde_json::from_slice(&started).map_err(|error| error.to_string())?;
        let sid = SessionId::new(
            started_json["result"]["session_id"]
                .as_str()
                .unwrap_or("")
                .to_string(),
        )
        .map_err(|error| error.to_string())?;

        hub.note_signal(Some(crate::porque::cancelled_turn_signal(
            &TurnSource::Chief {
                thread_id: "desk".into(),
            },
        )));

        let ask_hub = Arc::clone(&hub);
        let pending = rt.spawn(async move {
            ask_hub
                .request_approval_async(
                    ApprovalSpec {
                        source: RequestSource::Chief {
                            thread_id: "desk".into(),
                        },
                        kind: ToolKind::Execute,
                        title: "shell".into(),
                        command: Some("rm -rf /secret-token".into()),
                        path: None,
                        project: Some("project://desk".into()),
                        resource: None,
                        input: "SECRET_INPUT".into(),
                        requires_human: false,
                    },
                    Some(Duration::from_secs(5)),
                    Decision::Deny,
                )
                .await
        });
        let frame = rt
            .block_on(rx.recv())
            .ok_or_else(|| "missing permission".to_string())?;
        assert!(String::from_utf8_lossy(&frame).contains("permission_requested"));
        let req_id = hub.list_approvals().approvals[0].id.clone();
        hub.answer(conn_id, 2, &sid, &req_id, Decision::Deny);
        let denied = rt.block_on(pending).map_err(|error| error.to_string())?;
        assert_eq!(denied, Decision::Deny);

        let expire_hub = Arc::clone(&hub);
        let expired = rt
            .block_on(async move {
                tokio::time::timeout(
                    Duration::from_secs(2),
                    expire_hub.request_approval_async(
                        ApprovalSpec {
                            source: RequestSource::Agent {
                                agent: "claude".into(),
                                thread_id: "one".into(),
                            },
                            kind: ToolKind::Read,
                            title: "read".into(),
                            command: None,
                            path: None,
                            project: None,
                            resource: Some("file://notes".into()),
                            input: String::new(),
                            requires_human: false,
                        },
                        Some(Duration::from_millis(30)),
                        Decision::Deny,
                    ),
                )
                .await
            })
            .map_err(|_| "expired approval stalled".to_string())?;
        assert_eq!(expired, Decision::Deny);
        Ok(())
    }
}
