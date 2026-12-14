#!/bin/sh
# Runs install.sh then uninstall.sh of a Linux package inside a throwaway home, and checks
# the entries and the .shoto file type they declare and take back, and that an update and the
# removal stop the resident running on the replaced program. Nothing is written outside the
# throwaway folder; the session's own resident is never reached (own runtime folder, and only
# processes of the throwaway home's program are stopped).
# Usage: sh test-linux-install.sh <package folder> <throwaway folder>
set -eu
package=${1:?package folder}
throwaway=${2:?throwaway folder}
# A home whose name needs quoting in a desktop entry: space, quotes, dollar, backslash. Not %:
# install.sh doubles it as the rules ask, but GLib checks the program path without undoing it.
home="$throwaway/odd \"home\" \$x back\\slash"
rm -rf "$throwaway"
mkdir -p "$home"
export HOME="$home"
unset XDG_DATA_HOME XDG_CONFIG_HOME
# The lock and quit socket of the residents started here; no session bus, so that a resident
# started by the update never shows on the real desktop.
export XDG_RUNTIME_DIR="$throwaway/runtime"
mkdir -m 700 "$XDG_RUNTIME_DIR"
export DBUS_SESSION_BUS_ADDRESS="unix:path=$throwaway/no-bus"
data="$home/.local/share"
entry="$data/applications/shotoshot-open.desktop"
fail() {
    echo "FAILED: install: $1"
    exit 1
}
# What the desktop takes a .shoto file for; its content is a PNG, as in a real one.
seen() {
    gio info -a standard::content-type "$sample" | sed -n 's/^ *standard::content-type: //p'
}

# The program and arguments a desktop entry launches, one per line: the Exec= line of group
# $2 (the main one by default) undone by the Desktop Entry rules (string escapes, then quoted
# arguments, then %%).
launched() {
    group=${2:-Desktop Entry}
    sed -n "/^\[$group\]\$/,/^\[/s/^Exec=//p" "$1" | awk '{
        s = ""
        for (i = 1; i <= length($0); i++) {
            c = substr($0, i, 1)
            if (c == "\\" && substr($0, i + 1, 1) == "\\") i++
            s = s c
        }
        arg = ""; quoted = 0
        for (i = 1; i <= length(s); i++) {
            c = substr(s, i, 1)
            if (quoted && c == "\\") { i++; arg = arg substr(s, i, 1) }
            else if (c == "\"") quoted = !quoted
            else if (!quoted && c == " ") { if (arg != "") print arg; arg = "" }
            else arg = arg c
        }
        if (arg != "") print arg
    }' | sed 's/%%/%/g'
}
expect_launch() {
    [ "$(launched "$1" "${3:-}")" = "$2" ] ||
        fail "$1 ${3:-} launches $(launched "$1" "${3:-}" | tr '\n' ' ')"
}
# A process of a copy of cat at the program's path, started without arguments as the resident
# is: what an update or the removal must stop. Its input stays open until it is stopped.
start_dummy() {
    rm -f "$program"
    cp "$(command -v cat)" "$program"
    rm -f "$throwaway/feed"
    mkfifo "$throwaway/feed"
    "$program" <"$throwaway/feed" &
    dummy=$!
    exec 3>"$throwaway/feed"
}
running() {
    grep -q '^State:[[:space:]]*[^Z]' "/proc/$1/status" 2>/dev/null
}

# No display: the first install must not start Shotoshot on the test machine.
WAYLAND_DISPLAY='' DISPLAY='' sh "$package/install.sh" >/dev/null
[ -x "$home/.local/bin/shotoshot" ] || fail "the program is not installed"
[ -f "$data/mime/packages/shotoshot.xml" ] || fail "the file type is not declared"
grep -q '^MimeType=image/x-shotoshot;$' "$entry" || fail "no entry opens the file type"
program="$home/.local/bin/shotoshot"
expect_launch "$entry" "$program
%f"
expect_launch "$data/applications/shotoshot.desktop" "$program
--capture"
# Without a tray (GNOME without its extension), the launcher still captures, sets the key,
# opens Settings and quits.
expect_launch "$data/applications/shotoshot.desktop" "$program
--instant" "Desktop Action instant"
expect_launch "$data/applications/shotoshot.desktop" "$program
--setup" "Desktop Action shortcut"
expect_launch "$data/applications/shotoshot.desktop" "$program
--settings" "Desktop Action settings"
expect_launch "$data/applications/shotoshot.desktop" "$program
--quit" "Desktop Action quit"
grep -q "^Comment\[fr\]=Capturer, annoter et partager une zone de l'écran\$" \
    "$data/applications/shotoshot.desktop" || fail "the launcher is not described in French"
