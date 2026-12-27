compose := justfile_directory() + "/.docker/docker-compose.yaml"

# Open the window. Start mancerd only when the socket is down.
default *args: searxng
    #!/usr/bin/env bash
    set -euo pipefail
    export CHARLOTTE_SEARXNG_URL="${CHARLOTTE_SEARXNG_URL:-http://127.0.0.1:18088}"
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
    # A socket file can outlive the process. Connect before treating it as live.
    socket_accepts() {
        python3 -c $'import socket,sys\ns=socket.socket(socket.AF_UNIX)\ntry:\n s.connect(sys.argv[1])\nexcept OSError:\n sys.exit(1)' "$1"
    }
    if socket_accepts "$MANCER_SOCKET"; then
        echo "mancerd is already listening; opening the window" >&2
        cargo build --locked -p mancer-ui
        "${bin_dir}/mancer"
        exit 0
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
        cargo build --locked --manifest-path "${PWD}/../kevin/Cargo.toml" -p kevind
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
    cargo build --locked --manifest-path "${PWD}/../harn/Cargo.toml" -p harn --bin harn --features harn/porque,harn/charlotte
    cargo build --locked -p mancer-stub-agent -p mancer-mcp -p mancer-daemon -p mancer-ui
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
    "${bin_dir}/mancer"

# Start SearXNG on 127.0.0.1:18088 when it is down. The container stays up.
searxng:
    #!/usr/bin/env bash
    set -euo pipefail
    url="http://127.0.0.1:18088/healthz"
    ready() {
        curl -fsS -m 2 -o /dev/null "$url" \
            || curl -fsS -m 2 -o /dev/null "http://127.0.0.1:18088/"
    }
    if ready; then
        echo "searxng is already listening on 127.0.0.1:18088" >&2
        exit 0
    fi
    if ! command -v docker >/dev/null 2>&1; then
        echo "docker is required to start SearXNG" >&2
        exit 1
    fi
    settings="${HOME:?}/.config/searxng/settings.yml"
    if [[ ! -f "$settings" ]]; then
        echo "missing SearXNG settings: $settings" >&2
        exit 1
    fi
    echo "starting searxng on 127.0.0.1:18088" >&2
    docker compose -f "{{compose}}" up -d
    for _ in $(seq 1 60); do
        if ready; then
            exit 0
        fi
        sleep 0.5
    done
    echo "searxng did not answer on 127.0.0.1:18088" >&2
    docker compose -f "{{compose}}" logs --tail 50 >&2 || true
    exit 1

# Start the daemon. An empty agent argv runs the Harn turn loop.
daemon *args: searxng
    #!/usr/bin/env bash
    set -euo pipefail
    export CHARLOTTE_SEARXNG_URL="${CHARLOTTE_SEARXNG_URL:-http://127.0.0.1:18088}"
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
    cargo build --locked --manifest-path "${PWD}/../harn/Cargo.toml" -p harn --bin harn --features harn/porque,harn/charlotte
    cargo build --locked -p mancer-stub-agent -p mancer-mcp -p mancer-daemon
    exec "${bin_dir}/mancerd" --config "$MANCER_CONFIG" {{args}}

# Open the window.
ui:
    cargo run -p mancer-ui --bin mancer

# Build the release binaries, install them, and enable the user service.
install:
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --locked --release --manifest-path "${PWD}/../harn/Cargo.toml" -p harn --bin harn --features harn/porque,harn/charlotte
    cargo build --locked --release -p mancer-daemon -p mancer-mcp -p mancer-ui
    if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
        bin_dir="${CARGO_TARGET_DIR}/release"
        harn_dir="${bin_dir}"
    else
        bin_dir="${PWD}/target/release"
        harn_dir="${PWD}/../harn/target/release"
    fi
    dest="${HOME}/.local/bin"
    mkdir -p "$dest"
    install -m 0755 "${harn_dir}/harn" "${dest}/harn"
    install -m 0755 "${bin_dir}/mancerd" "${dest}/mancerd"
    install -m 0755 "${bin_dir}/mancer-mcp" "${dest}/mancer-mcp"
    install -m 0755 "${bin_dir}/mancer" "${dest}/mancer"
    unit_dir="${HOME}/.config/systemd/user"
    mkdir -p "$unit_dir"
    install -m 0644 packaging/linux/mancerd.service "${unit_dir}/mancerd.service"
    apps="${HOME}/.local/share/applications"
    autostart="${HOME}/.config/autostart"
    mkdir -p "$apps" "$autostart"
    sed "s|@BINDIR@|${dest}|g" packaging/linux/mancer.desktop > "${apps}/mancer.desktop"
    cp "${apps}/mancer.desktop" "${autostart}/mancer.desktop"
    sed "s|@BINDIR@|${dest}|g" packaging/linux/mancer-tray.desktop > "${autostart}/mancer-tray.desktop"
    chmod 0644 "${apps}/mancer.desktop" "${autostart}/mancer.desktop" "${autostart}/mancer-tray.desktop"
    icon_root="${HOME}/.local/share/icons/hicolor"
    icon_src="packaging/assets/mancer.png"
    if command -v ffmpeg >/dev/null 2>&1; then
        for size in 32 48 64 128 256 512; do
            icon_dir="${icon_root}/${size}x${size}/apps"
            mkdir -p "$icon_dir"
            ffmpeg -y -loglevel error -i "$icon_src" -vf "scale=${size}:${size}:flags=lanczos" "${icon_dir}/mancer.png"
        done
    else
        icon_dir="${icon_root}/512x512/apps"
        mkdir -p "$icon_dir"
        install -m 0644 "$icon_src" "${icon_dir}/mancer.png"
    fi
    systemctl --user daemon-reload
    systemctl --user enable --now mancerd.service
