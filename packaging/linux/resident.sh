# Sourced by install.sh and uninstall.sh: stops this user's Shotoshot resident before its
# program is replaced or removed. A resident left running on a replaced program could not start
# a capture any more.
# stop_resident <package program> <installed program>
stop_resident() {
    # 0.3.54 and later quit when asked, cleanly, and --quit waits until they are gone.
    if [ -x "$1" ]; then "$1" --quit >/dev/null 2>&1 || true; fi
    # Older residents, or one that did not answer: this user's processes of the installed
    # program started without arguments (a capture or the clipboard helper has some), even when
    # their program was already replaced ("(deleted)"). Another user's processes are unreadable.
    stopped=
    for dir in /proc/[0-9]*; do
        exe=$(readlink "$dir/exe" 2>/dev/null) || continue
        [ "$exe" = "$2" ] || [ "$exe" = "$2 (deleted)" ] || continue
        [ "$(tr '\0' '\n' <"$dir/cmdline" 2>/dev/null | wc -l)" -eq 1 ] || continue
        kill "${dir#/proc/}" 2>/dev/null && stopped="$stopped ${dir#/proc/}"
    done
    # Gone before the program changes, and before a new resident looks for a running one.
    for pid in $stopped; do
        tries=0
        # A zombie has let everything go: only its parent has yet to collect it.
        while grep -q '^State:[[:space:]]*[^Z]' "/proc/$pid/status" 2>/dev/null &&
            [ $tries -lt 50 ]; do
            sleep 0.1
            tries=$((tries + 1))
        done
    done
}
