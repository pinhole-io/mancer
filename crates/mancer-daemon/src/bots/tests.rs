use std::sync::Arc;

use mancer_lua::InMemoryStore;
use tokio_util::sync::CancellationToken;

use super::{BotHost, Runtime, resolve_bot_thread_id};

#[tokio::test]
async fn lua_bots_are_upserted_and_a_ui_bot_stays() -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("mancer-bot-lua-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bots")).map_err(|error| error.to_string())?;
    std::fs::write(
        dir.join("config.lua"),
        "mancer.permissions({ preset = \"strict\" })\n",
    )
    .map_err(|error| error.to_string())?;
    std::fs::write(
        dir.join("bots/qa.lua"),
        "mancer.bot({ id = \"qa\", name = \"QA\", vm_mode = \"coding\", role_prompt = \"Find bugs\", wake_prompt = \"Check the build\" })\n",
    )
    .map_err(|error| error.to_string())?;
    let lua = Arc::new(
        Runtime::open(Some(dir.clone()), Arc::new(InMemoryStore::default()))
            .map_err(|error| error.to_string())?,
    );
    let mut settings = crate::Settings::new(dir.clone(), dir.join("sock"));
    settings.config_dir = Some(dir.clone());
    let hub = Arc::new(crate::server::Hub::new(
        dir.clone(),
        Arc::new(crate::titles::Titles::open(Some(&dir))),
    ));
    let host = BotHost::open(&settings, lua, hub, None, CancellationToken::new()).await?;
    let qa = coven::BotId::new("qa").map_err(|error| error.to_string())?;
    let summary = host
        .store
        .get_bot(&qa)
        .await
        .map_err(|error| error.to_string())?;
    assert_eq!(summary.spec.name, "QA");
    assert_eq!(summary.spec.system_prompt, "Find bugs");
    assert_eq!(
        host.wake_prompts
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .get("qa")
            .map(String::as_str),
        Some("Check the build")
    );
    let desk = coven::BotSpec::new(
        coven::BotId::new("desk").map_err(|error| error.to_string())?,
        "Desk",
        coven::VmMode::Coding,
    );
    host.store
        .create_bot(&desk)
        .await
        .map_err(|error| error.to_string())?;
    std::fs::write(
        dir.join("bots/qa.lua"),
        "mancer.bot({ id = \"qa\", name = \"QA2\", vm_mode = \"coding\", role_prompt = \"Find bugs\", wake_prompt = \"Check the build\" })\n",
    )
    .map_err(|error| error.to_string())?;
    host.lua
        .reload_if_changed()
        .map_err(|error| error.to_string())?;
    host.reconcile_lua().await?;
    let summary = host
        .store
        .get_bot(&qa)
        .await
        .map_err(|error| error.to_string())?;
    assert_eq!(summary.spec.name, "QA2");
    let desk_id = coven::BotId::new("desk").map_err(|error| error.to_string())?;
    let kept = host
        .store
        .get_bot(&desk_id)
        .await
        .map_err(|error| error.to_string())?;
    assert_eq!(kept.spec.name, "Desk");
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn bots_use_single_main_chat_unless_opening_job_run() {
    assert_eq!(resolve_bot_thread_id(None), "main");
    assert_eq!(resolve_bot_thread_id(Some("")), "main");
    assert_eq!(resolve_bot_thread_id(Some("bt1")), "main");
    assert_eq!(resolve_bot_thread_id(Some("main")), "main");
    assert_eq!(resolve_bot_thread_id(Some("job-12")), "job-12");
}
