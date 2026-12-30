use super::*;

fn project() -> String {
    match std::env::temp_dir().canonicalize() {
        Ok(path) => path.display().to_string(),
        Err(error) => panic!("{error}"),
    }
}

fn draft(name: &str) -> Draft {
    Draft::persistent(name, project(), "sleep 1")
}

#[test]
fn a_bad_name_is_rejected() -> Result<(), String> {
    let error = match Spec::parse(draft("a/b")) {
        Ok(_) => return Err("the name was accepted".to_string()),
        Err(error) => error,
    };
    if error.to_string().contains("name") {
        Ok(())
    } else {
        Err(error.to_string())
    }
}

#[test]
fn a_secret_handle_is_rejected() -> Result<(), String> {
    let mut draft = draft("api");
    draft.secret = true;
    let error = match Spec::parse(draft) {
        Ok(_) => return Err("the secret was accepted".to_string()),
        Err(error) => error,
    };
    if error.to_string().contains("secret") {
        Ok(())
    } else {
        Err(error.to_string())
    }
}

#[test]
fn a_remote_health_url_is_rejected() -> Result<(), String> {
    let mut draft = draft("api");
    draft.health = Some(DraftHealth::Http {
        url: "http://example.com/health".to_string(),
        every: "10s".to_string(),
    });
    let error = match Spec::parse(draft) {
        Ok(_) => return Err("the url was accepted".to_string()),
        Err(error) => error,
    };
    if error.to_string().contains("loopback") {
        Ok(())
    } else {
        Err(error.to_string())
    }
}

#[test]
fn a_cycle_is_rejected() -> Result<(), String> {
    let mut first = draft("api");
    first.depends_on = vec!["db".to_string()];
    let mut second = draft("db");
    second.depends_on = vec!["api".to_string()];
    let specs = vec![
        Spec::parse(first).map_err(|error| error.to_string())?,
        Spec::parse(second).map_err(|error| error.to_string())?,
    ];
    match validate_persistent(&specs) {
        Ok(()) => Err("the cycle was accepted".to_string()),
        Err(error) if error.to_string().contains("cycle") => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

#[test]
fn a_shell_command_fails_to_load() {
    let mut draft = draft("api");
    draft.run = "sleep 1; rm -rf /".to_string();
    assert!(Spec::parse(draft).is_err());
}

#[test]
fn port_substitution_touches_only_the_port_token() -> Result<(), String> {
    assert_eq!(apply_port("echo ${port} $HOME", 41000), "echo 41000 $HOME");
    let mut draft = draft("api");
    draft.run = "echo ${port}".to_string();
    draft.health = Some(DraftHealth::Http {
        url: "http://127.0.0.1:${port}/health".to_string(),
        every: "10s".to_string(),
    });
    let spec = Spec::parse(draft).map_err(|error| error.to_string())?;
    assert_eq!(apply_port(&spec.run, 41021), "echo 41021");
    let Health::Http { url, .. } = &spec.health else {
        panic!("health was not http");
    };
    if apply_port(url, 41021) != "http://127.0.0.1:41021/health" {
        return Err(apply_port(url, 41021));
    }
    Ok(())
}

#[test]
fn a_supervision_change_keeps_the_same_process() -> Result<(), String> {
    let before = Spec::parse(draft("api")).map_err(|error| error.to_string())?;
    let mut after = before.clone();
    after.policy = RestartPolicy::Never;
    after.max_starts = 2;
    after.on_crash = OnCrash::Investigate;
    assert!(before.same_process(&after));
    after.run = "sleep 2".to_string();
    assert!(!before.same_process(&after));
    Ok(())
}
