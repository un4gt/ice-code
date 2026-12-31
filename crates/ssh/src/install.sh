#!/bin/sh
# Invoked via sh -c with the Linux binary on stdin.
set -eu
umask 077
[ "$(uname -s)" = Linux ] || exit 41
[ "$(uname -m)" = "$1" ] || exit 49
command -v sha256sum >/dev/null || exit 46
dir="$HOME/.cache/ice-code/ssh/$2"
mkdir -p "$dir" && cd "$dir" || exit 45
tmp=$(mktemp .ice-server.XXXXXXXX) || exit 45
trap 'rm -f -- "$tmp"' EXIT
cat > "$tmp" || exit 45
printf "%s  %s\n" "$3" "$tmp" | sha256sum -c - >/dev/null || exit 43
chmod 700 "$tmp" || exit 45

# Validate without contacting the user's running Desktop. Pairing is a
# separate step, and an older Desktop can reject even a read-only probe.
"./$tmp" --pair-json --probe --base-dir "$PWD/$tmp.data" >/dev/null || exit 47
if [ -x ice-server ] && help=$(./ice-server --help 2>/dev/null); then
    case "$help" in
        *--pair-json*--probe*|*--probe*--pair-json*) exit 0 ;;
    esac
fi
mv -fT -- "$tmp" ice-server || exit 45
