use super::exec::{
    exec_automations_pause, exec_automations_resume, exec_automations_save, exec_bots_create,
    exec_bots_delegate, exec_bots_list, exec_bots_pause, exec_bots_status, exec_bots_wake,
    exec_plans_read, exec_plans_save, exec_reviews_diff, exec_reviews_list, exec_services_restart,
    exec_services_start, exec_services_stop, exec_sessions_delegate, exec_sessions_read,
};
use super::opt::delegate_key;
use super::*;

impl Tool for ChiefTool {
    fn spec(&self) -> ToolSpec {
        match self.kind {
            ChiefToolKind::BotsList => ToolSpec::new("bots_list", tool_schema(vec![], &[]))
                .with_description("List all configured Coven microVM bots and their current presence."),
            ChiefToolKind::BotsStatus => ToolSpec::new(
                "bots_status",
                tool_schema(vec![("bot_id", prop_str(BOT_ID_DESC))], &["bot_id"]),
            )
            .with_description("Fetch status and configuration summary for one Coven bot."),
            ChiefToolKind::BotsCreate => ToolSpec::new(
                "bots_create",
                tool_schema(
                    vec![
                        ("bot_id", prop_str(BOT_ID_DESC)),
                        ("name", prop_str("Human-readable display name for the bot (e.g. 'Hello World').")),
                        (
                            "vm_mode",
                            prop_str_enum(
                                &["coding", "browser", "hybrid"],
                                "MicroVM capability mode: 'coding' (default), 'browser', or 'hybrid'.",
                            ),
                        ),
                        ("role_prompt", prop_str("Optional system role instructions for the bot.")),
                        ("project", prop_str("Optional host project directory path mounted for the bot.")),
                    ],
                    &["bot_id", "name"],
                ),
            )
            .with_description("Create a new Coven microVM bot (requires both bot_id slug and display name)."),
            ChiefToolKind::BotsDelegate => ToolSpec::new(
                "bots_delegate",
                tool_schema(
                    vec![
                        ("bot_id", prop_str(BOT_ID_DESC)),
                        ("prompt", prop_str("The user's request, written as the user, plus the context they gave you. The bot sees only this text.")),
                    ],
                    &["bot_id", "prompt"],
                ),
            )
            .with_description(
                "Wake a Coven bot and send the user's request. Write the prompt as the user and include the context they gave you.",
            ),
            ChiefToolKind::BotsWake => ToolSpec::new(
                "bots_wake",
                tool_schema(
                    vec![
                        ("bot_id", prop_str(BOT_ID_DESC)),
                        ("prompt", prop_str("Optional wake prompt; uses the bot's role prompt when omitted.")),
                    ],
                    &["bot_id"],
                ),
            )
            .with_description("Wake an idle or sleeping Coven bot."),
            ChiefToolKind::BotsPause => ToolSpec::new(
                "bots_pause",
                tool_schema(vec![("bot_id", prop_str(BOT_ID_DESC))], &["bot_id"]),
            )
            .with_description("Pause an active Coven bot and cancel any pending wake."),
            ChiefToolKind::AgentsList => ToolSpec::new("agents_list", tool_schema(vec![], &[]))
                .with_description(
                    "List configured harnesses and whether each one is running. Pass a running name as agent to sessions_delegate when you open a new thread.",
                ),
            ChiefToolKind::SessionsList => ToolSpec::new("sessions_list", tool_schema(vec![], &[]))
                .with_description(
                    "List existing agent threads. An empty list means there are no threads. The list has titles only. Do not call this again for the same question.",
                ),
            ChiefToolKind::SessionsRead => ToolSpec::new(
                "sessions_read",
                tool_schema(
                    vec![
                        (
                            "thread_id",
                            prop_str("Agent thread id from sessions_list."),
                        ),
                        (
                            "agent",
                            prop_str(
                                "Agent name from sessions_list. Pass it when more than one agent uses the same thread id.",
                            ),
                        ),
                    ],
                    &["thread_id"],
                ),
            )
            .with_description(
                "Read the saved conversation of one agent thread. sessions_list does not include the conversation. Call this once for each thread.",
            ),
            ChiefToolKind::SessionsDelegate => ToolSpec::new(
                "sessions_delegate",
                tool_schema(
                    vec![
                        ("prompt", prop_str("The user's request, written as the user, plus the context they gave you. The thread sees only this text.")),
                        (
                            "agent",
                            prop_str(
                                "Harness name from agents_list. Applies when thread_id is omitted. Omit it to use the first running harness.",
                            ),
                        ),
                        (
                            "thread_id",
                            prop_str(
                                "Existing agent thread id from sessions_list. Omit this to open a new thread.",
                            ),
                        ),
                        ("worktree", prop_bool("When true, run the delegated task inside an isolated git review worktree. Applies only when thread_id is omitted.")),
                    ],
                    &["prompt"],
                ),
            )
            .with_description(
                "Open or continue a thread on one configured harness. Write the prompt as the user and include the context they gave you. Omit thread_id to open a new thread and pass agent from agents_list. Omit agent to use the first running harness. Pass thread_id to continue that thread. Call this once for each delegation.",
            ),
            ChiefToolKind::AutomationsList => {
                ToolSpec::new("automations_list", tool_schema(vec![], &[]))
                    .with_description("List all scheduled automations and their recent run status.")
            }
            ChiefToolKind::AutomationsSave => ToolSpec::new(
                "automations_save",
                tool_schema(
                    vec![
                        ("name", prop_str("Unique name for the scheduled automation.")),
                        ("when", prop_str("Schedule expression or timestamp (e.g. cron or RFC3339).")),
                        ("prompt", prop_str("Prompt executed whenever the automation triggers.")),
                        ("kind", prop_str("Optional job kind (defaults to 'schedule').")),
                        ("project", prop_str("Optional host project directory path (defaults to the active folder).")),
                        ("target", prop_str("Optional target agent or bot name (defaults to 'mine').")),
                        ("reason", prop_str("Optional audit reason (defaults to 'chief').")),
                        ("worktree", prop_bool("When true, run the scheduled prompt in an isolated git review worktree.")),
                    ],
                    &["name", "when", "prompt"],
                ),
            )
            .with_description("Create or update a scheduled automation."),
            ChiefToolKind::AutomationsPause => {
                ToolSpec::new("automations_pause", tool_schema(vec![], &[]))
                    .with_description("Pause all scheduled automations.")
            }
            ChiefToolKind::AutomationsResume => {
                ToolSpec::new("automations_resume", tool_schema(vec![], &[]))
                    .with_description("Resume all paused scheduled automations.")
            }
            ChiefToolKind::ServicesList => ToolSpec::new("services_list", tool_schema(vec![], &[]))
                .with_description("List supervised background services and their runtime status."),
            ChiefToolKind::ServicesStart => ToolSpec::new(
                "services_start",
                tool_schema(
                    vec![
                        ("name", prop_str("Display name for the background service.")),
                        ("run", prop_str("Shell command to execute for the service.")),
                        ("project", prop_str("Optional working directory path (defaults to the active folder).")),
                    ],
                    &["name", "run"],
                ),
            )
            .with_description("Start a supervised background service."),
            ChiefToolKind::ServicesStop => ToolSpec::new(
                "services_stop",
                tool_schema(
                    vec![("id", prop_str("Identifier of the running service to stop."))],
                    &["id"],
                ),
            )
            .with_description("Stop a supervised background service by ID."),
            ChiefToolKind::ServicesRestart => ToolSpec::new(
                "services_restart",
                tool_schema(
                    vec![("id", prop_str("Identifier of the service to restart."))],
                    &["id"],
                ),
            )
            .with_description("Restart a supervised background service by ID."),
            ChiefToolKind::ReviewsList => ToolSpec::new(
                "reviews_list",
                tool_schema(
                    vec![("folder", prop_str("Optional git repository root path (defaults to the active folder)."))],
                    &[],
                ),
            )
            .with_description("List open git review worktrees."),
            ChiefToolKind::ReviewsDiff => ToolSpec::new(
                "reviews_diff",
                tool_schema(
                    vec![
                        ("id", prop_str("Identifier of the review worktree to inspect.")),
                        ("folder", prop_str("Optional git repository root path (defaults to the active folder).")),
                    ],
                    &["id"],
                ),
            )
            .with_description("Read the git diff for an open review worktree."),
            ChiefToolKind::PlansRead => ToolSpec::new("plans_read", tool_schema(vec![], &[]))
                .with_description("Read the plan saved on this chief thread."),
            ChiefToolKind::PlansSave => ToolSpec::new(
                "plans_save",
                tool_schema(
                    vec![
                        ("title", prop_str("Short plan title.")),
                        (
                            "body",
                            prop_str("Markdown plan. The thread shows this document."),
                        ),
                        (
                            "steps",
                            json!({
                                "type": "array",
                                "description": "Checklist for the plan. Each item has content, and may set priority to high, medium, or low, and status to pending, in_progress, or completed.",
                                "items": {
                                    "type": "object",
                                    "additionalProperties": false,
                                    "properties": {
                                        "content": { "type": "string" },
                                        "priority": { "type": "string", "enum": ["high", "medium", "low"] },
                                        "status": { "type": "string", "enum": ["pending", "in_progress", "completed"] }
                                    },
                                    "required": ["content"]
                                }
                            }),
                        ),
                    ],
                    &["body"],
                ),
            )
            .with_description(
                "Replace the plan on this chief thread. Pass a markdown body and the steps. The thread shows this plan.",
            ),
            ChiefToolKind::Research => ToolSpec::new(
                "research",
                tool_schema(
                    vec![
                        (
                            "query",
                            prop_str(
                                "The user's question plus the context they gave you. Charlotte covers the question in facets and returns one cited report.",
                            ),
                        ),
                        (
                            "level",
                            prop_str_enum(
                                &["brief", "standard", "deep", "max"],
                                "How far search and read may go. brief is a short check. standard is the default. deep reads more sources. max does not cap turns or the report. Omit this for standard.",
                            ),
                        ),
                    ],
                    &["query"],
                ),
            )
            .with_description(
                "Research a current public-web question. Pass the user's question and the context they gave you. Charlotte investigates facets in parallel and returns one cited report. Set level to brief, standard, deep, or max.",
            ),
            ChiefToolKind::IdeasStart => ToolSpec::new(
                "ideas_start",
                tool_schema(
                    vec![
                        (
                            "topic",
                            prop_str(
                                "Topic or problem statement to generate novel ideas for. Omit when background=true to select a saved or proposed topic.",
                            ),
                        ),
                        (
                            "background",
                            json!({
                                "type": "boolean",
                                "description": "When true and topic is omitted, pick the longest-waiting saved topic or propose one from recent and contested memories."
                            }),
                        ),
                    ],
                    &[],
                ),
            )
            .with_description(
                "Start a deep background ideas generation run and return its run_id immediately.",
            ),
            ChiefToolKind::IdeasRead => ToolSpec::new(
                "ideas_read",
                tool_schema(
                    vec![
                        (
                            "run_id",
                            prop_str("UUID of an ideas run to inspect. Omit to list recent runs."),
                        ),
                        (
                            "limit",
                            json!({
                                "type": "integer",
                                "minimum": 1,
                                "maximum": 50,
                                "description": "Maximum number of runs to return when run_id is omitted (default 10)."
                            }),
                        ),
                    ],
                    &[],
                ),
            )
            .with_description(
                "Read progress and selected ideas for one ideas run, or list recent ideas runs.",
            ),
            ChiefToolKind::IdeasExpand => ToolSpec::new(
                "ideas_expand",
                tool_schema(
                    vec![
                        (
                            "idea_id",
                            prop_str("UUID of the stored idea to research more deeply."),
                        ),
                        (
                            "generate_followups",
                            json!({
                                "type": "boolean",
                                "description": "When true, start a follow-on ideas run after the expansion is saved. Default false."
                            }),
                        ),
                    ],
                    &["idea_id"],
                ),
            )
            .with_description(
                "Expand research on one stored idea and save the cited report. Optionally generate follow-on ideas.",
            ),
            ChiefToolKind::IdeasFollowups => ToolSpec::new(
                "ideas_followups",
                tool_schema(
                    vec![(
                        "idea_id",
                        prop_str("UUID of the stored idea to generate follow-on ideas from."),
                    )],
                    &["idea_id"],
                ),
            )
            .with_description(
                "Start a background ideas run that generates refinements, variants, and next mechanisms from one stored idea.",
            ),
            ChiefToolKind::IdeasOutcome => ToolSpec::new(
                "ideas_outcome",
                tool_schema(
                    vec![
                        ("idea_id", prop_str("UUID of the generated idea to update.")),
                        (
                            "outcome",
                            prop_str_enum(
                                &["confirmed", "dismissed", "tested_ok", "tested_failed"],
                                "User feedback or confirmation status for the idea.",
                            ),
                        ),
                        ("note", prop_str("Optional note explaining the outcome.")),
                    ],
                    &["idea_id", "outcome"],
                ),
            )
            .with_description("Record user outcome or confirmation for a generated idea."),
            ChiefToolKind::IdeasTopicsList => {
                ToolSpec::new("ideas_topics_list", tool_schema(vec![], &[]))
                    .with_description("List saved idea topics stored as Porque goals, oldest first.")
            }
            ChiefToolKind::IdeasTopicsSave => ToolSpec::new(
                "ideas_topics_save",
                tool_schema(
                    vec![
                        ("topic", prop_str("Idea topic statement to save or archive.")),
                        (
                            "active",
                            json!({
                                "type": "boolean",
                                "description": "True (default) to save or keep active; false to archive the saved topic."
                            }),
                        ),
                    ],
                    &["topic"],
                ),
            )
            .with_description("Save or archive an idea topic as a Porque goal."),
        }
    }

