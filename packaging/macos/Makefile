.PHONY: start

# Start mancerd, wait until it accepts, then open the window.
# mancerd starts ./mancer-mcp when an agent connects.
start:
	@set -eu; \
	test -x ./mancerd; \
	test -x ./mancer-mcp; \
	test -x ./mancer-ui; \
	if [ -n "$${XDG_RUNTIME_DIR:-}" ]; then \
		socket="$${MANCER_SOCKET:-$$XDG_RUNTIME_DIR/mancer/mancerd.sock}"; \
	else \
		socket="$${MANCER_SOCKET:-$${HOME}/.mancer/mancerd.sock}"; \
	fi; \
	mkdir -p "$$(dirname "$$socket")"; \
	log="$$(dirname "$$socket")/mancerd.log"; \
	: >"$$log"; \
	./mancerd --socket "$$socket" >>"$$log" 2>&1 & \
	pid=$$!; \
	trap 'kill "$$pid" 2>/dev/null || true; wait "$$pid" 2>/dev/null || true' EXIT INT TERM; \
	while [ ! -S "$$socket" ]; do \
		if ! kill -0 "$$pid" 2>/dev/null; then \
			echo "mancerd exited before the socket was ready. See $$log" >&2; \
			exit 1; \
		fi; \
		sleep 0.2; \
	done; \
	./mancer-ui
