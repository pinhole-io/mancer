return mancer.middleware({
  name = "memory",
  agents = { "harn", "claude-code", "codex" },
  fail = "open",

  on_prompt = function(ctx, prompt)
    if ctx.agent.meta.nativeMemory then
      return prompt
    end
    local recalled = mancer.memory.recall(ctx.session, prompt.text)
    return prompt:prepend_context(recalled)
  end,

  on_turn_end = function(ctx, transcript)
    if ctx.agent.meta.nativeMemory then
      return
    end
    mancer.memory.ingest(ctx.session, transcript)
  end,
})
