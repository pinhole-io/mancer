//! Edits the restart policy inside a `mancer.service` Lua source.
//!
//! The edit touches only the policy, so comments and other config in the file stay.

use std::ops::Range;

use mancer_services::{RestartPolicy, Spec, lua_source};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Word,
    Text,
    Mark(u8),
}

#[derive(Clone, Debug)]
struct Token {
    kind: Kind,
    span: Range<usize>,
}

/// Returns `source` with the restart policy of `spec` set to `policy`.
///
/// `None` means the source holds no editable `mancer.service` table for that name.
pub fn with_restart_policy(source: &str, spec: &Spec, policy: RestartPolicy) -> Option<String> {
    if source == lua_source(spec) {
        let mut next = spec.clone();
        next.policy = policy;
        return Some(lua_source(&next));
    }
    let tokens = tokenize(source)?;
    let value = format!("\"{}\"", policy.as_str());
    for (index, window) in tokens.windows(3).enumerate() {
        let [owner, dot, call] = window else {
            continue;
        };
        if word(source, owner) != Some("mancer")
            || dot.kind != Kind::Mark(b'.')
            || word(source, call) != Some("service")
        {
            continue;
        }
        let mut open = index + 3;
        if tokens.get(open)?.kind == Kind::Mark(b'(') {
            open += 1;
        }
        let Some(table) = Table::at(&tokens, open) else {
            continue;
        };
        let named = table
            .field(source, "name")
            .and_then(|at| tokens.get(at))
            .and_then(|token| text(source, token));
        if named != Some(spec.name.as_str()) {
            continue;
        }
        let Some(restart) = table.field(source, "restart") else {
            return Some(table.insert(source, &format!("restart = {{ policy = {value} }}")));
        };
        let restart = Table::at(&tokens, restart)?;
        let Some(at) = restart.field(source, "policy") else {
            return Some(restart.insert(source, &format!("policy = {value}")));
        };
        let current = tokens.get(at)?;
        text(source, current)?;
        return Some(splice(source, current.span.clone(), &value));
    }
    None
}

struct Table<'a> {
    tokens: &'a [Token],
    open: usize,
    close: usize,
}

impl<'a> Table<'a> {
    fn at(tokens: &'a [Token], open: usize) -> Option<Self> {
        if tokens.get(open)?.kind != Kind::Mark(b'{') {
            return None;
        }
        let mut depth = 0usize;
        for (index, token) in tokens.iter().enumerate().skip(open) {
            match token.kind {
                Kind::Mark(b'{' | b'(' | b'[') => depth += 1,
                Kind::Mark(b'}' | b')' | b']') => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        return Some(Self {
                            tokens,
                            open,
                            close: index,
                        });
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// Index of the value token of a top-level `key = value` field.
    fn field(&self, source: &str, key: &str) -> Option<usize> {
        let mut depth = 0usize;
        let mut start = true;
        for index in self.open + 1..self.close {
            let token = self.tokens.get(index)?;
            if depth == 0 && start && word(source, token) == Some(key) {
                let equals = self.tokens.get(index + 1)?;
                if equals.kind == Kind::Mark(b'=') {
                    return Some(index + 2);
                }
            }
            start = false;
            match token.kind {
                Kind::Mark(b'{' | b'(' | b'[') => depth += 1,
                Kind::Mark(b'}' | b')' | b']') => depth = depth.saturating_sub(1),
                Kind::Mark(b',' | b';') if depth == 0 => start = true,
                _ => {}
            }
        }
        None
    }

    fn insert(&self, source: &str, field: &str) -> String {
        let at = self.tokens.get(self.open).map_or(0, |token| token.span.end);
        splice(source, at..at, &format!(" {field},"))
    }
}

fn splice(source: &str, span: Range<usize>, value: &str) -> String {
    let mut out = String::with_capacity(source.len() + value.len());
    out.push_str(source.get(..span.start).unwrap_or_default());
    out.push_str(value);
    out.push_str(source.get(span.end..).unwrap_or_default());
    out
}

fn word<'s>(source: &'s str, token: &Token) -> Option<&'s str> {
    (token.kind == Kind::Word)
        .then(|| source.get(token.span.clone()))
        .flatten()
}

fn text<'s>(source: &'s str, token: &Token) -> Option<&'s str> {
    if token.kind != Kind::Text {
        return None;
    }
    let raw = source.get(token.span.clone())?;
    let inner = raw.get(1..raw.len().checked_sub(1)?)?;
    (raw.starts_with(['"', '\'']) && !inner.contains('\\')).then_some(inner)
}

