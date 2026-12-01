use crate::error::LuaError;

pub(crate) fn bounded(value: &str, limit: usize, label: &str) -> Result<(), LuaError> {
    if value.contains('\0') {
        return Err(LuaError::Message(format!("{label} contains a null byte")));
    }
    if value.len() > limit {
        return Err(LuaError::Message(format!("{label} is too long")));
    }
    Ok(())
}

pub(crate) fn optional_text(
    value: Option<String>,
    limit: usize,
    label: &str,
) -> Result<Option<String>, LuaError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let value = value.trim().to_string();
    if value.is_empty() {
        return Ok(None);
    }
    bounded(&value, limit, label)?;
    if value.contains(['\n', '\r']) {
        return Err(LuaError::Message(format!("{label} contains a newline")));
    }
    Ok(Some(value))
}
