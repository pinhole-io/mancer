use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use mlua::Table;

use crate::error::LuaError;

const KEY_CAP: usize = 128;

pub(super) fn load(table: &Table, path: &Path) -> Result<(), LuaError> {
    if !path.is_file() {
        return Ok(());
    }
    let text = fs::read_to_string(path).map_err(|source| LuaError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    for (count, (key, value)) in decode(&text).into_iter().enumerate() {
        if count >= KEY_CAP {
            break;
        }
        table
            .set(key.as_str(), value.as_str())
            .map_err(super::lua_message)?;
    }
    Ok(())
}

pub(super) fn save(table: &Table, path: &Path) -> Result<(), LuaError> {
    let mut pairs = Vec::new();
    for pair in table.pairs::<String, String>() {
        let (key, value) = pair.map_err(super::lua_message)?;
        if key.len() > 256 || value.len() > 4096 || pairs.len() >= KEY_CAP {
            continue;
        }
        pairs.push((key, value));
    }
    write_private(path, encode(&pairs).as_bytes())
}

fn decode(text: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let bytes = text.trim().as_bytes();
    if bytes.first() != Some(&b'{') || bytes.last() != Some(&b'}') {
        return pairs;
    }
    let mut index = 1usize;
    while index + 1 < bytes.len() {
        skip_ws(bytes, &mut index);
        if bytes.get(index) == Some(&b'}') {
            break;
        }
        if bytes.get(index) == Some(&b',') {
            index += 1;
            skip_ws(bytes, &mut index);
        }
        let Some(key) = read_string(bytes, &mut index) else {
            break;
        };
        skip_ws(bytes, &mut index);
        if bytes.get(index) != Some(&b':') {
            break;
        }
        index += 1;
        skip_ws(bytes, &mut index);
        let Some(value) = read_string(bytes, &mut index) else {
            break;
        };
        if key.len() <= 256 && value.len() <= 4096 && !key.contains('\0') && !value.contains('\0') {
            pairs.push((key, value));
        }
    }
    pairs
}

fn encode(pairs: &[(String, String)]) -> String {
    let mut out = String::from("{\n");
    for (index, (key, value)) in pairs.iter().enumerate() {
        if index > 0 {
            out.push_str(",\n");
        }
        out.push_str("  ");
        push_string(&mut out, key);
        out.push_str(": ");
        push_string(&mut out, value);
    }
    out.push_str("\n}\n");
    out
}

fn skip_ws(bytes: &[u8], index: &mut usize) {
    while bytes.get(*index).is_some_and(u8::is_ascii_whitespace) {
        *index += 1;
    }
}

fn read_string(bytes: &[u8], index: &mut usize) -> Option<String> {
    if bytes.get(*index) != Some(&b'"') {
        return None;
    }
    *index += 1;
    let mut out = Vec::new();
    while let Some(byte) = bytes.get(*index).copied() {
        *index += 1;
        match byte {
            b'"' => return String::from_utf8(out).ok(),
            b'\\' => {
                let next = bytes.get(*index).copied()?;
                *index += 1;
                match next {
                    b'"' => out.push(b'"'),
                    b'\\' => out.push(b'\\'),
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'u' => {
                        let hex = bytes.get(*index..*index + 4)?;
                        *index += 4;
                        let text = std::str::from_utf8(hex).ok()?;
                        let code = u32::from_str_radix(text, 16).ok()?;
                        let ch = char::from_u32(code)?;
                        out.extend(ch.to_string().into_bytes());
                    }
                    _ => return None,
                }
            }
            byte if byte < 0x20 => return None,
            byte => out.push(byte),
        }
    }
    None
}

fn push_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => out.push_str(&format!("\\u{:04x}", u32::from(ch))),
            ch => out.push(ch),
        }
    }
    out.push('"');
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), LuaError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|source| LuaError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).map_err(|source| {
                LuaError::Io {
                    path: parent.to_path_buf(),
                    source,
                }
            })?;
        }
    }
    let tmp = path.with_extension("json.tmp");
    {
        let mut file = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true)
                    .mode(0o600)
                    .open(&tmp)
            }
            #[cfg(not(unix))]
            {
                OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true)
                    .open(&tmp)
            }
        }
        .map_err(|source| LuaError::Io {
            path: tmp.clone(),
            source,
        })?;
        file.write_all(bytes).map_err(|source| LuaError::Io {
            path: tmp.clone(),
            source,
        })?;
    }
    fs::rename(&tmp, path).map_err(|source| LuaError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|source| {
            LuaError::Io {
                path: path.to_path_buf(),
                source,
            }
        })?;
    }
    Ok(())
}
