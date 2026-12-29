use super::*;

#[tokio::test]
async fn async_hooks_isolate_turn_keys_and_do_not_block_tokio() -> Result<(), LuaError> {
    let dir = std::env::temp_dir().join(format!("mancer-lua-async-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let automations = dir.join("automations");
    fs::create_dir_all(&automations).map_err(|source| LuaError::Io {
        path: automations.clone(),
        source,
    })?;
    fs::write(
        automations.join("nightly.lua"),
        "-- @mancer managed\nmancer.every(\"daily 01:00\", { name = \"nightly\" }, function(ctx)\n  ctx:session({ agent = \"bot:nightly\", project = \"/srv/app\", prompt = \"Sweep\", worktree = true })\nend)\n",
    )
    .map_err(|source| LuaError::Io {
        path: automations.join("nightly.lua"),
        source,
    })?;
    write_config(
        &dir,
        "mancer.permissions({ preset = \"balanced\" })\n",
        r#"
return mancer.middleware({
  name = "turn-key-echo",
  fail = "closed",
  on_prompt = function(ctx, prompt)
    local recalled = mancer.memory.recall(ctx.session, prompt.text)
    if recalled ~= "" then
      return "[" .. ctx.session .. ":" .. recalled .. "] " .. prompt.text
    end
    return "[" .. ctx.session .. "] " .. prompt.text
  end,
  on_turn_end = function(ctx, transcript)
    mancer.memory.ingest(ctx.session, ctx.session .. "=" .. transcript)
  end,
})
"#,
    )?;
    let store = Arc::new(InMemoryStore::default());
    store.prime("agent:harn:t-a", "mem-a");
    store.prime("bot:qa-1:t-b", "mem-b");
    let shared: Arc<dyn MemoryStore> = store.clone();
    let runtime = Arc::new(Runtime::open(Some(dir.clone()), shared)?);

    let rt_a = Arc::clone(&runtime);
    let rt_b = Arc::clone(&runtime);
    let (effect_a, effect_b) = tokio::join!(
        rt_a.prepare_prompt_async("agent:harn:t-a", "hello a", "harn", false),
        rt_b.prepare_prompt_async("bot:qa-1:t-b", "hello b", "bot:qa-1", false),
    );
    let effect_a = effect_a?;
    let effect_b = effect_b?;
    assert_eq!(effect_a.text, "[agent:harn:t-a:mem-a] hello a");
    assert_eq!(effect_b.text, "[bot:qa-1:t-b:mem-b] hello b");

    let obs = runtime
        .observe_update_async("agent:harn:t-a", "harn", "assistant", "chunk")
        .await?;
    assert!(obs.aborted.is_none());

    let (end_a, end_b) = tokio::join!(
        runtime.finish_turn_async("agent:harn:t-a", "harn", "done-a", false),
        runtime.finish_turn_async("bot:qa-1:t-b", "bot:qa-1", "done-b", false),
    );
    assert!(end_a?.aborted.is_none());
    assert!(end_b?.aborted.is_none());
    assert_eq!(
        store.lines("agent:harn:t-a"),
        vec!["agent:harn:t-a=done-a".to_string()]
    );
    assert_eq!(
        store.lines("bot:qa-1:t-b"),
        vec!["bot:qa-1:t-b=done-b".to_string()]
    );

    let decision = runtime
        .decide_async(ToolKind::Execute, Some("cargo check"), &[], &dir)
        .await?;
    assert_eq!(decision, Outcome::Allow);

    let jobs = runtime.jobs_async().await?;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].agent, "bot:nightly");
    assert!(jobs[0].worktree);

    let fired = runtime.fire_job_async("nightly", "", "").await?;
    assert_eq!(fired.agent, "bot:nightly");
    assert_eq!(fired.project.as_deref(), Some("/srv/app"));
    assert!(fired.worktree);

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn hooks_redact_turns_and_kv_survives_reload() -> Result<(), LuaError> {
    let dir = std::env::temp_dir().join(format!("mancer-lua-hook-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    write_config(
        &dir,
        "mancer.permissions({ preset = \"strict\" })\nmancer.config({ prompt_budget_ms = 10 })\n",
        r#"
return mancer.middleware({
  name = "redact",
  fail = "closed",
  subscribe = { "tool" },
  on_update = function(ctx, update)
    if update.tool_id == "t1" then
      return "redacted"
    end
  end,
  on_turn_end = function(ctx, transcript, turn)
    mancer.kv.set("turn", turn.prompt .. "/" .. turn.reply .. "/" .. tostring(turn.ok) .. "/" .. ctx.source)
  end,
  on_prompt = function(ctx, prompt)
    if prompt.text == "store" then
      mancer.kv.set("note", "remembered")
    end
    return prompt
  end,
})
"#,
    )?;
    let automations = dir.join("automations");
    fs::create_dir_all(&automations).map_err(|source| LuaError::Io {
        path: automations.clone(),
        source,
    })?;
    fs::write(
        automations.join("watch.lua"),
        "mancer.on(\"turn.finished\", { name = \"watch\" }, function(ctx, ev)\n  ctx:session({ agent = \"mine\", prompt = ev.agent .. \":\" .. tostring(ev.ok) })\nend)\n",
    )
    .map_err(|source| LuaError::Io {
        path: automations.join("watch.lua"),
        source,
    })?;
    let runtime = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
    runtime.prepare_prompt("s", "store", "harn", false)?;
    let scope = HookScope {
        session: "s".to_string(),
        agent: "harn".to_string(),
        native_memory: false,
        source: "agent".to_string(),
        thread_id: "main".to_string(),
        project: "/tmp".to_string(),
        unattended: false,
    };
    let effect = runtime.observe_scoped(UpdateInput {
        scope: scope.clone(),
        kind: "tool".to_string(),
        text: "secret".to_string(),
        tool_id: "t1".to_string(),
        tool_input: String::new(),
        tool_output: String::new(),
    })?;
    assert_eq!(effect.replacement.as_deref(), Some("redacted"));
    runtime.finish_scoped(TurnEnd {
        scope,
        transcript: "hello".to_string(),
        prompt: "store".to_string(),
        reply: "done".to_string(),
        ok: true,
    })?;
    let saved = fs::read_to_string(dir.join("lua_kv.json")).map_err(|source| LuaError::Io {
        path: dir.join("lua_kv.json"),
        source,
    })?;
    if !saved.contains("remembered") || !saved.contains("store/done/true/agent") {
        return Err(LuaError::Message(saved));
    }
    let mode = fs::metadata(dir.join("lua_kv.json"))
        .map_err(|source| LuaError::Io {
            path: dir.join("lua_kv.json"),
            source,
        })?
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    let fired = runtime.fire_event(
        "watch",
        "turn.finished",
        &EventPayload {
            agent: "harn".to_string(),
            ok: true,
            ..EventPayload::default()
        },
    )?;
    assert_eq!(fired.prompt, "harn:true");
    let again = Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))?;
    let primed = again.prepare_prompt("s", "later", "harn", false)?;
    assert_eq!(primed.text, "later");
    let kept = fs::read_to_string(dir.join("lua_kv.json")).map_err(|source| LuaError::Io {
        path: dir.join("lua_kv.json"),
        source,
    })?;
    if !kept.contains("remembered") {
        return Err(LuaError::Message(kept));
    }
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}
