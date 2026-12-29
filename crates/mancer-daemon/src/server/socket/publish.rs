use super::*;

pub(super) fn publish_lua_config(parts: &SharedParts, shown: &mut Option<Vec<String>>) {
    let Ok(issues) = parts.lua.config_issues() else {
        return;
    };
    let issues = issues
        .into_iter()
        .map(|issue| cap(&issue))
        .collect::<Vec<_>>();
    if shown.as_ref() == Some(&issues) || (shown.is_none() && issues.is_empty()) {
        return;
    }
    parts.hub.send_event(ServerNotice::LuaConfig {
        issues: issues.clone(),
    });
    *shown = Some(issues);
}

pub(super) async fn publish_services(parts: &SharedParts) {
    if let Err(error) = parts.bots.reconcile_lua().await {
        parts.hub.send_event(ServerNotice::Error {
            source: None,
            message: cap(&error),
        });
    }
    let lua = Arc::clone(&parts.lua);
    let services_host = Arc::clone(&parts.services);
    let jobs = Arc::clone(&parts.jobs);
    let hub = Arc::clone(&parts.hub);
    let bus_hub = Arc::clone(&parts.hub);

    let pumped = tokio::task::spawn_blocking(move || {
        let svc_res = services::pump(&services_host, &lua);
        if let Ok(notices) = &svc_res {
            for notice in notices {
                if let ServerNotice::Service { name, state, .. } = notice
                    && state == "failed"
                {
                    let _ = jobs.emit_crash(&lua, name);
                }
            }
        }
        for event in bus_hub.drain_bus() {
            let _ = jobs.emit_event(&lua, &event.name, &event.payload);
        }
        let tick_res = jobs.tick(&lua);
        (svc_res, tick_res)
    })
    .await;

    if let Ok((svc_res, tick_res)) = pumped {
        match svc_res {
            Ok(notices) => {
                for notice in notices {
                    let notice = match notice {
                        ServerNotice::Error { source, message } => ServerNotice::Error {
                            source,
                            message: cap(&message),
                        },
                        other => other,
                    };
                    hub.send_event(notice);
                }
            }
            Err(message) => hub.send_event(ServerNotice::Error {
                source: None,
                message: cap(&message),
            }),
        }
        match tick_res {
            Ok(changed) => {
                for id in changed {
                    hub.send_event(ServerNotice::Job { id });
                }
            }
            Err(message) => {
                hub.send_event(ServerNotice::Error {
                    source: None,
                    message: cap(&message),
                });
                hub.send_event(super::super::lua_config_event(vec![message]));
            }
        }
    }

    start_queued_job(parts);
}
