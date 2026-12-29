use super::*;

impl ChiefHost {
    pub(crate) fn open(settings: &Settings, deps: ChiefDeps) -> Result<Arc<Self>, String> {
        let dir = state_dir(settings.config_dir.as_deref()).join("chief");
        fs::create_dir_all(&dir).map_err(|err| format!("failed to create chief dir: {err}"))?;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        let state_path = dir.join("state.json");
        let persisted = load_state(&state_path);

        let http = HttpClient::new(ClientConfig::default()).map_err(|err| err.to_string())?;
        let completer = build_completer(http.clone(), settings);

        Ok(Arc::new(Self {
            completer: Arc::new(completer),
            http,
            settings: settings.clone(),
            state_path,
            state: Arc::new(Mutex::new(persisted)),
            project: settings.project.clone(),
            hub: deps.hub,
            lua: deps.lua,
            bots: deps.bots,
            jobs: deps.jobs,
            services: deps.services,
            sessions: deps.sessions,
            porque: deps.porque,
            research_gate: Arc::new(AsyncMutex::new(())),
        }))
    }

    pub(crate) async fn run_prompt(
        &self,
        thread_id: &str,
        user_text: &str,
        folder_override: Option<&Path>,
        unattended: bool,
        resume_user: Option<u32>,
        cancel: CancellationToken,
    ) -> Result<String, String> {
        let (prior_transcript, saved_model, saved_thinking, resolved_folder) = {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let (prior_transcript, folder, truncated) = {
                let entry = guard
                    .threads
                    .entry(thread_id.to_string())
                    .or_insert_with(|| {
                        new_chief_thread(
                            thread_id.to_string(),
                            Some(self.project.display().to_string()),
                        )
                    });
                let truncated = if let Some(user_index) = resume_user {
                    truncate_chief_entry_before_user(entry, user_index);
                    true
                } else {
                    false
                };
                let folder = folder_override
                    .map(Path::to_path_buf)
                    .or_else(|| entry.folder.as_deref().map(PathBuf::from))
                    .unwrap_or_else(|| self.project.clone());
                (entry.transcript.clone(), folder, truncated)
            };
            if truncated {
                save_state(&self.state_path, &guard);
            }
            (
                prior_transcript,
                guard.model.clone(),
                guard.thinking.clone(),
                folder,
            )
        };
        let _ = self.lua.reload_if_changed();
        let chief = self.lua.chief().unwrap_or_default();
        let configured_model = if saved_model.trim().is_empty() {
            chief.model.as_deref()
        } else {
            Some(saved_model.as_str())
        };
        let configured_thinking = if saved_thinking.trim().is_empty() {
            chief.thinking.as_deref()
        } else {
            Some(saved_thinking.as_str())
        };
        let resolved_models = resolve_model_list_best_effort(
            &self.http,
            &self.settings,
            configured_model,
            configured_thinking,
        )
        .await;
        self.completer
            .set_credentials(provider_credentials(&self.settings));
        let model = resolved_models.current;
        let thinking = resolved_models.thinking;

        let prior_history = history_from_transcript(&prior_transcript);
        let source = TurnSource::Chief {
            thread_id: thread_id.to_string(),
        };

        let porque_packet = match &self.porque {
            Some(state) => {
                crate::porque::choose(state, &AgentScope::Chief, &source, user_text).await
            }
            None => None,
        };
        let stable = chief.system.as_slice();
        let mut volatile = Vec::new();
        if let Some(pkt) = &porque_packet
            && !pkt.dynamic_prompt_md.trim().is_empty()
        {
            volatile.push(pkt.dynamic_prompt_md.trim().to_string());
        }

        let tools = ToolRegistry::new();
        let research_feed = ResearchFeed::open(Arc::clone(&self.hub), source.clone());
        register_chief_tools(
            &tools,
            chief.tools.as_deref(),
            ChiefToolContext {
                thread_id: thread_id.to_string(),
                folder: resolved_folder,
                hub: Arc::clone(&self.hub),
                lua: Arc::clone(&self.lua),
                bots: Arc::clone(&self.bots),
                jobs: Arc::clone(&self.jobs),
                services: Arc::clone(&self.services),
                sessions: Arc::clone(&self.sessions),
                state: Arc::clone(&self.state),
                state_path: self.state_path.clone(),
                research: ResearchSession::open(
                    &self.settings,
                    &model,
                    cancel.clone(),
                    Arc::clone(&self.research_gate),
                ),
                research_feed: Arc::clone(&research_feed),
                porque: self.porque.clone(),
            },
        )
        .await?;

        let drivers: Vec<Arc<dyn EngineDriver>> = vec![Arc::new(StaticDriver {
            id: CHIEF_LANE_ID,
            chooser_line: "Coordinate bots, sessions, automations, services, and reviews across the Mancer desk.",
            budget: Budget::code(),
            task: None,
            allowlist: &[],
            prompt: "",
            rounds: Some(chief.max_rounds),
            deny_tools: chief.tools.as_ref().is_some_and(Vec::is_empty),
        })];
        let workflows = WorkflowRegistry::with_chat(chief.max_rounds);
        let verifiers = VerifierRegistry::with_builtins();

        let mut new_lines = vec![TranscriptLine {
            role: LineRole::User,
            text: user_text.to_string(),
        }];
        let stream_hub = Arc::clone(&self.hub);
        let stream_source = source.clone();
        let mut streamed_answer = false;

        crate::log_line(&format!(
            "chief turn started model={model} thinking={thinking}"
        ));
        let outcome = match AgentRunner::run(
            &self.completer,
            TurnInput {
                spec: if chief.system_mode == SystemMode::Replace {
                    &CHIEF_BLANK_SPEC
                } else {
                    &CHIEF_SPEC
                },
                drivers: &drivers,
                workflows: &workflows,
                verifiers: &verifiers,
                tools: &tools,
                history: &prior_history,
                transcript: &prior_transcript,
                user_text,
                stable,
                volatile: &volatile,
                cancel,
                single: true,
                unattended,
                server_rounds: chief.max_rounds,
                swarm_steps: chief.max_rounds,
                model: &model,
                thinking: &thinking,
                temperature: None,
                steering: None,
                loop_state: None,
                engineering: false,
                resume_user,
            },
            |piece| match piece {
                StreamPiece::Text(delta) => {
                    if !delta.is_empty() {
                        streamed_answer = true;
                        stream_hub.send_event(ServerNotice::Assistant {
                            source: stream_source.clone(),
                            text: delta.chars().take(8_000).collect(),
                        });
                    }
                }
                StreamPiece::Reasoning(delta) => {
                    if !delta.is_empty() {
                        stream_hub.send_event(ServerNotice::Thinking {
                            source: stream_source.clone(),
                            text: delta.chars().take(8_000).collect(),
                        });
                    }
                }
                StreamPiece::Tool(tool_piece) => match tool_piece.point {
                    ToolPoint::Call => {
                        let research_call =
                            (tool_piece.name == "research").then(|| tool_piece.call_id.clone());
                        stream_hub.send_event(ServerNotice::Tool {
                            source: stream_source.clone(),
                            id: tool_piece.call_id,
                            text: tool_piece.name.chars().take(500).collect(),
                            input: tool_piece.arguments,
                            output: String::new(),
                            changes: Vec::new(),
                        });
                        if let Some(id) = research_call {
                            research_feed.bind(&id);
                        }
                    }
                    ToolPoint::Result | ToolPoint::Blocked => {
                        let ok = matches!(tool_piece.point, ToolPoint::Result) && tool_piece.ok;
                        let output = if ok {
                            tool_piece.result
                        } else {
                            tool_piece.error
                        };
                        new_lines.push(TranscriptLine {
                            role: LineRole::Tool,
                            text: format!("{}: {output}", tool_piece.name),
                        });
                        stream_hub.send_event(ServerNotice::Tool {
                            source: stream_source.clone(),
                            id: tool_piece.call_id,
                            text: tool_piece.name.chars().take(500).collect(),
                            input: String::new(),
                            output,
                            changes: Vec::new(),
                        });
                    }
                },
            },
        )
        .await
        {
            Ok(outcome) => outcome,
            Err(err) => {
                let message = match err {
                    TurnError::Cancelled => "the turn was cancelled".to_string(),
                    TurnError::Prompt(reason) => reason.to_string(),
                    TurnError::Failed(reason) => reason,
                };
                remember_failed_turn(
                    &self.state,
                    &self.state_path,
                    thread_id,
                    user_text,
                    new_lines,
                    prior_transcript,
                    &message,
                );
                return Err(message);
            }
        };
        crate::log_line("chief turn finished");
        if !streamed_answer && !outcome.reply.is_empty() {
            self.hub.send_event(ServerNotice::Assistant {
                source: source.clone(),
                text: outcome.reply.chars().take(8_000).collect(),
            });
        }

        new_lines.push(TranscriptLine {
            role: LineRole::Assistant,
            text: outcome.reply.clone(),
        });

        let reported_used = outcome.usage.map(|u| u64::from(u.prompt_tokens));
        let reported_cached = outcome.usage.map(|u| u64::from(u.cached_tokens));
        let (final_used, prompt_tokens, cached_tokens) = {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let mut used = reported_used.unwrap_or(0);
            let mut prompt_tokens = None;
            let mut cached_tokens = None;
            if let Some(entry) = guard.threads.get_mut(thread_id) {
                entry.lines.extend(new_lines);
                entry.transcript = outcome.transcript;
                entry.loop_state = None;
                if let Some(tokens) = reported_used {
                    entry.used_tokens = tokens;
                    entry.prompt_tokens = Some(tokens);
                    entry.cached_tokens = reported_cached;
                }
                used = entry.used_tokens;
                prompt_tokens = entry.prompt_tokens;
                cached_tokens = entry.cached_tokens;
                entry.updated_at = utc_stamp();
                if thread_id != CHIEF_DEFAULT_THREAD
                    && entry.title == "Chief"
                    && let Some(first_line) = user_text.lines().find(|l| !l.trim().is_empty())
                {
                    entry.title = first_line.trim().chars().take(72).collect();
                }
            }
            save_state(&self.state_path, &guard);
            (used, prompt_tokens, cached_tokens)
        };
        if let Some(usage) = context_usage(&model, final_used)
            .map(|usage| with_last_call_cache(usage, prompt_tokens, cached_tokens))
        {
            self.hub.send_event(ServerNotice::Usage {
                source: source.clone(),
                used: usage.used,
                size: usage.size,
                prompt: usage.prompt,
                cached: usage.cached,
            });
        }

        if let (Some(state), Some(pkt)) = (&self.porque, porque_packet.as_ref()) {
            let _ = crate::porque::store(
                state,
                &AgentScope::Chief,
                "chief",
                &source,
                user_text,
                &outcome.reply,
                pkt,
            )
            .await;
        }

        Ok(outcome.reply)
    }
}
