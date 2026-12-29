use super::install_launch::lua_string;
use super::*;

pub(super) fn write_catalog(dir: &Path, specs: &[AgentSpec]) -> Result<(), String> {
    let path = dir.join("agents.lua");
    let tmp = dir.join(".agents.lua.tmp");
    std::fs::write(&tmp, render_catalog(specs))
        .map_err(|source| format!("failed to write {}: {source}", tmp.display()))?;
    std::fs::rename(&tmp, &path)
        .map_err(|source| format!("failed to write {}: {source}", path.display()))?;
    Ok(())
}

pub(super) fn render_catalog(specs: &[AgentSpec]) -> String {
    let mut out = String::new();
    for spec in specs {
        out.push_str("mancer.agent({\n  name = ");
        out.push_str(&lua_string(&spec.name));
        out.push_str(",\n  argv = { ");
        for (index, word) in spec.argv.iter().enumerate() {
            if index > 0 {
                out.push_str(", ");
            }
            out.push_str(&lua_string(word));
        }
        out.push_str(" },\n");
        if !spec.system.is_empty() {
            out.push_str("  system = ");
            out.push_str(&lua_string(&spec.system));
            out.push_str(",\n");
        }
        if let Some(model) = &spec.model {
            out.push_str("  model = ");
            out.push_str(&lua_string(model));
            out.push_str(",\n");
        }
        if let Some(thinking) = &spec.thinking {
            out.push_str("  thinking = ");
            out.push_str(&lua_string(thinking));
            out.push_str(",\n");
        }
        if let Some(folder) = &spec.default_folder {
            out.push_str("  default_folder = ");
            out.push_str(&lua_string(folder));
            out.push_str(",\n");
        }
        if !spec.env.is_empty() {
            out.push_str("  env = { ");
            for (index, (key, value)) in spec.env.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                out.push_str(key);
                out.push_str(" = ");
                out.push_str(&lua_string(value));
            }
            out.push_str(" },\n");
        }
        if spec.require_review {
            out.push_str("  require_review = true,\n");
        }
        out.push_str("})\n");
    }
    out
}
