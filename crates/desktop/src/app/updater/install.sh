target=$ICE_DESKTOP_UPDATE_TARGET
stage=$ICE_DESKTOP_UPDATE_STAGE
backup=$stage.old
unset ICE_DESKTOP_UPDATE_TARGET ICE_DESKTOP_UPDATE_STAGE
printf 'READY\n'
IFS= read -r intent && [ "$intent" = install ] || exit 1
/bin/cat >/dev/null || exit 1

# Stage and backup are siblings of the installed binary. Hard-linking avoids
# copying the old image; rename publishes either a complete old or new file.
if { /bin/ln "$target" "$backup" || /bin/cp -p "$target" "$backup"; } &&
   /bin/mv -f "$stage" "$target"; then
    "$target" "$@" </dev/null >/dev/null 2>&1 &
    app=$!
    /bin/sleep 1
    if kill -0 "$app" 2>/dev/null || wait "$app"; then
        /bin/rm -f "$backup"
        exit 0
    fi
    /bin/mv -f "$backup" "$target" || exit 1
fi
/bin/rm -f "$stage" "$backup"
export ICE_DESKTOP_UPDATE_RECOVERY=restored
exec "$target" "$@" </dev/null >/dev/null 2>&1
