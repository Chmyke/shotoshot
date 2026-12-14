#!/bin/sh
# Installs Shotoshot for the current user only: no root, nothing outside $HOME.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
bin="$HOME/.local/bin"
apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
icons="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor"
mime="${XDG_DATA_HOME:-$HOME/.local/share}/mime"
autostart="${XDG_CONFIG_HOME:-$HOME/.config}/autostart"
mkdir -p "$bin" "$apps" "$autostart" "$mime/packages"
# The translated lines of the entries and of the file type (generated from the locale files).
. "$here/texts.sh"
. "$here/resident.sh"
# The program path as one quoted Exec= argument, so a home folder with a space or a quote
# still launches. The Desktop Entry rules unescape the line once, then the quoted argument:
# \ becomes four backslashes, " ` $ take two, and % doubles.
exec_bin=$(printf '%s' "$bin/shotoshot" | sed -e 's/\\/\\\\\\\\/g' -e 's/["`$]/\\\\&/g' -e 's/%/%%/g')
exec_bin="\"$exec_bin\""
# Versions before 0.2.0 were named "shotshot": stop and remove that install.
former=false
if [ -e "$bin/shotshot" ]; then former=true; fi
# Over an install, nothing is asked and the capture key stays as it is.
updating=$former
if [ -e "$bin/shotoshot" ]; then updating=true; fi
# An update keeps "Start at login" as the user left it in Settings: no entry, none written.
start_at_login=true
if [ -e "$bin/shotoshot" ] && [ ! -e "$autostart/shotoshot.desktop" ]; then start_at_login=false; fi
if command -v pkill >/dev/null 2>&1; then pkill -x -u "$(id -u)" shotshot 2>/dev/null || true; fi
# A resident left on the replaced program would fail its next capture: stopped now, started
# again below on the new one.
stop_resident "$here/shotoshot" "$bin/shotoshot"
rm -f "$bin/shotshot" "$apps/shotshot.desktop" "$autostart/shotshot.desktop"
for size in 32 48 256; do rm -f "$icons/${size}x${size}/apps/shotshot.png"; done
install -m 755 "$here/shotoshot" "$bin/shotoshot"
for size in 32 48 256; do
    mkdir -p "$icons/${size}x${size}/apps"
    install -m 644 "$here/icons/shotoshot-$size.png" "$icons/${size}x${size}/apps/shotoshot.png"
done
cat > "$apps/shotoshot.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Shotoshot
$entry_comment
Exec=$exec_bin --capture
Icon=shotoshot
Categories=Graphics;Utility;
Actions=instant;shortcut;settings;quit;

[Desktop Action instant]
$action_instant
Exec=$exec_bin --instant

[Desktop Action shortcut]
$action_shortcut
Exec=$exec_bin --setup

[Desktop Action settings]
$action_settings
Exec=$exec_bin --settings

[Desktop Action quit]
$action_quit
Exec=$exec_bin --quit
EOF
# The resident shows the notification-area icon at login, as on Windows. Settings writes the
# same entry (shotoshot_core::autostart, tested against this text).
if $start_at_login; then
cat > "$autostart/shotoshot.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Shotoshot
Exec=$exec_bin
Icon=shotoshot
NoDisplay=true
EOF
fi
# Editable images (.shoto): the file type, a PNG to every other program, and the hidden
# entry that opens it in Shotoshot on a double-click.
cat > "$mime/packages/shotoshot.xml" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<mime-info xmlns="http://www.freedesktop.org/standards/shared-mime-info">
  <mime-type type="image/x-shotoshot">
$type_comment
    <sub-class-of type="image/png"/>
    <icon name="shotoshot"/>
    <glob pattern="*.shoto"/>
  </mime-type>
</mime-info>
EOF
cat > "$apps/shotoshot-open.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Shotoshot
$open_comment
Exec=$exec_bin %f
Icon=shotoshot
MimeType=image/x-shotoshot;
NoDisplay=true
EOF
# The desktop reads both through caches; one without these tools has no such cache.
if command -v update-mime-database >/dev/null 2>&1; then
    update-mime-database "$mime" >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$apps" >/dev/null 2>&1 || true
fi
echo "Shotoshot installed in $bin."
# Its windows load these libraries when they open: say which package brings a missing one.
libraries=
for ldconfig in ldconfig /sbin/ldconfig /usr/sbin/ldconfig; do
    if listed=$("$ldconfig" -p 2>/dev/null) && [ -n "$listed" ]; then
        libraries=$listed
        break
    fi
done
need() {
    case $libraries in
    *"$1 "*) ;;
    *) echo "Missing library $1 ($2): install the package $3 (Debian, Ubuntu) or $4 (Fedora, Arch)." ;;
    esac
}
# Shotoshot speaks Wayland in a Wayland session, X11 otherwise; unknown (a terminal outside
# the desktop): both.
wayland=true x11=true
if [ -n "${WAYLAND_DISPLAY:-}" ] || [ "${XDG_SESSION_TYPE:-}" = wayland ]; then
    x11=false
elif [ -n "${DISPLAY:-}" ] || [ "${XDG_SESSION_TYPE:-}" = x11 ]; then
    wayland=false
fi
if [ -n "$libraries" ]; then
    need libxkbcommon.so.0 "keyboard" libxkbcommon0 libxkbcommon
    if $wayland; then
        need libwayland-client.so.0 "Wayland sessions" libwayland-client0 "libwayland-client or wayland"
    fi
    if $x11; then
        need libxkbcommon-x11.so.0 "X11 sessions" libxkbcommon-x11-0 libxkbcommon-x11
        need libX11.so.6 "X11 sessions" libx11-6 "libX11 or libx11"
        need libX11-xcb.so.1 "X11 sessions" libx11-xcb1 "libX11-xcb or libx11"
        need libXcursor.so.1 "X11 sessions" libxcursor1 "libXcursor or libxcursor"
        need libXi.so.6 "X11 sessions" libxi6 "libXi or libxi"
    fi
fi
if $updating; then
    # A version that never asked leaves the key to the user, as before.
    "$bin/shotoshot" --linux-shortcut-keep || true
    if grep -q '^desktop none$' "${XDG_CONFIG_HOME:-$HOME/.config}/shotoshot/shortcut.txt" 2>/dev/null; then
        echo "Bind a keyboard shortcut to: $bin/shotoshot --capture"
        echo "(or let Shotoshot set it: Capture shortcut, in its menu or launcher)"
    fi
fi
if [ -n "${WAYLAND_DISPLAY:-}${DISPLAY:-}" ]; then
    # Started now, as at login: a first install asks for its capture key in its own window,
    # an update brings back the resident stopped above.
    nohup "$bin/shotoshot" >/dev/null 2>&1 &
fi
echo "(instant capture to the Desktop: $bin/shotoshot --instant)"
if $former; then
    echo "Replaced the former Shotshot install: rebind any shortcut that ran $bin/shotshot."
fi
