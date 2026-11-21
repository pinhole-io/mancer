# Start mancerd, wait until the socket listens, then open the window.
default *args:
    #!/usr/bin/env bash
    set -euo pipefail
    export MANCER_CONFIG="${MANCER_CONFIG:-examples/config}"
    umask 077
    if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
        bin_dir="${CARGO_TARGET_DIR}/debug"
        harn_dir="${bin_dir}"
    else
        bin_dir="${PWD}/target/debug"
        harn_dir="${PWD}/../harn/target/debug"
    fi
    # The agent runs this harn binary, not the copy in ~/.cargo/bin.
    export PATH="${harn_dir}:${bin_dir}:${PATH}"
    # The socket file appears at bind. ss can omit that path.
    socket_listening() {
        [[ -S "$MANCER_SOCKET" ]]
    }
    if [[ -z "${MANCER_SOCKET:-}" ]]; then
        if [[ -n "${XDG_RUNTIME_DIR:-}" ]]; then
            export MANCER_SOCKET="${XDG_RUNTIME_DIR}/mancer/mancerd.sock"
        else
            export MANCER_SOCKET="${HOME:-.}/.mancer/mancerd.sock"
        fi
    fi
    log="$(dirname "$MANCER_SOCKET")/mancerd.log"
    mkdir -p "$(dirname "$log")"
    : >"$log"
    chmod 600 "$log"
    echo "starting mancerd; log: $log" >&2
    cargo build --manifest-path "${PWD}/../harn/Cargo.toml" -p harn --bin harn --features harn/porque,harn/charlotte
    cargo build -p mancer-stub-agent -p mancer-mcp -p mancer-daemon -p mancer-ui
    "${bin_dir}/mancerd" --config "$MANCER_CONFIG" --socket "$MANCER_SOCKET" {{args}} >>"$log" 2>&1 &
    daemon_pid=$!
    trap 'kill "$daemon_pid" 2>/dev/null || true; wait "$daemon_pid" 2>/dev/null || true' EXIT INT TERM
    while ! socket_listening; do
        if ! kill -0 "$daemon_pid" 2>/dev/null; then
            echo "mancerd exited before the socket was ready; see $log" >&2
            exit 1
        fi
        sleep 0.2
    done
    echo "opening the window" >&2
    "${bin_dir}/mancer-ui"

# Start the daemon. An empty agent argv runs the Harn turn loop.
daemon *args:
    #!/usr/bin/env bash
    set -euo pipefail
    export MANCER_CONFIG="${MANCER_CONFIG:-examples/config}"
    if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
        bin_dir="${CARGO_TARGET_DIR}/debug"
        harn_dir="${bin_dir}"
    else
        bin_dir="${PWD}/target/debug"
        harn_dir="${PWD}/../harn/target/debug"
    fi
    # The agent runs this harn binary, not the copy in ~/.cargo/bin.
    export PATH="${harn_dir}:${bin_dir}:${PATH}"
    cargo build --manifest-path "${PWD}/../harn/Cargo.toml" -p harn --bin harn --features harn/porque,harn/charlotte
    cargo build -p mancer-stub-agent -p mancer-mcp -p mancer-daemon
    exec "${bin_dir}/mancerd" --config "$MANCER_CONFIG" {{args}}

# Open the window.
ui:
    cargo run -p mancer-ui
