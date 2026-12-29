use super::opt::{
    delegate_key, opt_body, parse_bot_id, plan_steps, plan_text, req_body, review_root,
    shell_not_denied,
};
use super::*;

pub(super) async fn exec_bots_list(ctx: &ChiefToolContext) -> Result<Value, String> {
    let list = ctx.bots.list_bots().await?;
    serde_json::to_value(list).map_err(|err| err.to_string())
}

pub(super) async fn exec_bots_status(
    ctx: &ChiefToolContext,
    args: &Value,
) -> Result<Value, String> {
    let id = parse_bot_id(args)?;
    let summary = ctx.bots.get_bot_summary(&id).await?;
    serde_json::to_value(summary).map_err(|err| err.to_string())
}

pub(super) async fn exec_bots_create(
    ctx: &ChiefToolContext,
    args: &Value,
) -> Result<Value, String> {
    let id = parse_bot_id(args)?;
    let name = req_str(args, "name", "non-empty display name string")?;
    let vm_mode = match opt_str(args, "vm_mode").as_deref().unwrap_or("coding") {
        "coding" => BotVmMode::Coding,
        "browser" => BotVmMode::Browser,
        "hybrid" => BotVmMode::Hybrid,
        other => {
            return Err(format!(
                "invalid `vm_mode` '{other}': expected one of 'coding', 'browser', or 'hybrid'"
            ));
        }
    };
    let project = opt_str(args, "project");
    if let Some(proj) = project.as_deref()
        && !valid_host_folder(proj)
    {
        return Err(format!(
            "invalid `project` folder '{proj}': expected an existing non-root directory path"
        ));
    }
    require_chief_approval(
        ctx,
        "chief.bots.create",
        &format!("chief.bots.create: {}", id.as_str()),
        &ctx.folder,
        args,
    )
    .await?;
    let cfg = BotConfig {
        id: id.clone(),
        name,
        role_prompt: opt_str(args, "role_prompt").unwrap_or_default(),
        vm_mode,
        model: String::new(),
        thinking: String::new(),
        profile_id: None,
        credential_aliases: Vec::new(),
        project,
    };
    let res = ctx.bots.save_bot(cfg).await;
    let _ = ctx
        .jobs
        .audit("chief.bots.create", id.as_str(), res.is_ok());
    serde_json::to_value(res?).map_err(|err| err.to_string())
}

pub(super) async fn exec_bots_delegate(
    ctx: &ChiefToolContext,
    args: &Value,
) -> Result<Value, String> {
    let id = parse_bot_id(args)?;
    let prompt = req_body(args, "prompt")?;
    require_chief_approval(
        ctx,
        "chief.bots.delegate",
        &format!("chief.bots.delegate: {}", id.as_str()),
        &ctx.folder,
        args,
    )
    .await?;
    let res = ctx.bots.wake_bot(&id, Some(prompt)).await;
    let _ = ctx
        .jobs
        .audit("chief.bots.delegate", id.as_str(), res.is_ok());
    serde_json::to_value(res?).map_err(|err| err.to_string())
}

pub(super) async fn exec_bots_wake(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let id = parse_bot_id(args)?;
    let prompt = opt_body(args, "prompt")?;
    require_chief_approval(
        ctx,
        "chief.bots.wake",
        &format!("chief.bots.wake: {}", id.as_str()),
        &ctx.folder,
        args,
    )
    .await?;
    let res = ctx.bots.wake_bot(&id, prompt).await;
    let _ = ctx.jobs.audit("chief.bots.wake", id.as_str(), res.is_ok());
    serde_json::to_value(res?).map_err(|err| err.to_string())
}

pub(super) async fn exec_bots_pause(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let id = parse_bot_id(args)?;
    require_chief_approval(
        ctx,
        "chief.bots.pause",
        &format!("chief.bots.pause: {}", id.as_str()),
        &ctx.folder,
        args,
    )
    .await?;
    let res = ctx.bots.pause_bot(&id).await;
    let _ = ctx.jobs.audit("chief.bots.pause", id.as_str(), res.is_ok());
    serde_json::to_value(res?).map_err(|err| err.to_string())
}

