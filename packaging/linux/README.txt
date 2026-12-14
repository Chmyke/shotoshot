Shotoshot for Linux

Install:   sh install.sh      (current user only, no root)
           Installing over an older version stops the running Shotoshot and
           starts the new one.
Remove:    sh uninstall.sh    (gives the capture key back to your desktop)

Capture:   the first start asks for the capture key (Print Screen proposed)
           and sets it in your desktop's own shortcuts, on labwc (Raspberry
           Pi OS), GNOME, KDE Plasma and XFCE. Change it later with Capture
           shortcut, in the Shotoshot menu or launcher. On other desktops,
           bind a keyboard shortcut in their settings to
           ~/.local/bin/shotoshot --capture
           (Wayland does not let applications own global shortcuts.)
Instant:   ~/.local/bin/shotoshot --instant saves the screen to your Desktop.
Save:      Ctrl+S saves a PNG to your Pictures folder.
Editable:  Ctrl+Shift+S saves an editable image (.shoto) there instead. Open it
           later and the capture comes back with every annotation still an
           object; Ctrl+S then rewrites the file, Ctrl+Shift+S saves a PNG.
           It keeps the whole screen as it was, not only the selection: share
           the PNG, keep the .shoto.
Tray:      the Shotoshot icon starts at login; click it to capture. Its menu
           also holds the instant screenshot, the capture shortcut, the
           language, the update check, Settings and Quit.
           GNOME needs the AppIndicator extension to show it. Without it,
           Shotoshot still runs, and its launcher (right-click it in the
           applications menu or dock) offers Instant screenshot, Capture
           shortcut, Settings and Quit Shotoshot.
Login:     Shotoshot starts at login through XDG autostart (Settings,
           Start at login). sway, Hyprland and
           i3 ignore it: add  exec ~/.local/bin/shotoshot  to their config.
Magnifier: under labwc (Raspberry Pi OS), the menu's Magnifier switches on
           labwc's own magnifier around the pointer, 240 px at 2x (the sizes
           of the Windows settings). It is square: labwc draws no round one.
           Shotoshot adds a marked block to ~/.config/labwc/rc.xml and
           themerc-override while it is on and takes it out when you switch
           it off, quit or uninstall. Ctrl+Alt+M switches labwc's magnifier
           too, without Shotoshot knowing: use one or the other.

Requires glibc 2.31 or later (Debian 11, Ubuntu 20.04 and later), a desktop
with the XDG screenshot portal (GNOME, KDE, wlroots compositors such as labwc
or Sway, most X11 desktops), and these libraries, which install.sh checks:
libxkbcommon; on Wayland, libwayland-client; on X11, libxkbcommon-x11,
libX11, libX11-xcb, libXcursor and libXi.
Not yet on Linux: presentation mode, the Board (desktop notes), Google Lens,
live capture.

License and source code: see ABOUT.txt.
