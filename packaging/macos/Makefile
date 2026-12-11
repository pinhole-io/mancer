.PHONY: start

# Start mancerd, then mancer-mcp, then the window.
# mancer-mcp starts immediately. It does not wait for the socket.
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
	mcp_log="$$(dirname "$$socket")/mancer-mcp.log"; \
	: >"$$log"; \
	: >"$$mcp_log"; \
	./mancerd --socket "$$socket" >>"$$log" 2>&1 & \
	daemon_pid=$$!; \
	./mancer-mcp "$$socket" >>"$$mcp_log" 2>&1 & \
	mcp_pid=$$!; \
	trap 'kill "$$daemon_pid" "$$mcp_pid" 2>/dev/null || true; wait "$$daemon_pid" "$$mcp_pid" 2>/dev/null || true' EXIT INT TERM; \
	./mancer-ui