pub(super) async fn exec_sessions_read(
    ctx: &ChiefToolContext,
    args: &Value,
) -> Result<Value, String> {
    let thread_id = req_str(args, "thread_id", "non-empty agent thread id")?;
    let agent = opt_str(args, "agent");
    ctx.sessions.read_thread(thread_id, agent).await
}

pub(super) async fn exec_sessions_delegate(
    ctx: &ChiefToolContext,
    args: &Value,
) -> Result<Value, String> {
    let key = delegate_key(args)?;
    let prompt = key.prompt;
    let agent = key.agent;
    let thread_id = key.thread_id;
    let worktree = key.worktree;
    require_chief_approval(
        ctx,
        "chief.sessions.delegate",
        "chief.sessions.delegate",
        &ctx.folder,
        args,
    )
    .await?;
    let res = ctx
        .sessions
        .prompt_on(
            &prompt,
            thread_id.is_none(),
            worktree,
            thread_id.as_deref(),
            agent.as_deref(),
        )
        .await;
    let _ = ctx
        .jobs
        .audit("chief.sessions.delegate", "session", res.is_ok());
    res
}

pub(super) async fn exec_automations_save(
    ctx: &ChiefToolContext,
    args: &Value,
) -> Result<Value, String> {
    let name = req_str(args, "name", "non-empty automation name string")?;
    let when = req_str(args, "when", "non-empty schedule expression or timestamp")?;
    let prompt = req_body(args, "prompt")?;
    let worktree = opt_bool(args, "worktree")?;
    require_chief_approval(
        ctx,
        "chief.automations.save",
        "chief.automations.save",
        &ctx.folder,
        args,
    )
    .await?;
    let project = opt_str(args, "project").unwrap_or_else(|| ctx.folder.display().to_string());
    ctx.jobs.save_agent(
        &ctx.lua,
        &AgentDraft {
            name,
            kind: opt_str(args, "kind").unwrap_or_else(|| "schedule".to_string()),
            when,
            prompt,
            project,
            agent: "chief".to_string(),
            target_agent: opt_str(args, "target").unwrap_or_else(|| "mine".to_string()),
            reason: opt_str(args, "reason").unwrap_or_else(|| "chief".to_string()),
            worktree,
        },
    )?;
    Ok(json!({ "ok": true }))
}

pub(super) async fn exec_automations_pause(
    ctx: &ChiefToolContext,
    args: &Value,
) -> Result<Value, String> {
    require_chief_approval(
        ctx,
        "chief.automations.pause",
        "chief.automations.pause",
        &ctx.folder,
        args,
    )
    .await?;
    ctx.jobs.pause_all();
    ctx.jobs.audit("chief.automations.pause", "all", true)?;
    Ok(json!({ "ok": true }))
}

pub(super) async fn exec_automations_resume(
    ctx: &ChiefToolContext,
    args: &Value,
) -> Result<Value, String> {
    require_chief_approval(
        ctx,
        "chief.automations.resume",
        "chief.automations.resume",
        &ctx.folder,
        args,
    )
    .await?;
    ctx.jobs.resume_all();
    ctx.jobs.audit("chief.automations.resume", "all", true)?;
    Ok(json!({ "ok": true }))
}

pub(super) async fn exec_services_start(
    ctx: &ChiefToolContext,
    args: &Value,
) -> Result<Value, String> {
    let name = req_str(args, "name", "non-empty service name string")?;
    let project = opt_str(args, "project").unwrap_or_else(|| ctx.folder.display().to_string());
    let run = req_str(args, "run", "non-empty command string")?;
    let project_path = PathBuf::from(&project);
    shell_not_denied(&ctx.lua, &project_path, &run)?;
    require_chief_approval(
        ctx,
        "chief.services.start",
        &format!("chief.services.start: {run}"),
        &project_path,
        args,
    )
    .await?;
    let res = services::run(
        &ctx.services,
        &ctx.lua,
        ServiceOp::Start {
            session_id: "chief".to_string(),
            name: name.clone(),
            project,
            run,
        },
    );
    ctx.jobs.audit("chief.services.start", &name, res.is_ok())?;
    res
}