fn tokenize(source: &str) -> Option<Vec<Token>> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let start = at;
        if byte.is_ascii_whitespace() {
            at += 1;
            continue;
        }
        if bytes.get(at..at + 2) == Some(b"--") {
            at = match long_bracket(bytes, at + 2) {
                Some(end) => end?,
                None => bytes
                    .get(at..)?
                    .iter()
                    .position(|&b| b == b'\n')
                    .map_or(bytes.len(), |offset| at + offset),
            };
            continue;
        }
        let kind = if byte == b'"' || byte == b'\'' {
            at += 1;
            loop {
                match *bytes.get(at)? {
                    b'\\' => at += 2,
                    b if b == byte => {
                        at += 1;
                        break;
                    }
                    _ => at += 1,
                }
            }
            Kind::Text
        } else if let Some(end) = long_bracket(bytes, at) {
            at = end?;
            Kind::Text
        } else if byte.is_ascii_alphanumeric() || byte == b'_' {
            while bytes
                .get(at)
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
            {
                at += 1;
            }
            Kind::Word
        } else {
            at += 1;
            Kind::Mark(byte)
        };
        tokens.push(Token {
            kind,
            span: start..at,
        });
    }
    Some(tokens)
}

/// `Some(end)` when a long bracket opens at `at`. `end` is `None` when it never closes.
fn long_bracket(bytes: &[u8], at: usize) -> Option<Option<usize>> {
    if bytes.get(at) != Some(&b'[') {
        return None;
    }
    let level = bytes
        .get(at + 1..)?
        .iter()
        .take_while(|&&b| b == b'=')
        .count();
    if bytes.get(at + 1 + level) != Some(&b'[') {
        return None;
    }
    let mut close = vec![b']'];
    close.extend(std::iter::repeat_n(b'=', level));
    close.push(b']');
    let body = at + 2 + level;
    let end = bytes
        .get(body..)
        .and_then(|rest| rest.windows(close.len()).position(|w| w == close))
        .map(|offset| body + offset + close.len());
    Some(end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mancer_services::Draft;

    fn spec() -> Result<Spec, String> {
        let project = std::env::temp_dir().display().to_string();
        Spec::parse(Draft::persistent("api", project, "sleep 1")).map_err(|error| error.to_string())
    }

    #[test]
    fn a_policy_edit_keeps_the_rest_of_the_file() -> Result<(), String> {
        let spec = spec()?;
        let source = "-- note\nmancer.service({ name = \"db\", restart = { policy = \"always\" } })\nmancer.service {\n  name = 'api',\n  restart = { policy = \"on-failure\", max = 3 },\n}\n";
        let next = with_restart_policy(source, &spec, RestartPolicy::Never).ok_or("no edit")?;
        assert_eq!(next, source.replace("\"on-failure\"", "\"never\""));
        Ok(())
    }

    #[test]
    fn a_missing_policy_is_inserted() -> Result<(), String> {
        let spec = spec()?;
        let bare = "mancer.service({ name = \"api\" })";
        assert_eq!(
            with_restart_policy(bare, &spec, RestartPolicy::Always).as_deref(),
            Some("mancer.service({ restart = { policy = \"always\" }, name = \"api\" })")
        );
        let partial = "mancer.service({ name = \"api\", restart = { max = 2 } })";
        assert_eq!(
            with_restart_policy(partial, &spec, RestartPolicy::Never).as_deref(),
            Some("mancer.service({ name = \"api\", restart = { policy = \"never\", max = 2 } })")
        );
        Ok(())
    }

    #[test]
    fn a_generated_source_is_regenerated() -> Result<(), String> {
        let spec = spec()?;
        let next = with_restart_policy(&lua_source(&spec), &spec, RestartPolicy::Never)
            .ok_or("no edit")?;
        assert!(next.contains("policy = \"never\""));
        Ok(())
    }

    #[test]
    fn a_commented_or_computed_service_is_not_edited() -> Result<(), String> {
        let spec = spec()?;
        let commented = "--[[ mancer.service({ name = \"api\" }) ]]\n";
        assert_eq!(
            with_restart_policy(commented, &spec, RestartPolicy::Never),
            None
        );
        let computed = "mancer.service({ name = \"api\", restart = shared })";
        assert_eq!(
            with_restart_policy(computed, &spec, RestartPolicy::Never),
            None
        );
        Ok(())
    }
}
