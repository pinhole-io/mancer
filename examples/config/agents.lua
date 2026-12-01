-- Optional fields: model, thinking, default_folder, env, require_review.
mancer.agent({
  name = "harn",
  argv = { "harn", "acp" },
})
mancer.agent({
  name = "claude-code",
  argv = { "claude-agent-acp" },
})
mancer.agent({
  name = "cursor",
  argv = { "agent", "acp" },
})
