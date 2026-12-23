-- Weekly background idea generation (paused by default until you resume it).
-- Also add a `schedule` allow rule for `^chief%.ideas%.start$` in `config.lua`.
mancer.every("0 9 * * 1", {
  name = "weekly-ideas",
  catch_up = "skip",
  overlap = "skip",
  rate = "24h",
}, function(ctx)
  ctx:session({
    agent = "chief",
    prompt = "Run weekly background idea generation: call `ideas_start` with `background = true` so it selects the saved topic that waited longest (or proposes one from recent and contested memories if none are saved). Report the `run_id` and chosen topic.",
    worktree = false,
  })
end)
