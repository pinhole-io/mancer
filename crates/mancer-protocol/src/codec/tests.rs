use super::*;
use crate::message::BotVmMode;
use std::io::Cursor;

#[test]
fn oversized_frame_is_rejected() -> Result<(), ProtocolError> {
    let mut raw = vec![b'a'; MAX_FRAME_BYTES + 8];
    raw.push(b'\n');
    let error = match read_frame(&mut Cursor::new(raw)) {
        Ok(_) => {
            return Err(ProtocolError::Message(
                "oversized frame was accepted".to_string(),
            ));
        }
        Err(error) => error,
    };
    if !matches!(error, ProtocolError::FrameTooLarge) {
        return Err(ProtocolError::Message(error.to_string()));
    }
    Ok(())
}

#[test]
fn open_target_variants_and_folder_validation() -> Result<(), ProtocolError> {
    let frame = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":3,"method":"session/open","params":{"session_id":"s1","target":{"kind":"agent"}}}"#,
    );
    match frame {
        ClientFrame::Open {
            id: 3,
            target:
                OpenTarget::Agent {
                    agent: None,
                    thread_id: None,
                },
            folder: None,
            ..
        } => {}
        other => {
            return Err(ProtocolError::Message(format!(
                "open did not create an agent thread: {other:?}"
            )));
        }
    }
    let frame = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":4,"method":"session/open","params":{"session_id":"s1","target":{"kind":"bot","bot_id":"qa-1","thread_id":"t-1"},"folder":"/tmp/proj"}}"#,
    );
    match frame {
        ClientFrame::Open {
            target: OpenTarget::Bot { bot_id, thread_id },
            folder: Some(folder),
            ..
        } if bot_id.as_str() == "qa-1"
            && thread_id.as_deref() == Some("t-1")
            && folder == "/tmp/proj" => {}
        other => {
            return Err(ProtocolError::Message(format!(
                "open bot failed: {other:?}"
            )));
        }
    }
    let frame = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":5,"method":"session/open","params":{"session_id":"s1","target":{"kind":"chief"},"folder":"proj"}}"#,
    );
    if !matches!(
        frame,
        ClientFrame::Reject {
            code: CODE_PARAMS,
            ..
        }
    ) {
        return Err(ProtocolError::Message(
            "a relative folder was accepted".to_string(),
        ));
    }
    Ok(())
}

#[test]
fn bot_id_rejects_reserved_and_invalid_names() {
    for reserved in ["owner", "chief", "mine", "", "Bad", "a_b", "bot:qa"] {
        assert!(BotId::new(reserved).is_err(), "{reserved} was accepted");
        let json = format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"bot/delete","params":{{"session_id":"s1","bot_id":"{reserved}"}}}}"#
        );
        assert!(matches!(
            decode_client_frame(json.as_bytes()),
            ClientFrame::Reject {
                id: Some(1),
                code: CODE_PARAMS,
                ..
            }
        ));
    }
    let long = "a".repeat(33);
    assert!(BotId::new(long).is_err());
    assert!(BotId::new("researcher-1").is_ok());
}

#[test]
fn config_set_rejects_a_bad_agent_name() -> Result<(), ProtocolError> {
    let frame = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":5,"method":"config/get","params":{"session_id":"s1","section":"agents"}}"#,
    );
    if !matches!(frame, ClientFrame::ConfigGet { section, .. } if section == "agents") {
        return Err(ProtocolError::Message(
            "config/get did not parse".to_string(),
        ));
    }
    let frame = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":6,"method":"config/set","params":{"session_id":"s1","section":"agents","agents":[{"name":"Bad","argv":["harn","acp"]}]}}"#,
    );
    match frame {
        ClientFrame::Reject {
            id: Some(6),
            code,
            message,
        } if code == CODE_PARAMS && message == "invalid agent name" => Ok(()),
        _ => Err(ProtocolError::Message(
            "config/set accepted a bad name".to_string(),
        )),
    }
}