grep -q '^Name\[fr\]=Quitter Shotoshot$' "$data/applications/shotoshot.desktop" ||
    fail "the launcher's actions are not translated"
grep -q '<comment xml:lang="zh_TW">' "$data/mime/packages/shotoshot.xml" ||
    fail "the file type is not described in Chinese"
if command -v desktop-file-validate >/dev/null 2>&1; then
    for file in shotoshot.desktop shotoshot-open.desktop; do
        said=$(desktop-file-validate "$data/applications/$file" 2>&1) || fail "$file: $said"
    done
fi
expect_launch "$home/.config/autostart/shotoshot.desktop" "$program"
sample="$home/Shot 001.shoto"
cp "$package/icons/shotoshot-32.png" "$sample"
if command -v gio >/dev/null 2>&1; then
    [ "$(seen)" = image/x-shotoshot ] || fail "a .shoto file is taken for $(seen)"
    gio mime image/x-shotoshot | head -n 1 | grep -q shotoshot-open.desktop ||
        fail "a .shoto file does not open in Shotoshot"
    queried="type and program asked to the desktop"
else
    queried="files only: no gio here"
fi

# A first install asks (no record yet); installing again is an update that never asks.
record="$home/.config/shotoshot/shortcut.txt"
[ ! -e "$record" ] || fail "a first install already answered the capture key question"
# The update stops the resident of the program it replaces and, with a session, starts the new
# one: its lock appears in the runtime folder (it then stops itself, without a session bus).
start_dummy
lock="$XDG_RUNTIME_DIR/shotoshot.lock"
[ ! -e "$lock" ] || fail "a lock exists before any resident started"
WAYLAND_DISPLAY=shotoshot-test-none DISPLAY='' sh "$package/install.sh" >/dev/null
! running "$dummy" || fail "the update left the resident running on the replaced program"
exec 3>&-
wait "$dummy" 2>/dev/null || true
grep -q '^desktop none$' "$record" || fail "an update would ask for the capture key"
tries=0
while [ ! -e "$lock" ] && [ $tries -lt 50 ]; do
    sleep 0.1
    tries=$((tries + 1))
done
[ -e "$lock" ] || fail "the update did not start the resident again"
"$program" --quit || fail "the restarted resident did not quit"
# "Start at login" switched off in Settings (the entry removed) stays off over an update.
rm "$home/.config/autostart/shotoshot.desktop"
WAYLAND_DISPLAY='' DISPLAY='' sh "$package/install.sh" >/dev/null
[ ! -e "$home/.config/autostart/shotoshot.desktop" ] || fail "an update starts at login again"

# The removal stops a resident too, even one whose program was already replaced.
cp "$program" "$throwaway/program"
start_dummy
rm -f "$program"
cp "$throwaway/program" "$program"
sh "$package/uninstall.sh" >/dev/null
! running "$dummy" || fail "the removal left the resident running"
exec 3>&-
wait "$dummy" 2>/dev/null || true
[ ! -e "$record" ] || fail "the capture key record outlives the removal"
[ ! -e "$home/.local/bin/shotoshot" ] || fail "the program outlives the removal"
[ ! -e "$entry" ] && [ ! -e "$data/mime/packages/shotoshot.xml" ] ||
    fail "the file type outlives the removal"
if command -v gio >/dev/null 2>&1; then
    [ "$(seen)" != image/x-shotoshot ] || fail "the desktop still knows the removed file type"
fi
rm -rf "$throwaway"
echo "install: entries and actions launch from an odd home, translated, .shoto type declared," \
    "resident stopped and restarted by the update, stopped by the removal ($queried)"
