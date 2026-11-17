mancer.permissions({
  preset = "balanced",
  timeout = "30s",
  unanswered = "deny",
  fallback = "me",
})
mancer.agent({
    argv = { "harn", "acp" },
})