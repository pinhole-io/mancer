use super::*;

fn spec(source: RequestSource) -> ApprovalSpec {
    ApprovalSpec {
        source,
        kind: ToolKind::Execute,
        title: "Approve tool call: rm".to_string(),
        command: Some("rm".to_string()),
        path: None,
        project: Some("/work/acme".to_string()),
        resource: None,
        input: String::new(),
        requires_human: false,
    }
}

#[test]
fn query_scope_follows_the_caller_and_a_human_lock_stays() {
    let folder = PathBuf::from("/work/acme");
    let job = spec(RequestSource::Agent {
        agent: "harn".to_string(),
        thread_id: "job-1".to_string(),
    });
    let query = scoped_query(&job, &folder, Vec::new());
    assert_eq!(query.source, PermissionSource::Schedule);
    assert_eq!(query.agent.as_deref(), Some("harn"));
    assert_eq!(query.tool.as_deref(), Some("rm"));
    let desk = spec(RequestSource::Agent {
        agent: "harn".to_string(),
        thread_id: "main".to_string(),
    });
    assert_eq!(
        scoped_query(&desk, &folder, Vec::new()).source,
        PermissionSource::Manual
    );
    let chief = spec(RequestSource::Chief {
        thread_id: "job-2".to_string(),
    });
    assert_eq!(
        scoped_query(&chief, &folder, Vec::new()).source,
        PermissionSource::Schedule
    );
    let mut locked = desk;
    locked.requires_human = true;
    assert!(locked.forbids_allow_always());
}