#[test]
fn unknown_method_keeps_the_id() -> Result<(), ProtocolError> {
    let frame = decode_client_frame(br#"{"jsonrpc":"2.0","id":7,"method":"nope","params":{}}"#);
    match frame {
        ClientFrame::Reject {
            id: Some(7),
            code: CODE_METHOD,
            ..
        } => Ok(()),
        _ => Err(ProtocolError::Message("the id was dropped".to_string())),
    }
}

#[test]
fn folder_and_workspace_path_boundaries_hold() -> Result<(), ProtocolError> {
    let missing_folder = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":8,"method":"fs/read","params":{"session_id":"s1","path":"src/lib.rs"}}"#,
    );
    assert!(matches!(
        missing_folder,
        ClientFrame::Reject {
            id: Some(8),
            code: CODE_PARAMS,
            ..
        }
    ));
    let traversal_folder = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":8,"method":"fs/read","params":{"session_id":"s1","folder":"/tmp/../etc","path":"passwd"}}"#,
    );
    assert!(matches!(
        traversal_folder,
        ClientFrame::Reject {
            id: Some(8),
            code: CODE_PARAMS,
            ..
        }
    ));
    let traversal_path = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":8,"method":"fs/read","params":{"session_id":"s1","folder":"/tmp/proj","path":"../secret"}}"#,
    );
    assert!(matches!(
        traversal_path,
        ClientFrame::Reject {
            id: Some(8),
            code: CODE_PARAMS,
            ..
        }
    ));
    let valid_read = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":8,"method":"fs/read","params":{"session_id":"s1","folder":"/tmp/proj","path":"src/lib.rs"}}"#,
    );
    if !matches!(
        valid_read,
        ClientFrame::FsRead {
            folder,
            path,
            ..
        } if folder == "/tmp/proj" && path == "src/lib.rs"
    ) {
        return Err(ProtocolError::Message("valid fs/read failed".to_string()));
    }
    let terminal = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":9,"method":"terminal/open","params":{"session_id":"s1","folder":"/tmp/proj","cols":80,"rows":24}}"#,
    );
    if !matches!(terminal, ClientFrame::TerminalOpen { folder, cols: 80, rows: 24, .. } if folder == "/tmp/proj")
    {
        return Err(ProtocolError::Message("terminal/open failed".to_string()));
    }
    let write = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":10,"method":"terminal/write","params":{"session_id":"s1","terminal_id":"t1","data":"aGk="}}"#,
    );
    if !matches!(write, ClientFrame::TerminalWrite { data, .. } if data == b"hi") {
        return Err(ProtocolError::Message("terminal/write failed".to_string()));
    }
    Ok(())
}

#[test]
fn cancel_decide_job_and_bot_frames_decode() -> Result<(), ProtocolError> {
    let cancel = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":11,"method":"session/cancel","params":{"session_id":"s1","target":{"kind":"chief","thread_id":"main"}}}"#,
    );
    assert!(matches!(
        cancel,
        ClientFrame::Cancel {
            target: TurnSource::Chief { thread_id },
            ..
        } if thread_id == "main"
    ));

    let decide = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":12,"method":"session/decide","params":{"session_id":"s1","request_id":"r1","decision":"allow_always"}}"#,
    );
    assert!(matches!(
        decide,
        ClientFrame::Decide {
            decision: Decision::AllowAlways,
            ..
        }
    ));

    let approvals = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":13,"method":"approval/list","params":{"session_id":"s1"}}"#,
    );
    assert!(matches!(
        approvals,
        ClientFrame::ApprovalList { id: 13, .. }
    ));

    let answer = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":14,"method":"session/answer","params":{"session_id":"s1","request_id":"q1","text":"blue"}}"#,
    );
    assert!(matches!(
        answer,
        ClientFrame::Answer {
            answer: crate::message::QuestionAnswer::Text(text),
            ..
        } if text == "blue"
    ));

    let cancel = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":15,"method":"session/answer","params":{"session_id":"s1","request_id":"q1","cancel":true}}"#,
    );
    assert!(matches!(
        cancel,
        ClientFrame::Answer {
            answer: crate::message::QuestionAnswer::Cancel,
            ..
        }
    ));

    let questions = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":16,"method":"question/list","params":{"session_id":"s1"}}"#,
    );
    assert!(matches!(
        questions,
        ClientFrame::QuestionList { id: 16, .. }
    ));

    let save_job = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":14,"method":"job/save","params":{"session_id":"s1","name":"triage","when":"daily 08:00","catch_up":"once","overlap":"skip","rate":"15m","prompt":"Triage","project":"/tmp/proj","agent":"bot:researcher","worktree":true}}"#,
    );
    assert!(matches!(
        save_job,
        ClientFrame::JobSave { draft, .. } if draft.agent == "bot:researcher" && draft.worktree
    ));

    let bad_job = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":15,"method":"job/save","params":{"session_id":"s1","name":"triage","when":"daily 08:00","catch_up":"once","overlap":"skip","rate":"15m","prompt":"Triage","project":"/tmp/proj","agent":"bot:owner","worktree":false}}"#,
    );
    assert!(matches!(
        bad_job,
        ClientFrame::Reject {
            code: CODE_PARAMS,
            ..
        }
    ));

    let bot_save = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":16,"method":"bot/save","params":{"session_id":"s1","bot":{"id":"qa-bot","name":"QA Bot","role_prompt":"Test web flows.","vm_mode":"hybrid","model":"gpt-5","thinking":"medium","profile_id":"prof-1","credential_aliases":["github"],"project":"/tmp/proj"}}}"#,
    );
    match bot_save {
        ClientFrame::BotSave { bot, .. }
            if bot.id.as_str() == "qa-bot" && bot.vm_mode == BotVmMode::Hybrid => {}
        other => {
            return Err(ProtocolError::Message(format!(
                "bot/save failed: {other:?}"
            )));
        }
    }
    Ok(())
}