pub(super) async fn exec_services_stop(
    ctx: &ChiefToolContext,
    args: &Value,
) -> Result<Value, String> {
    let id = req_str(args, "id", "non-empty service ID string")?;
    require_chief_approval(
        ctx,
        "chief.services.stop",
        &format!("chief.services.stop: {id}"),
        &ctx.folder,
        args,
    )
    .await?;
    let res = services::run(&ctx.services, &ctx.lua, ServiceOp::Stop(id.clone()));
    ctx.jobs.audit("chief.services.stop", &id, res.is_ok())?;
    res
}

pub(super) async fn exec_services_restart(
    ctx: &ChiefToolContext,
    args: &Value,
) -> Result<Value, String> {
    let id = req_str(args, "id", "non-empty service ID string")?;
    require_chief_approval(
        ctx,
        "chief.services.restart",
        &format!("chief.services.restart: {id}"),
        &ctx.folder,
        args,
    )
    .await?;
    let res = services::run(&ctx.services, &ctx.lua, ServiceOp::Restart(id.clone()));
    ctx.jobs.audit("chief.services.restart", &id, res.is_ok())?;
    res
}

pub(super) fn exec_reviews_list(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let root = review_root(ctx, args)?;
    review::run(&root, ReviewOp::List)
}

pub(super) fn exec_plans_read(ctx: &ChiefToolContext) -> Result<Value, String> {
    let guard = ctx
        .state
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let entry = guard.threads.get(&ctx.thread_id);
    Ok(json!({
        "title": entry.map(|row| row.plan_title.clone()).unwrap_or_default(),
        "body": entry.map(|row| row.plan_body.clone()).unwrap_or_default(),
        "steps": entry.map(|row| row.plan.clone()).unwrap_or_default(),
    }))
}

pub(super) fn exec_plans_save(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    let title = plan_text(args, "title", mancer_protocol::MAX_PLAN_TITLE)?;
    let body = plan_text(args, "body", mancer_protocol::MAX_PLAN_BODY)?;
    let steps = plan_steps(args)?;
    if body.is_empty() && steps.is_empty() {
        return Err("plan is empty".to_string());
    }
    {
        let mut guard = ctx
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let entry = guard
            .threads
            .entry(ctx.thread_id.clone())
            .or_insert_with(|| {
                super::super::new_chief_thread(
                    ctx.thread_id.clone(),
                    Some(ctx.folder.display().to_string()),
                )
            });
        entry.plan_title = title.clone();
        entry.plan_body = body.clone();
        entry.plan = steps.clone();
        entry.updated_at = crate::agents::utc_stamp();
        super::super::save_state(&ctx.state_path, &guard);
    }
    ctx.hub.send_event(ServerNotice::Plan {
        source: TurnSource::Chief {
            thread_id: ctx.thread_id.clone(),
        },
        entries: steps.clone(),
        title: title.clone(),
        body: body.clone(),
        replace_body: true,
        replace_steps: true,
    });
    Ok(json!({
        "title": title,
        "body": body,
        "steps": steps,
    }))
}

pub(super) fn exec_reviews_diff(ctx: &ChiefToolContext, args: &Value) -> Result<Value, String> {
    if !ctx.services.reviews_enabled() {
        return Err("reviews are off".to_string());
    }
    let root = review_root(ctx, args)?;
    let id = req_str(args, "id", "non-empty review worktree ID string")?;
    review::run(&root, ReviewOp::Diff(id))
}