    fn context_policy(&self) -> ToolContextPolicy {
        ToolContextPolicy::Inline
    }

    fn call<'life0, 'async_trait>(
        &'life0 self,
        arguments: Value,
    ) -> Pin<Box<dyn Future<Output = Result<Value, ToolInvokeError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            if self.kind == ChiefToolKind::SessionsDelegate
                && let Ok(key) = delegate_key(&arguments)
                && let Some(result) = self
                    .reads
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .cached_delegation(&key)
            {
                return Ok(repeated_delegate_response(result));
            }
            let outcome = match self.kind {
                ChiefToolKind::BotsList => exec_bots_list(&self.ctx).await,
                ChiefToolKind::BotsStatus => exec_bots_status(&self.ctx, &arguments).await,
                ChiefToolKind::BotsCreate => exec_bots_create(&self.ctx, &arguments).await,
                ChiefToolKind::BotsDelegate => exec_bots_delegate(&self.ctx, &arguments).await,
                ChiefToolKind::BotsWake => exec_bots_wake(&self.ctx, &arguments).await,
                ChiefToolKind::BotsPause => exec_bots_pause(&self.ctx, &arguments).await,
                ChiefToolKind::AgentsList => self.ctx.sessions.list_agents().await,
                ChiefToolKind::SessionsList => self.ctx.sessions.list_threads().await,
                ChiefToolKind::SessionsRead => exec_sessions_read(&self.ctx, &arguments).await,
                ChiefToolKind::SessionsDelegate => {
                    exec_sessions_delegate(&self.ctx, &arguments).await
                }
                ChiefToolKind::AutomationsList => self.ctx.jobs.run(&self.ctx.lua, JobOp::List),
                ChiefToolKind::AutomationsSave => {
                    exec_automations_save(&self.ctx, &arguments).await
                }
                ChiefToolKind::AutomationsPause => {
                    exec_automations_pause(&self.ctx, &arguments).await
                }
                ChiefToolKind::AutomationsResume => {
                    exec_automations_resume(&self.ctx, &arguments).await
                }
                ChiefToolKind::ServicesList => {
                    services::run(&self.ctx.services, &self.ctx.lua, ServiceOp::List)
                }
                ChiefToolKind::ServicesStart => exec_services_start(&self.ctx, &arguments).await,
                ChiefToolKind::ServicesStop => exec_services_stop(&self.ctx, &arguments).await,
                ChiefToolKind::ServicesRestart => {
                    exec_services_restart(&self.ctx, &arguments).await
                }
                ChiefToolKind::ReviewsList => exec_reviews_list(&self.ctx, &arguments),
                ChiefToolKind::ReviewsDiff => exec_reviews_diff(&self.ctx, &arguments),
                ChiefToolKind::PlansRead => exec_plans_read(&self.ctx),
                ChiefToolKind::PlansSave => exec_plans_save(&self.ctx, &arguments),
                ChiefToolKind::Research => research::exec_research(&self.ctx, &arguments).await,
                ChiefToolKind::IdeasStart => exec_ideas_start(&self.ctx, &arguments).await,
                ChiefToolKind::IdeasRead => exec_ideas_read(&self.ctx, &arguments).await,
                ChiefToolKind::IdeasExpand => exec_ideas_expand(&self.ctx, &arguments).await,
                ChiefToolKind::IdeasFollowups => exec_ideas_followups(&self.ctx, &arguments).await,
                ChiefToolKind::IdeasOutcome => exec_ideas_outcome(&self.ctx, &arguments).await,
                ChiefToolKind::IdeasTopicsList => exec_ideas_topics_list(&self.ctx).await,
                ChiefToolKind::IdeasTopicsSave => {
                    exec_ideas_topics_save(&self.ctx, &arguments).await
                }
            };
            let value = outcome.map_err(|msg| {
                ToolInvokeError::handler(msg, Some("chief_tool_error".to_owned()))
            })?;
            let mut guard = self.reads.lock().unwrap_or_else(|p| p.into_inner());
            if self.kind == ChiefToolKind::SessionsDelegate
                && let Ok(key) = delegate_key(&arguments)
            {
                guard.remember_delegation(key, value.clone());
            }
            if !self.kind.is_read_only() {
                guard.clear();
                return Ok(value);
            }
            if guard.note_read(self.kind, &arguments, &value) {
                return Ok(repeated_read_response(self.kind.name(), value));
            }
            Ok(value)
        })
    }
}
