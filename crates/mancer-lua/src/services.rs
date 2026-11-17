//! `mancer.service` records a spec. Rust validates it before a process starts.

use std::sync::Mutex;

use mlua::{Table, Value};

use mancer_services::{Draft, DraftHealth, Spec, validate_persistent};

pub fn store_service(spec: &Table, slot: &Mutex<Vec<Spec>>) -> mlua::Result<()> {
    if slot
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .len()
        >= 64
    {
        return Err(mlua::Error::external("too many services"));
    }
    let parsed =
        Spec::parse(read_draft(spec)?).map_err(|error| mlua::Error::external(error.to_string()))?;
    let mut slot = slot.lock().unwrap_or_else(|poison| poison.into_inner());
    if slot.iter().any(|current| current.name == parsed.name) {
        return Err(mlua::Error::external(format!(
            "duplicate service {}",
            parsed.name
        )));
    }
    slot.push(parsed);
    Ok(())
}

pub fn finish(slot: &Mutex<Vec<Spec>>) -> Result<Vec<Spec>, mlua::Error> {
    let specs = slot
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone();
    validate_persistent(&specs).map_err(|error| mlua::Error::external(error.to_string()))?;
    Ok(specs)
}

fn read_draft(spec: &Table) -> mlua::Result<Draft> {
    let mut env = Vec::new();
    let mut secret = false;
    if let Some(table) = spec.get::<Option<Table>>("env")? {
        for pair in table.pairs::<String, Value>() {
            let (key, value) = pair?;
            match value {
                Value::String(text) => env.push((key, text.to_str()?.to_string())),
                Value::Nil => {}
                _ => secret = true,
            }
        }
    }
    let health = read_health(spec)?;
    let mut depends_on = Vec::new();
    if let Some(list) = spec.get::<Option<Table>>("depends_on")? {
        for value in list.sequence_values::<String>() {
            depends_on.push(value?);
        }
    }
    let (restart_policy, restart_backoff, restart_max) = read_restart(spec)?;
    Ok(Draft {
        name: spec.get("name")?,
        project: spec.get("project")?,
        run: spec.get("run")?,
        env,
        health,
        depends_on,
        restart_policy,
        restart_backoff,
        restart_max,
        on_crash: spec.get::<Option<String>>("on_crash")?.unwrap_or_default(),
        session_id: None,
        secret,
        backoff: None,
    })
}

fn read_health(spec: &Table) -> mlua::Result<Option<DraftHealth>> {
    let Some(table) = spec.get::<Option<Table>>("health")? else {
        return Ok(None);
    };
    let every = table.get::<Option<String>>("every")?.unwrap_or_default();
    if let Some(url) = table.get::<Option<String>>("http")? {
        return Ok(Some(DraftHealth::Http { url, every }));
    }
    if let Some(run) = table.get::<Option<String>>("command")? {
        return Ok(Some(DraftHealth::Command { run, every }));
    }
    if table.contains_key("tcp")? {
        let port = match table.get::<Value>("tcp")? {
            Value::Boolean(_) | Value::Nil => None,
            Value::Integer(port) => {
                let port =
                    u16::try_from(port).map_err(|_| mlua::Error::external("invalid tcp port"))?;
                if port == 0 {
                    return Err(mlua::Error::external("invalid tcp port"));
                }
                Some(port)
            }
            _ => return Err(mlua::Error::external("invalid tcp health check")),
        };
        return Ok(Some(DraftHealth::Tcp { port, every }));
    }
    Ok(Some(DraftHealth::Process { every }))
}

fn read_restart(spec: &Table) -> mlua::Result<(String, String, Option<u32>)> {
    let Some(table) = spec.get::<Option<Table>>("restart")? else {
        return Ok((String::new(), String::new(), None));
    };
    let policy = table.get::<Option<String>>("policy")?.unwrap_or_default();
    let backoff = table.get::<Option<String>>("backoff")?.unwrap_or_default();
    let max = match table.get::<Value>("max")? {
        Value::Nil => None,
        Value::Integer(value) => {
            let value =
                u32::try_from(value).map_err(|_| mlua::Error::external("invalid restart max"))?;
            Some(value)
        }
        _ => return Err(mlua::Error::external("invalid restart max")),
    };
    Ok((policy, backoff, max))
}

pub fn is_service_source(path: &std::path::Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    if parent.file_name().is_some_and(|name| name == "services") {
        return true;
    }
    parent.file_name().is_some_and(|name| name == "agent")
        && parent
            .parent()
            .and_then(|path| path.file_name())
            .is_some_and(|name| name == "automations")
}
