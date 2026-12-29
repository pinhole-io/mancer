use super::store::store_permissions;
use super::*;

pub(super) fn permissions_table(
    lua: &Lua,
    slot: Arc<Mutex<Permissions>>,
) -> Result<Table, LuaError> {
    let table = lua.create_table().map_err(lua_message)?;
    let global_slot = Arc::clone(&slot);
    let call = lua
        .create_function(move |_lua, (_self, spec): (Table, Table)| {
            store_permissions(&spec, &global_slot, None)
        })
        .map_err(lua_message)?;
    let meta = lua.create_table().map_err(lua_message)?;
    meta.set("__call", call).map_err(lua_message)?;
    table.set_metatable(Some(meta));
    let agent_slot = Arc::clone(&slot);
    table
        .set(
            "for_agent",
            lua.create_function(move |_lua, (name, spec): (String, Table)| {
                if !valid_agent_name(&name) {
                    return Err(mlua::Error::external("invalid agent name"));
                }
                store_permissions(&spec, &agent_slot, Some(ScopeTarget::Agent(name)))
            })
            .map_err(lua_message)?,
        )
        .map_err(lua_message)?;
    let bot_slot = Arc::clone(&slot);
    table
        .set(
            "for_bot",
            lua.create_function(move |_lua, (id, spec): (String, Table)| {
                if !valid_bot_id(&id) {
                    return Err(mlua::Error::external("invalid bot id"));
                }
                store_permissions(&spec, &bot_slot, Some(ScopeTarget::Bot(id)))
            })
            .map_err(lua_message)?,
        )
        .map_err(lua_message)?;
    let source_slot = Arc::clone(&slot);
    table
        .set(
            "for_source",
            lua.create_function(move |_lua, (name, spec): (String, Table)| {
                let source = PermissionSource::parse(&name)
                    .map_err(|error| mlua::Error::external(error.to_string()))?;
                store_permissions(&spec, &source_slot, Some(ScopeTarget::Source(source)))
            })
            .map_err(lua_message)?,
        )
        .map_err(lua_message)?;
    table
        .set(
            "for_project",
            lua.create_function(move |_lua, (path, spec): (String, Table)| {
                if !valid_host_folder(&path) {
                    return Err(mlua::Error::external("invalid project path"));
                }
                store_permissions(
                    &spec,
                    &slot,
                    Some(ScopeTarget::Project(PathBuf::from(path))),
                )
            })
            .map_err(lua_message)?,
        )
        .map_err(lua_message)?;
    Ok(table)
}

pub(in super::super) fn context(lua: &Lua, scope: &HookScope) -> Result<Table, LuaError> {
    let meta = lua.create_table().map_err(lua_message)?;
    meta.set("nativeMemory", scope.native_memory)
        .map_err(lua_message)?;
    let agent_table = lua.create_table().map_err(lua_message)?;
    agent_table
        .set("name", scope.agent.as_str())
        .map_err(lua_message)?;
    agent_table.set("meta", meta).map_err(lua_message)?;
    let ctx = lua.create_table().map_err(lua_message)?;
    ctx.set("session", scope.session.as_str())
        .map_err(lua_message)?;
    ctx.set("agent", agent_table).map_err(lua_message)?;
    ctx.set("source", scope.source.as_str())
        .map_err(lua_message)?;
    ctx.set("thread_id", scope.thread_id.as_str())
        .map_err(lua_message)?;
    ctx.set("project", scope.project.as_str())
        .map_err(lua_message)?;
    ctx.set("unattended", scope.unattended)
        .map_err(lua_message)?;
    Ok(ctx)
}

pub(in super::super) fn subscribed(spec: &Table, kind: &str) -> Result<bool, LuaError> {
    let Some(list) = spec
        .get::<Option<Table>>("subscribe")
        .map_err(lua_message)?
    else {
        return Ok(false);
    };
    for value in list.sequence_values::<String>() {
        if value.map_err(lua_message)? == kind {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(in super::super) fn prompt_text(value: Value) -> Result<String, LuaError> {
    match value {
        Value::String(text) => Ok(text.to_str().map_err(lua_message)?.to_string()),
        Value::UserData(data) => {
            let prompt = data.borrow::<Prompt>().map_err(lua_message)?;
            Ok(prompt.text.clone())
        }
        _ => Err(LuaError::Message(
            "on_prompt must return a prompt or a string".to_string(),
        )),
    }
}

impl UserData for Prompt {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("prepend_context", |_lua, this, recalled: String| {
            let text = if recalled.is_empty() {
                this.text.clone()
            } else {
                format!("{recalled}\n\n{}", this.text)
            };
            Ok(Prompt { text })
        });
    }

    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("text", |_lua, this| Ok(this.text.clone()));
    }
}
