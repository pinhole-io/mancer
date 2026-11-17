mancer.service({
  name = "http",
  project = ".",
  run = "python3 examples/simple_http_service.py",
  health = { http = "http://127.0.0.1:8000/health", every = "10s" },
  restart = { policy = "on-failure", backoff = "exp", max = 5 },
  on_crash = "report",
})
