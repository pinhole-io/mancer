# Start mancerd, wait until it is accepting sessions, then open the window.
default *args:
    #!/usr/bin/env bash
    set -euo pipefail
    export MANCER_CONFIG="${MANCER_CONFIG:-${HOME:-.}/.mancer/config}"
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
    # The socket file appears when mancerd accepts sessions. ss can omit that path.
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
    kevin_sock="${KEVIN_SOCKET:-${XDG_RUNTIME_DIR:-${HOME:-.}}/kevin/kevin.sock}"
    export KEVIN_SOCKET="$kevin_sock"
    kevin_data="${KEVIN_DATA_DIR:-${HOME:-.}/.local/share/kevin}"
    kevin_log="$(dirname "$MANCER_SOCKET")/kevind.log"
    kevin_pid=""
    if [[ ! -S "$kevin_sock" ]]; then
        mkdir -p "$(dirname "$kevin_sock")" "${kevin_data}/images"
        chmod 0700 "$(dirname "$kevin_sock")"
        if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
            kevin_bin="${CARGO_TARGET_DIR}/debug/kevind"
        else
            kevin_bin="${PWD}/../kevin/target/debug/kevind"
        fi
        echo "starting kevind; log: $kevin_log" >&2
        cargo build --manifest-path "${PWD}/../kevin/Cargo.toml" -p kevind
        export PATH="${HOME}/.local/bin:${PATH}"
        : >"$kevin_log"
        chmod 600 "$kevin_log"
        "${kevin_bin}" --socket "$kevin_sock" --data-dir "$kevin_data" >>"$kevin_log" 2>&1 &
        kevin_pid=$!
        for _ in $(seq 1 50); do
            if [[ -S "$kevin_sock" ]]; then
                break
            fi
            if ! kill -0 "$kevin_pid" 2>/dev/null; then
                echo "kevind exited before the socket was ready; see $kevin_log" >&2
                exit 1
            fi
            sleep 0.2
        done
        if [[ ! -S "$kevin_sock" ]]; then
            echo "kevind did not open $kevin_sock; see $kevin_log" >&2
            exit 1
        fi
    fi
    echo "starting mancerd; log: $log" >&2
    cargo build --manifest-path "${PWD}/../harn/Cargo.toml" -p harn --bin harn --features harn/porque,harn/charlotte
    cargo build -p mancer-stub-agent -p mancer-mcp -p mancer-daemon -p mancer-ui
    "${bin_dir}/mancerd" --config "$MANCER_CONFIG" --socket "$MANCER_SOCKET" {{args}} >>"$log" 2>&1 &
    daemon_pid=$!
    cleanup() {
        kill "$daemon_pid" 2>/dev/null || true
        wait "$daemon_pid" 2>/dev/null || true
        if [[ -n "$kevin_pid" ]]; then
            kill "$kevin_pid" 2>/dev/null || true
            wait "$kevin_pid" 2>/dev/null || true
        fi
    }
    trap cleanup EXIT INT TERM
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
    export KEVIN_SOCKET="${KEVIN_SOCKET:-${XDG_RUNTIME_DIR:-${HOME:-.}}/kevin/kevin.sock}"
    cargo build --manifest-path "${PWD}/../harn/Cargo.toml" -p harn --bin harn --features harn/porque,harn/charlotte
    cargo build -p mancer-stub-agent -p mancer-mcp -p mancer-daemon
    exec "${bin_dir}/mancerd" --config "$MANCER_CONFIG" {{args}}

# Open the window.
ui:
    cargo run -p mancer-ui
