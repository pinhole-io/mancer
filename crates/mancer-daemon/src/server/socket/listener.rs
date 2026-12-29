use super::bind::{accept_loop, bind_ready, signal_ready, watch_stop_signals};
use super::publish::{publish_lua_config, publish_services};
use super::*;

pub(super) async fn listen(
    settings: Settings,
    stop: Arc<AtomicBool>,
    ready: &mut Option<Sender<Result<(), DaemonError>>>,
) -> Result<(), DaemonError> {
    if let Some(dir) = settings.config_dir.as_deref() {
        crate::config_seed::prepare_config_dir(dir)?;
    }
    // The socket file is the ready signal for the window. Create it after startup.
    let porque = open_porque().await;
    let cancel = CancellationToken::new();
    let memory = Arc::new(InMemoryStore::default());
    let lua = match Runtime::open_resilient(
        settings.config_dir.clone(),
        Arc::clone(&memory) as Arc<dyn MemoryStore>,
    ) {
        Ok(runtime) => {
            if let Ok(issues) = runtime.config_issues() {
                for issue in &issues {
                    eprintln!("mancerd: lua config: {issue}");
                }
            }
            Arc::new(runtime)
        }
        Err(error) => {
            let _ = std::fs::remove_file(&settings.socket);
            return Err(error.into());
        }
    };
    if let Ok(config) = lua.worktrees() {
        crate::worktree::set_settings(config);
    }
    let loaded = match lua.agents() {
        Ok(agents) => agents,
        Err(error) => {
            let _ = std::fs::remove_file(&settings.socket);
            return Err(error.into());
        }
    };

    let (specs, from_cli) = agents::resolve_specs(&settings.agent, loaded);
    let project = settings.project.clone();
    let titles = Arc::new(crate::titles::Titles::open_home(
        settings.config_dir.as_deref(),
    ));
    let hub = Arc::new(Hub::new(project.clone(), titles));
    hub.attach_porque(porque.clone());
    let turn_runtime = Handle::current();

    let on_permission: agents::Decide = Arc::new({
        let lua = Arc::clone(&lua);
        let hub = Arc::clone(&hub);
        let handle = turn_runtime.clone();
        move |agent_name: &str, thread_id: &str, folder: &Path, ask: PermissionAsk| {
            let source = RequestSource::Agent {
                agent: agent_name.to_string(),
                thread_id: thread_id.to_string(),
            };
            decide_permission(&lua, &hub, &handle, source, folder, ask)
        }
    });

    let on_question: agents::AskText = Arc::new({
        let hub = Arc::clone(&hub);
        let handle = turn_runtime.clone();
        move |agent_name: &str, thread_id: &str, _folder: &Path, ask| {
            let source = RequestSource::Agent {
                agent: agent_name.to_string(),
                thread_id: thread_id.to_string(),
            };
            crate::server::questions::ask_question(&hub, &handle, source, ask)
        }
    });

    let embedded = specs.is_empty() && !from_cli;
    let specs = if embedded {
        vec![mancer_lua::AgentSpec::new("harn", Vec::new())]
    } else {
        specs
    };

    let mcp = agents::mancer_command(&settings.socket);
    if mcp.is_none() {
        eprintln!("mancerd: mancer-mcp is missing. Agents open without the Mancer server.");
    }
    let roster = Arc::new(Mutex::new(Roster::pending(
        specs,
        from_cli,
        settings.config_dir.clone(),
        project.clone(),
        on_permission,
        on_question,
        mcp,
    )));
    let launching = Arc::clone(&roster);
    tokio::spawn(async move {
        agents::launch_pending(&launching).await;
    });

    let features = Arc::new(crate::features::FeatureGate::open(
        settings.config_dir.as_deref(),
    ));
    let ask_modes = Arc::new(crate::ask_mode::AskStore::open(
        settings.config_dir.as_deref(),
    ));
    hub.set_ask_mode(ask_modes.get());
    let flags = features.get();
    let supervisor = match services::open(&lua, flags.services) {
        Ok(supervisor) => supervisor,
        Err(error) => {
            let _ = std::fs::remove_file(&settings.socket);
            agents::shutdown(&roster).await;
            return Err(error);
        }
    };
    let services = ServiceHost::new(supervisor, settings.config_dir.clone());
    services.set_enabled(flags.services);
    services.set_reviews(flags.reviews);
    let jobs = match JobHost::open(&lua, settings.config_dir.clone()) {
        Ok(host) => Arc::new(host),
        Err(error) => {
            let _ = std::fs::remove_file(&settings.socket);
            services.supervisor.shutdown().await;
            agents::shutdown(&roster).await;
            return Err(DaemonError::Message(error));
        }
    };
    if !flags.jobs {
        jobs.set_jobs_enabled(false);
    }

    let bots = match BotHost::open(
        &settings,
        Arc::clone(&lua),
        Arc::clone(&hub),
        porque.clone(),
        cancel.clone(),
    )
    .await
    {
        Ok(host) => host,
        Err(error) => {
            let _ = std::fs::remove_file(&settings.socket);
            services.supervisor.shutdown().await;
            agents::shutdown(&roster).await;
            return Err(DaemonError::Message(error));
        }
    };
    bots.set_wakes(flags.bots);
    if !flags.bots
        && let Ok(list) = bots.list_bots().await
    {
        for bot in list.bots {
            let _ = bots.pause_bot(&bot.config.id).await;
        }
    }

    let terminals = Arc::new(TerminalHost::new(Arc::clone(&hub)));
    let sessions = Arc::new(McpSessions {
        roster: Arc::clone(&roster),
        hub: Arc::clone(&hub),
        lua: Arc::clone(&lua),
        memory: Arc::clone(&memory),
        porque: porque.clone(),
        jobs: Arc::clone(&jobs),
        turn_runtime: turn_runtime.clone(),
        cancel: cancel.clone(),
    });

    let chief = match ChiefHost::open(
        &settings,
        crate::chief::ChiefDeps {
            hub: Arc::clone(&hub),
            lua: Arc::clone(&lua),
            bots: Arc::clone(&bots),
            jobs: Arc::clone(&jobs),
            services: Arc::clone(&services),
            sessions: Arc::clone(&sessions) as Arc<dyn SessionDesk>,
            porque: porque.clone(),
        },
    ) {
        Ok(host) => host,
        Err(error) => {
            let _ = std::fs::remove_file(&settings.socket);
            services.supervisor.shutdown().await;
            agents::shutdown(&roster).await;
            return Err(DaemonError::Message(error));
        }
    };

    let mcp_path = mcp_socket_path(&settings.socket);
    let mcp_task = match crate::mcp::start(
        mcp_path.clone(),
        cancel.clone(),
        &turn_runtime,
        crate::mcp::McpParts {
            jobs: Arc::clone(&jobs),
            services: Arc::clone(&services),
            lua: Arc::clone(&lua),
            sessions,
            project: project.clone(),
        },
    ) {
        Ok(task) => task,
        Err(error) => {
            let _ = std::fs::remove_file(&settings.socket);
            services.supervisor.shutdown().await;
            agents::shutdown(&roster).await;
            return Err(error);
        }
    };

    let listener = match bind_ready(&settings.socket) {
        Ok(listener) => listener,
        Err(error) => {
            services.supervisor.shutdown().await;
            agents::shutdown(&roster).await;
            return Err(error);
        }
    };
    signal_ready(ready)?;
    watch_stop_signals(Arc::clone(&stop), cancel.clone());

    let shared = SharedParts {
        hub: Arc::clone(&hub),
        lua: Arc::clone(&lua),
        roster: Arc::clone(&roster),
        bots: Arc::clone(&bots),
        chief: Arc::clone(&chief),
        memory: Arc::clone(&memory),
        porque,
        services: Arc::clone(&services),
        jobs: Arc::clone(&jobs),
        terminals: Arc::clone(&terminals),
        turn_runtime,
        features,
        ask_modes,
    };

    let cleanup_hub = Arc::clone(&hub);
    let cleanup_lua = Arc::clone(&lua);
    let cleanup_cancel = cancel.clone();
    let cleanup = tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(15 * 60));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval.tick().await;
        loop {
            tokio::select! {
                biased;
                () = cleanup_cancel.cancelled() => break,
                _ = interval.tick() => {
                    if let Ok(config) = cleanup_lua.worktrees() {
                        crate::worktree::set_settings(config);
                    }
                    let hub = Arc::clone(&cleanup_hub);
                    let _ = tokio::task::spawn_blocking(move || {
                        crate::worktree::cleanup_quiet(|key| {
                            let Some((agent, thread_id)) = key.split_once('/') else {
                                return false;
                            };
                            hub.is_source_busy(&mancer_protocol::TurnSource::Agent {
                                agent: agent.to_string(),
                                thread_id: thread_id.to_string(),
                            })
                        })
                    })
                    .await;
                }
            }
        }
    });

    let ticker_parts = shared.clone();
    let ticker_cancel = cancel.clone();
    let ticker = tokio::spawn(async move {
        let mut interval = tokio::time::interval(TICK_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut shown: Option<Vec<String>> = None;
        loop {
            tokio::select! {
                biased;
                () = ticker_cancel.cancelled() => break,
                _ = interval.tick() => {
                    publish_services(&ticker_parts).await;
                    publish_lua_config(&ticker_parts, &mut shown);
                }
            }
        }
    });

    accept_loop(listener, &stop, &cancel, &shared).await;

    stop.store(true, Ordering::Relaxed);
    cancel.cancel();
    let _ = ticker.await;
    let _ = cleanup.await;
    let _ = mcp_task.await;
    terminals.shutdown_all();
    let _ = std::fs::remove_file(&mcp_path);
    let _ = std::fs::remove_file(&settings.socket);
    services.supervisor.shutdown().await;
    agents::shutdown(&roster).await;
    Ok(())
}
