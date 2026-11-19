-- The project is the daemon working directory. `just` starts there.
mancer.service({
  name = "hello",
  project = ".",
  run = "python3 examples/hello/server.py",
  health = { http = "http://127.0.0.1:${port}/", every = "10s" },
  restart = { policy = "on-failure", backoff = "exp", max = 5 },
  on_crash = "report",
})
