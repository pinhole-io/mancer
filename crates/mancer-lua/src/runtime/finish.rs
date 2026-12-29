use super::*;

impl Runtime {
    pub fn finish_turn(
        &self,
        session: &str,
        agent: &str,
        transcript: &str,
        native_memory: bool,
    ) -> Result<UpdateEffect, LuaError> {
        self.finish_scoped(TurnEnd {
            scope: HookScope::plain(session, agent, native_memory),
            transcript: transcript.to_string(),
            prompt: String::new(),
            reply: String::new(),
            ok: true,
        })
    }

    pub async fn finish_turn_async(
        &self,
        session: &str,
        agent: &str,
        transcript: &str,
        native_memory: bool,
    ) -> Result<UpdateEffect, LuaError> {
        self.finish_scoped_async(TurnEnd {
            scope: HookScope::plain(session, agent, native_memory),
            transcript: transcript.to_string(),
            prompt: String::new(),
            reply: String::new(),
            ok: true,
        })
        .await
    }

    pub fn finish_scoped(&self, end: TurnEnd) -> Result<UpdateEffect, LuaError> {
        match self.call(JobKind::Turn(end))? {
            JobReply::Update(effect) => Ok(effect),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }

    pub async fn finish_scoped_async(&self, end: TurnEnd) -> Result<UpdateEffect, LuaError> {
        match self.call_async(JobKind::Turn(end)).await? {
            JobReply::Update(effect) => Ok(effect),
            _ => Err(LuaError::Message("unexpected lua reply".to_string())),
        }
    }
}

impl Loaded {
    pub(super) fn finish(&self, end: TurnEnd) -> Result<UpdateEffect, LuaError> {
        self.run_hook(&end.scope, self.budgets.turn, |spec, lua| {
            let Some(function) = spec
                .get::<Option<Function>>("on_turn_end")
                .map_err(lua_message)?
            else {
                return Ok(());
            };
            let ctx = host::context(lua, &end.scope)?;
            let turn = lua.create_table().map_err(lua_message)?;
            turn.set("prompt", end.prompt.as_str())
                .map_err(lua_message)?;
            turn.set("reply", end.reply.as_str()).map_err(lua_message)?;
            turn.set("source", end.scope.source.as_str())
                .map_err(lua_message)?;
            turn.set("ok", end.ok).map_err(lua_message)?;
            function
                .call::<()>((ctx, end.transcript.as_str(), turn))
                .map_err(lua_message)
        })
    }

    pub(super) fn run_hook(
        &self,
        scope: &HookScope,
        budget: Duration,
        hook: impl Fn(&Table, &Lua) -> Result<(), LuaError>,
    ) -> Result<UpdateEffect, LuaError> {
        self.set_session(&scope.session);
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
            let fail_closed = host::fail_closed(&spec)?;
            let result = with_budget(&self.budget, budget, || hook(&spec, &self.lua));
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
            replacement: None,
        })
    }

    pub(super) fn set_session(&self, session: &str) {
        *self
            .active_session
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = session.to_string();
    }
}

pub(super) fn with_budget<T>(
    budget: &Mutex<Option<Instant>>,
    limit: Duration,
    body: impl FnOnce() -> Result<T, LuaError>,
) -> Result<T, LuaError> {
    *budget.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(Instant::now() + limit);
    let result = body();
    *budget.lock().unwrap_or_else(|poison| poison.into_inner()) = None;
    result
}

pub(super) fn budget_hook(budget: &Mutex<Option<Instant>>) -> mlua::Result<VmState> {
    let deadline = budget.lock().unwrap_or_else(|poison| poison.into_inner());
    if let Some(deadline) = *deadline
        && Instant::now() >= deadline
    {
        return Err(mlua::Error::external("the hook exceeded its time budget"));
    }
    Ok(VmState::Continue)
}

pub(in super::super) fn lua_message(error: mlua::Error) -> LuaError {
    LuaError::Message(cap(&error.to_string()))
}

pub(super) fn cap(message: &str) -> String {
    const MAX: usize = 400;
    let mut out = String::new();
    for ch in message.chars().take(MAX) {
        out.push(ch);
    }
    if message.chars().nth(MAX).is_some() {
        out.push('…');
    }
    out
}
