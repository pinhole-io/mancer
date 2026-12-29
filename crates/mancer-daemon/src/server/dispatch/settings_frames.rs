use super::*;

pub(super) fn dispatch_settings_frame(conn_id: ConnId, frame: ClientFrame, parts: &SharedParts) {
    let hub = &parts.hub;
    match frame {
        ClientFrame::ConfigGet {
            id,
            session_id,
            section,
        } => config_get(hub, conn_id, id, &session_id, &parts.roster, &section),
        ClientFrame::ConfigSet {
            id,
            session_id,
            section,
            agents,
        } => config_set(
            hub,
            conn_id,
            id,
            &session_id,
            &parts.roster,
            &section,
            agents,
        ),
        ClientFrame::FeaturesGet { id, session_id } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            let flags = parts.features.get();
            let value = serde_json::to_value(flags).unwrap_or_else(|_| serde_json::json!({}));
            hub.send_result(conn_id, id, &value);
        }
        ClientFrame::FeaturesSet {
            id,
            session_id,
            flags,
        } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            let features = Arc::clone(&parts.features);
            let services = Arc::clone(&parts.services);
            let jobs = Arc::clone(&parts.jobs);
            let bots = Arc::clone(&parts.bots);
            let lua = Arc::clone(&parts.lua);
            let hub = Arc::clone(hub);
            tokio::spawn(async move {
                if let Err(message) = features.store(flags) {
                    hub.send_error(conn_id, Some(id), CODE_INTERNAL, &message);
                    return;
                }
                crate::features::apply(flags, &services, &jobs, &bots, &lua).await;
                let value = serde_json::to_value(flags).unwrap_or_else(|_| serde_json::json!({}));
                hub.send_result(conn_id, id, &value);
            });
        }
        ClientFrame::PermissionsGet { id, session_id } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            hub.send_result(conn_id, id, &mode_value(hub.ask_mode()));
        }
        ClientFrame::PermissionsSet {
            id,
            session_id,
            mode,
        } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            if let Err(message) = parts.ask_modes.store(mode) {
                hub.send_error(conn_id, Some(id), CODE_INTERNAL, &message);
                return;
            }
            hub.set_ask_mode(mode);
            hub.send_result(conn_id, id, &mode_value(mode));
        }
        ClientFrame::RulesList { id, session_id } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            match harn::list_prompt_rules() {
                Ok(rules) => hub.send_result(conn_id, id, &rules_value(rules)),
                Err(error) => hub.send_error(conn_id, Some(id), rule_code(error), error.as_str()),
            }
        }
        ClientFrame::RulesPut {
            id,
            session_id,
            rule_id,
            previous_id,
            mode,
            description,
            paths,
            body,
        } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            let mode = harn_mode(mode);
            if let Err(error) = harn::put_prompt_rule(&rule_id, mode, &description, &paths, &body) {
                hub.send_error(conn_id, Some(id), rule_code(error), error.as_str());
                return;
            }
            if let Some(previous) = previous_id.filter(|previous| previous != &rule_id) {
                match harn::delete_prompt_rule(&previous) {
                    Ok(()) | Err(harn::RuleWriteError::NotFound) => {}
                    Err(error) => {
                        hub.send_error(conn_id, Some(id), rule_code(error), error.as_str());
                        return;
                    }
                }
            }
            match harn::list_prompt_rules() {
                Ok(rules) => hub.send_result(conn_id, id, &rules_value(rules)),
                Err(error) => hub.send_error(conn_id, Some(id), rule_code(error), error.as_str()),
            }
        }
        ClientFrame::RulesDelete {
            id,
            session_id,
            rule_id,
        } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            if let Err(error) = harn::delete_prompt_rule(&rule_id) {
                hub.send_error(conn_id, Some(id), rule_code(error), error.as_str());
                return;
            }
            match harn::list_prompt_rules() {
                Ok(rules) => hub.send_result(conn_id, id, &rules_value(rules)),
                Err(error) => hub.send_error(conn_id, Some(id), rule_code(error), error.as_str()),
            }
        }
        ClientFrame::SetupStatus { id, session_id } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            let value = serde_json::json!({ "key_present": crate::credentials::key_present() });
            hub.send_result(conn_id, id, &value);
        }
        ClientFrame::SetupSaveKey {
            id,
            session_id,
            key,
        } => {
            if let Err((code, message)) = hub.check_session(conn_id, &session_id) {
                hub.send_error(conn_id, Some(id), code, message);
                return;
            }
            match crate::credentials::save(&key) {
                Ok(()) => {
                    let value = serde_json::json!({ "key_present": true });
                    hub.send_result(conn_id, id, &value);
                }
                Err(message) => {
                    hub.send_error(conn_id, Some(id), mancer_protocol::CODE_INVALID, message);
                }
            }
        }
        // `dispatch` routes only the frames above to this helper.
        _ => {}
    }
}
