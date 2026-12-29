use super::*;

fn project(name: &str) -> Result<PathBuf, LuaError> {
    let path = std::env::temp_dir().join(format!("mancer-perm-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).map_err(|source| LuaError::Io {
        path: path.clone(),
        source,
    })?;
    Ok(path)
}

fn query<'a>(
    kind: ToolKind,
    command: Option<&'a str>,
    paths: &'a [PathBuf],
    project: &'a Path,
    config: Option<&'a Path>,
) -> Query<'a> {
    Query {
        kind,
        command,
        paths,
        project,
        config,
        agent: None,
        bot_id: None,
        source: PermissionSource::Manual,
        tool: None,
    }
}

#[test]
fn balanced_preset_matches_the_design_rules() -> Result<(), LuaError> {
    let permissions = Permissions::balanced()?;
    let root = project("design")?;
    let file = root.join("src/main.rs");
    let allow_cargo = permissions.decide(&query(
        ToolKind::Execute,
        Some("cargo test"),
        &[],
        &root,
        None,
    ));
    assert_eq!(allow_cargo, Outcome::Allow);
    let allow_args = permissions.decide(&query(
        ToolKind::Execute,
        Some("cargo test --lib"),
        &[],
        &root,
        None,
    ));
    assert_eq!(allow_args, Outcome::Allow);
    let deny_rm = permissions.decide(&query(
        ToolKind::Execute,
        Some("rm -rf /tmp/x"),
        &[],
        &root,
        None,
    ));
    assert_eq!(deny_rm, Outcome::Deny);
    let ask_echo = permissions.decide(&query(
        ToolKind::Execute,
        Some("echo hello"),
        &[],
        &root,
        None,
    ));
    assert_eq!(ask_echo, Outcome::Ask);
    let paths = [file];
    let inside = permissions.decide(&query(ToolKind::Edit, None, &paths, &root, None));
    assert_eq!(inside, Outcome::Allow);
    let outside_paths = [PathBuf::from("/etc/passwd")];
    let outside = permissions.decide(&query(ToolKind::Edit, None, &outside_paths, &root, None));
    assert_eq!(outside, Outcome::Ask);
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn a_compound_cargo_command_is_denied() -> Result<(), LuaError> {
    let permissions = Permissions::balanced()?;
    let root = project("compound")?;
    let outcome = permissions.decide(&query(
        ToolKind::Execute,
        Some("cargo test && rm -rf /"),
        &[],
        &root,
        None,
    ));
    assert_eq!(outcome, Outcome::Deny);
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn cargo_tester_is_not_allowed() -> Result<(), LuaError> {
    let permissions = Permissions::balanced()?;
    let root = project("tester")?;
    let outcome = permissions.decide(&query(
        ToolKind::Execute,
        Some("cargo tester"),
        &[],
        &root,
        None,
    ));
    assert_eq!(outcome, Outcome::Ask);
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn a_symlink_outside_the_project_is_not_inside() -> Result<(), LuaError> {
    let permissions = Permissions::balanced()?;
    let root = project("symlink")?;
    let outside = project("symlink-out")?;
    let link = root.join("link");
    std::os::unix::fs::symlink(&outside, &link).map_err(|source| LuaError::Io {
        path: link.clone(),
        source,
    })?;
    let paths = [link.join("secret")];
    let outcome = permissions.decide(&query(ToolKind::Edit, None, &paths, &root, None));
    assert_eq!(outcome, Outcome::Ask);
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);
    Ok(())
}

#[test]
fn a_second_location_outside_the_project_is_not_allowed() -> Result<(), LuaError> {
    let permissions = Permissions::balanced()?;
    let root = project("locations")?;
    let paths = [root.join("src/main.rs"), PathBuf::from("/etc/passwd")];
    let outcome = permissions.decide(&query(ToolKind::Edit, None, &paths, &root, None));
    assert_eq!(outcome, Outcome::Ask);
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn a_config_path_is_outside_the_allow() -> Result<(), LuaError> {
    let permissions = Permissions::balanced()?;
    let root = project("config")?;
    let config = root.join("examples/config");
    std::fs::create_dir_all(&config).map_err(|source| LuaError::Io {
        path: config.clone(),
        source,
    })?;
    let paths = [config.join("config.lua")];
    let outcome = permissions.decide(&query(ToolKind::Edit, None, &paths, &root, Some(&config)));
    assert_eq!(outcome, Outcome::Ask);
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn a_read_outside_the_project_asks() -> Result<(), LuaError> {
    let permissions = Permissions::balanced()?;
    let root = project("read")?;
    let paths = [PathBuf::from("/etc/passwd")];
    let outcome = permissions.decide(&query(ToolKind::Read, None, &paths, &root, None));
    assert_eq!(outcome, Outcome::Ask);
    let inside = [root.join("notes.md")];
    let allowed = permissions.decide(&query(ToolKind::Read, None, &inside, &root, None));
    assert_eq!(allowed, Outcome::Allow);
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn chief_is_rejected() -> Result<(), LuaError> {
    match parse_spec(None, Some("chief"), None, None, Vec::new()) {
        Err(LuaError::Message(message)) if message.contains("chief") => Ok(()),
        Err(error) => Err(error),
        Ok(_) => Err(LuaError::Message(
            "the chief decider was accepted".to_string(),
        )),
    }
}
