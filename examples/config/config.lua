mancer.permissions({
  preset = "balanced",
  timeout = "30s",
  unanswered = "deny",
  fallback = "me",
})

mancer.chief({
  system_mode = "append",
  max_rounds = 16,
})

mancer.config({
  prompt_budget_ms = 200,
  update_budget_ms = 50,
  turn_budget_ms = 200,
})