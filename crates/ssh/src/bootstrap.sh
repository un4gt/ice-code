#!/bin/sh
# Read by sh -s. Only installed Ice binaries and our private versioned cache are used.
set -eu
umask 077
[ "$(uname -s)" = Linux ] || exit 41
export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"
mode=$1
cached="$HOME/.cache/ice-code/ssh/$2/ice-server"
ice_home=${ICE_HOME:-"$HOME/.ice"}
cd "$HOME"

# A stopped Desktop leaves the lock file behind. Only a conflicting lock counts.
workspace_busy() {
    lock="$ice_home/userdata/workspace.lock"
    [ -f "$lock" ] && command -v flock >/dev/null || return 1
    status=0
    flock -n -s -E 10 9 9<"$lock" || status=$?
    [ "$status" -eq 10 ]
}

# Linux packages link ice-desktop into PATH but keep ice beside the real binary.
bundled=""
if desktop=$(command -v ice-desktop) && desktop=$(readlink -f "$desktop"); then
    bundled="${desktop%/*}/ice"
fi
legacy=false
cli=""
for candidate in "$(command -v ice || true)" "$ice_home/bin/ice" "$bundled"; do
    [ -x "$candidate" ] || continue
    help=$("$candidate" pair --help 2>/dev/null) || continue
    case "$help" in
        *--probe*--json*|*--json*--probe*) cli=$candidate; break ;;
        *) legacy=true ;;
    esac
done
if [ -n "$cli" ]; then
    inspect() { "$cli" pair --json "$@"; }
    launch() { nohup "$cli" serve --host 127.0.0.1 --port 0 </dev/null >/dev/null 2>&1 & }
else
    server=""
    for candidate in "$(command -v ice-server || true)" "$cached"; do
        [ -x "$candidate" ] || continue
        help=$("$candidate" --help 2>/dev/null) || continue
        case "$help" in
            *--pair-json*--probe*|*--probe*--pair-json*) server=$candidate; break ;;
            *) legacy=true ;;
        esac
    done
    if [ -z "$server" ]; then
        if [ "$legacy" = true ] && workspace_busy; then exit 48; fi
        printf 'ICE_INSTALL %s\n' "$(uname -m)"
        exit 0
    fi
    inspect() { "$server" --pair-json "$@"; }
    launch() { nohup "$server" --host 127.0.0.1 --port 0 </dev/null >/dev/null 2>&1 & }
fi

# The data directory lock arbitrates concurrent starts. A busy or incompatible
# server must never be replaced or stopped by a connecting client.
probe() {
    info=$(inspect --probe) && return 0
    if workspace_busy; then exit 48; fi
    exit 44
}
probe
if [ "$info" = '{"running":false}' ]; then
    if ! workspace_busy; then launch; fi
    tries=0
    while [ "$info" = '{"running":false}' ]; do
        tries=$((tries + 1))
        if [ "$tries" -gt 50 ]; then
            if workspace_busy; then exit 48; fi
            exit 42
        fi
        sleep 0.2
        probe
    done
fi
if [ "$mode" = pair ]; then
    info=$(inspect) || exit 44
fi
printf 'ICE_ENV %s\n' "$info"
