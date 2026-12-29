use super::finish::with_budget;
use super::*;

impl Runtime {
    pub fn fire_job(&self, name: &str, event: &str, service: &str) -> Result<JobFire, LuaError> {
        self.fire_event(
            name,
            event,
            &EventPayload {
                service: service.to_string(),
                ..EventPayload::default()
            },
        )
    }

    pub async fn fire_job_async(
        &self,
        name: &str,
        event: &str,
        service: &str,
    ) -> Result<JobFire, LuaError> {
        self.fire_event_async(
            name,
            event,
            &EventPayload {
                service: service.to_string(),
                ..EventPayload::default()
            },
        )
        .await
    }

    pub fn fire_event(
        &self,
        name: &str,
        event: &str,
        payload: &EventPayload,
    ) -> Result<JobFire, LuaError> {
        match self.call(JobKind::Fire {
            name: name.to_string(),
            event: event.to_string(),
            payload: payload.clone(),
        })? {
            JobReply::Fire(report) => Ok(JobFire::from(report)),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn fire_event_async(
        &self,
        name: &str,
        event: &str,
        payload: &EventPayload,
    ) -> Result<JobFire, LuaError> {
        match self
            .call_async(JobKind::Fire {
                name: name.to_string(),
                event: event.to_string(),
                payload: payload.clone(),
            })
            .await?
        {
            JobReply::Fire(report) => Ok(JobFire::from(report)),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn chief(&self) -> Result<ChiefSpec, LuaError> {
        match self.call(JobKind::Chief)? {
            JobReply::Chief(spec) => Ok(spec),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn chief_async(&self) -> Result<ChiefSpec, LuaError> {
        match self.call_async(JobKind::Chief).await? {
            JobReply::Chief(spec) => Ok(spec),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn bots(&self) -> Result<Vec<BotSpec>, LuaError> {
        match self.call(JobKind::Bots)? {
            JobReply::Bots(specs) => Ok(specs),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn bots_async(&self) -> Result<Vec<BotSpec>, LuaError> {
        match self.call_async(JobKind::Bots).await? {
            JobReply::Bots(specs) => Ok(specs),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn agents(&self) -> Result<Vec<AgentSpec>, LuaError> {
        match self.call(JobKind::Agents)? {
            JobReply::Agents(agents) => Ok(agents),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn agents_async(&self) -> Result<Vec<AgentSpec>, LuaError> {
        match self.call_async(JobKind::Agents).await? {
            JobReply::Agents(agents) => Ok(agents),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn worktrees(&self) -> Result<WorktreeConfig, LuaError> {
        match self.call(JobKind::Worktrees)? {
            JobReply::Worktrees(config) => Ok(config),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn worktrees_async(&self) -> Result<WorktreeConfig, LuaError> {
        match self.call_async(JobKind::Worktrees).await? {
            JobReply::Worktrees(config) => Ok(config),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn prepare_prompt(
        &self,
        session: &str,
        text: &str,
        agent: &str,
        native_memory: bool,
    ) -> Result<PromptEffect, LuaError> {
        self.prepare_scoped(&HookScope::plain(session, agent, native_memory), text)
    }

    pub async fn prepare_prompt_async(
        &self,
        session: &str,
        text: &str,
        agent: &str,
        native_memory: bool,
    ) -> Result<PromptEffect, LuaError> {
        self.prepare_scoped_async(&HookScope::plain(session, agent, native_memory), text)
            .await
    }

    pub fn prepare_scoped(&self, scope: &HookScope, text: &str) -> Result<PromptEffect, LuaError> {
        match self.call(JobKind::Prompt {
            scope: scope.clone(),
            text: text.to_string(),
        })? {
            JobReply::Prompt(effect) => Ok(effect),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn prepare_scoped_async(
        &self,
        scope: &HookScope,
        text: &str,
    ) -> Result<PromptEffect, LuaError> {
        match self
            .call_async(JobKind::Prompt {
                scope: scope.clone(),
                text: text.to_string(),
            })
            .await?
        {
            JobReply::Prompt(effect) => Ok(effect),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub fn observe_update(
        &self,
        session: &str,
        agent: &str,
        kind: &str,
        text: &str,
    ) -> Result<UpdateEffect, LuaError> {
        self.observe_scoped(UpdateInput {
            scope: HookScope::plain(session, agent, false),
            kind: kind.to_string(),
            text: text.to_string(),
            tool_id: String::new(),
            tool_input: String::new(),
            tool_output: String::new(),
        })
    }

    pub async fn observe_update_async(
        &self,
        session: &str,
        agent: &str,
        kind: &str,
        text: &str,
    ) -> Result<UpdateEffect, LuaError> {
        self.observe_scoped_async(UpdateInput {
            scope: HookScope::plain(session, agent, false),
            kind: kind.to_string(),
            text: text.to_string(),
            tool_id: String::new(),
            tool_input: String::new(),
            tool_output: String::new(),
        })
        .await
    }

    pub fn observe_scoped(&self, input: UpdateInput) -> Result<UpdateEffect, LuaError> {
        match self.call(JobKind::Update(input))? {
            JobReply::Update(effect) => Ok(effect),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn observe_scoped_async(&self, input: UpdateInput) -> Result<UpdateEffect, LuaError> {
        match self.call_async(JobKind::Update(input)).await? {
            JobReply::Update(effect) => Ok(effect),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }
}

impl Loaded {
    pub(super) fn prepare(&self, scope: &HookScope, text: &str) -> Result<PromptEffect, LuaError> {
        self.set_session(&scope.session);
        let mut current = text.to_string();
        let mut notes = Vec::new();
        let mut aborted = None;
        let list: Table = self
            .lua
            .named_registry_value("mancer_middleware")
            .map_err(lua_message)?;
        for value in list.sequence_values::<Table>() {
            let spec = value.map_err(lua_message)?;
            if !host::applies(&spec, &scope.agent)? {
                continue;
            }
            let Some(function) = spec
                .get::<Option<Function>>("on_prompt")
                .map_err(lua_message)?
            else {
                continue;
            };
            let fail_closed = host::fail_closed(&spec)?;
            let ctx = host::context(&self.lua, scope)?;
            let prompt = host::Prompt {
                text: current.clone(),
            };
            let result = with_budget(&self.budget, self.budgets.prompt, || {
                function.call::<Value>((ctx, prompt)).map_err(lua_message)
            });
            match result {
                Ok(value) => current = host::prompt_text(value)?,
                Err(error) if !fail_closed => notes.push(HookNote {
                    message: cap(&error.to_string()),
                }),
                Err(error) => {
                    aborted = Some(cap(&error.to_string()));
                    break;
                }
            }
        }
        Ok(PromptEffect {
            injected: current != text,
            text: current,
            notes,
            aborted,
        })
    }

    pub(super) fn observe(&self, input: UpdateInput) -> Result<UpdateEffect, LuaError> {
        self.set_session(&input.scope.session);
        let mut notes = Vec::new();
        let mut aborted = None;
        let mut current = input.text.clone();
        let mut replaced = false;
        let list: Table = self
            .lua
            .named_registry_value("mancer_middleware")
            .map_err(lua_message)?;
        for value in list.sequence_values::<Table>() {
            let spec = value.map_err(lua_message)?;
            if !host::applies(&spec, &input.scope.agent)? {
                continue;
            }
            if !host::subscribed(&spec, &input.kind)? {
                continue;
            }
            let Some(function) = spec
                .get::<Option<Function>>("on_update")
                .map_err(lua_message)?
            else {
                continue;
            };
            let fail_closed = host::fail_closed(&spec)?;
            let result = with_budget(&self.budget, self.budgets.update, || {
                let ctx = host::context(&self.lua, &input.scope)?;
                let update = self.lua.create_table().map_err(lua_message)?;
                update
                    .set("type", input.kind.as_str())
                    .map_err(lua_message)?;
                update.set("text", current.as_str()).map_err(lua_message)?;
                update
                    .set("tool_id", input.tool_id.as_str())
                    .map_err(lua_message)?;
                update
                    .set("tool_input", input.tool_input.as_str())
                    .map_err(lua_message)?;
                update
                    .set("tool_output", input.tool_output.as_str())
                    .map_err(lua_message)?;
                let returned = function.call::<Value>((ctx, update)).map_err(lua_message)?;
                if let Value::String(text) = returned {
                    let text = text.to_str().map_err(lua_message)?.to_string();
                    if text.len() > 8_000 {
                        return Err(LuaError::Message("redaction is too long".to_string()));
                    }
                    current = text;
                    replaced = true;
                }
                Ok(())
            });
            match result {
                Ok(()) => {}
                Err(error) if !fail_closed => notes.push(HookNote {
                    message: cap(&error.to_string()),
                }),
                Err(error) => {
                    aborted = Some(cap(&error.to_string()));
                    break;
                }
            }
        }
        Ok(UpdateEffect {
            notes,
            aborted,
            replacement: replaced.then_some(current),
        })
    }
}