#[test]
fn git_frames_reject_a_bad_ref_and_accept_a_status_call() -> Result<(), ProtocolError> {
    let status = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":21,"method":"git/status","params":{"session_id":"s1","folder":"/tmp/proj","repo":"projects/mancer"}}"#,
    );
    match status {
        ClientFrame::GitStatus {
            id: 21,
            repo,
            folder,
            ..
        } if repo == "projects/mancer" && folder == "/tmp/proj" => {}
        other => {
            return Err(ProtocolError::Message(format!(
                "git/status failed: {other:?}"
            )));
        }
    }
    let escape = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":22,"method":"git/status","params":{"session_id":"s1","folder":"/tmp/proj","repo":"../other"}}"#,
    );
    if !matches!(
        escape,
        ClientFrame::Reject {
            code: CODE_PARAMS,
            ..
        }
    ) {
        return Err(ProtocolError::Message(
            "a parent repo path was accepted".to_string(),
        ));
    }
    let checkout = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":23,"method":"git/checkout","params":{"session_id":"s1","folder":"/tmp/proj","repo":"","name":"-rf","create":true}}"#,
    );
    if !matches!(
        checkout,
        ClientFrame::Reject {
            code: CODE_PARAMS,
            ..
        }
    ) {
        return Err(ProtocolError::Message(
            "a flag branch name was accepted".to_string(),
        ));
    }
    let graph = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":24,"method":"git/graph","params":{"session_id":"s1","folder":"/tmp/proj","filter":"branch:main"}}"#,
    );
    match graph {
        ClientFrame::GitGraph { filter, repo, .. }
            if filter == "branch:main" && repo.is_empty() => {}
        other => {
            return Err(ProtocolError::Message(format!(
                "git/graph failed: {other:?}"
            )));
        }
    }
    Ok(())
}

#[test]
fn prompt_frame_decodes_and_validates_resume_user() -> Result<(), ProtocolError> {
    let normal = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":30,"method":"session/prompt","params":{"session_id":"s1","target":{"kind":"chief","thread_id":"main"},"text":"hi"}}"#,
    );
    assert!(matches!(
        normal,
        ClientFrame::Prompt {
            id: 30,
            resume_user: None,
            ..
        }
    ));

    let retried = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":31,"method":"session/prompt","params":{"session_id":"s1","target":{"kind":"chief","thread_id":"main"},"text":"hi","resume_user":0}}"#,
    );
    assert!(matches!(
        retried,
        ClientFrame::Prompt {
            id: 31,
            resume_user: Some(0),
            ..
        }
    ));

    let bad = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":32,"method":"session/prompt","params":{"session_id":"s1","target":{"kind":"chief","thread_id":"main"},"text":"hi","resume_user":-1}}"#,
    );
    assert!(matches!(
        bad,
        ClientFrame::Reject {
            id: Some(32),
            code: CODE_PARAMS,
            ..
        }
    ));
    Ok(())
}

#[test]
fn service_set_rejects_an_unknown_restart_policy() {
    let frame = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":4,"method":"service/set","params":{"session_id":"s1","service_id":"local/api","restart":"sometimes"}}"#,
    );
    assert!(!matches!(frame, ClientFrame::ServiceSet { .. }));
    let frame = decode_client_frame(
        br#"{"jsonrpc":"2.0","id":5,"method":"service/set","params":{"session_id":"s1","service_id":"local/api","restart":"on-failure"}}"#,
    );
    assert!(matches!(
        frame,
        ClientFrame::ServiceSet {
            restart: crate::message::ServiceRestart::OnFailure,
            ..
        }
    ));
}
