# Changelog

What changed in each version of Shotoshot, newest first.

## 0.3.58 · 2026-12-23

- On Linux, Shotoshot finally answers you: on X11 desktops its messages stayed blank or vanished in a blink. "Copied" and "saved" now show up at the bottom of the screen, green tick included, without grabbing your keyboard.
- The mouse can take a nap: F grabs the whole screen, the arrows move your selection, Ctrl+arrows resize it, and Ctrl+A picks up everything you have drawn.
- On Linux, Settings now has an Interface size, up to 200 %: larger toolbars, hints and windows, for tired eyes and very sharp screens.
- Hints learned some manners: they no longer sit on the next tool or on the text you just typed, and you can draw inside a tiny selection without resizing it by accident.
- An Arrow tool set to Alt+F now stays on Alt+F: it used to forget at every start.

## 0.3.57 · 2026-12-17

- The live magnifier lost the thin light line that circled it over dark backgrounds: it now melts into the screen, edge included.

## 0.3.56 · 2026-12-17

- Ctrl+S now saves without a single question: same folder, same type as last time, next number. The Save button always asks where and as what, so turning an editable image into a PNG is one click away.
- A simple click with the pen or the highlighter leaves a dot, and a click with the blur hides a little square: no need to wiggle the mouse any more.
- Text can now wear several colours: pick a new one while typing and only the next letters take it, or select a few letters and recolour just those.

## 0.3.55 · 2026-12-16

- A left click on the Shotoshot icon next to the clock now takes a screenshot straight away; a right click opens the menu, with every option and the way to Settings.
- The installer asks for your language with a tidy drop-down list, your Windows language already picked, instead of a long list of fifteen buttons.

## 0.3.54 · 2026-12-14

- A Linux update, for the many of you on Linux: captures open faster (much faster on Raspberry Pi and other wlroots desktops), and the editor stops repainting the whole screen every time the mouse twitches.
- Linux gets its own Settings window, from the tray menu or the launcher: start at login, mini toolbar, language, capture key and updates.
- Saving on Linux now works like on Windows: Shotoshot asks where, remembers the folder, and tells you where the file landed. Copy and the instant screenshot say so too.
- The Google Lens button finally does something on Linux.
- Shortcuts work with Russian, Ukrainian, Greek and other non-Latin keyboards, and Japanese, Chinese and Korean input methods can type in text boxes.
- Updating no longer makes the tray icon vanish on the next click, and without a tray the launcher offers instant screenshot, capture key, Settings and Quit.
- Linux Mint and older GNOME versions get the capture key set up for them, and several screens with fractional scaling no longer get squeezed into one.

## 0.3.53 · 2026-12-14

- On GNOME without the AppIndicator extension, Shotoshot no longer quits at start: it keeps running without its icon, the capture key still works, and the icon turns up as soon as the extension does.

## 0.3.52 · 2026-12-01

Nothing you would notice in this version: the work is under the hood.

## 0.3.51 · 2026-11-24

Nothing you would notice in this version: the work is under the hood.

## 0.3.50 · 2026-11-21

- Shotoshot is coming to the Microsoft Store: installed from there, Windows trusts it at once and updates arrive on their own. The Updates button simply opens the Store.
- With both the website and Store versions set to start with Windows, the second one now steps aside quietly instead of announcing that Shotoshot is already running.

## 0.3.49 · 2026-11-19

Nothing you would notice in this version: the work is under the hood.

## 0.3.48 · 2026-11-19

- On Linux, the first install now offers a capture key (Print Screen by default) and sets it up in the desktop itself. The desktop's own screenshot tool keeps its other shortcuts, no hard feelings.

## 0.3.47 · 2026-11-19

- The live magnifier now behaves like a real one: the middle stays flat and sharp, and the edge curves gently back into the screen. No more hard ring where the zoom stops, just glass.

## 0.3.46 · 2026-11-13

- Settings, General now has a Check for updates button. It only asks when you click it, and if a newer version is out, Download opens the page in your browser. No sneaky background checks, ever.

## 0.3.45 · 2026-11-12

- The language picker moved into Settings, General, where settings belong. It no longer offers a vague "system language" option: the language Windows speaks is simply ticked until you pick another.

## 0.3.44 · 2026-11-08

- The paint bucket now fills a shape you draw with the pen, as long as you close it: a heart, a cloud, a wobbly circle. Lift the pen near where you started, click inside, done. Your hand does not need to be perfect.

## 0.3.43 · 2026-11-07

Nothing you would notice in this version: the work is under the hood.

## 0.3.42 · 2026-11-07

- New in Settings, Presentation: an OBS mirror switch, off by default. Turn it on if you stream, and OBS captures the pointer effects, the keyboard, the mouse and the shapes from a hidden window. Everyone else gets a lighter Shotoshot that no longer keeps a graphics device busy for a mirror nobody watches.

## 0.3.41 · 2026-11-06

- The mini toolbar now remembers how you left it: unfold it once and the next captures open unfolded too, until you fold it again.

## 0.3.40 · 2026-11-06

- The blur no longer asks twice: draw the zone and its strength follows its size, so a big title gets a thick fog and a small line just enough.

## 0.3.39 · 2026-11-06

- A mini toolbar for quick captures: switch it on in Settings, and each capture opens with just the pen, copy and save, while the three dots bring back every other tool. Thanks to moondling for the idea.

## 0.3.38 · 2026-11-06

- Pasting a capture into tools that used to come up empty, like Claude Code or PowerShell scripts, now works: the image finally arrives the right way up for them too.

## 0.3.37 · 2026-11-06

- Esc no longer throws away the text you are typing: it keeps it, and a click beside it just finishes it instead of starting an empty one.
- Saving opens the modern Windows dialog, on the screen you are working on rather than the main one.
- The menu now says what Instant screenshot and Board are, and an instant screenshot tells you the name of the file it just left on your Desktop.
- Started from the Start menu, Shotoshot says it is running and which key takes a screenshot, instead of hiding quietly by the clock.
- The eraser outlines in red what it is about to remove, so a neighbouring arrow no longer leaves without warning.
- Small mysteries solved: the Ellipse hint mentions Alt, a shape picked from the menu says to draw it, the eyedropper confirms the colour code is copied, and the menu lost a stray "==".

## 0.3.36 · 2026-11-04

- In the tray menu, the name and the keys of a command light up on their own: the name runs it, the keys change it. Arrow, Rectangle and Ellipse now draw their shape when clicked.

## 0.3.35 · 2026-11-04

- The tray menu learned the same trick: click the keys shown next to a command and type new ones right there, without opening Settings. Clicking the name still runs it.

## 0.3.34 · 2026-11-04

- Changing a shortcut in Settings no longer opens a window: click its row, press the new keys, done. Esc changes your mind, the round arrow brings the default back, and right after saving, one click gives you the old keys again.

## 0.3.33 · 2026-11-04

- Updating Shotoshot keeps your screenshot key and asks nothing: the key window only greets a first install, with Print Screen taken from Windows by default.

## 0.3.32 · 2026-11-04

Nothing you would notice in this version: the work is under the hood.

## 0.3.31 · 2026-11-04

- The installer no longer offers a vague "Windows language" option: your own language is simply ticked already, Polish for a Polish Windows, Spanish for a Spanish one.
- Print Screen belongs to Shotoshot the moment the shortcut window appears after install, instead of waiting for you to click Save; press another key there to pick a different one.
- Changing a shortcut from Settings opens its window in front, not hidden behind Settings where it looked like nothing happened.

## 0.3.30 · 2026-10-30

- Arrows pulled out of a text box now really touch: they start from inside the box and the tip bites into its target, no more hairline gap at either end.
- An arrow whose start came off its box no longer slides along the box's edge: it leaves square, crosses halfway and lands square, a tidy S.
- No more ugly little hooks between boxes that sit close together or almost level: the arrow crosses right in the middle, or simply goes straight.
- A text box left empty stays put at the size you drew it, ready to be typed into later (a file holding one needs this version to open).

## 0.3.29 · 2026-10-30

- New Blur tool (X): drag a rectangle over a password, an address or a face and it becomes unreadable for good, scrambled before being blurred; the mouse wheel sets how strong.
- Saved as an editable image, the hidden zone is destroyed in the file too, so nobody can dig the original back out.

## 0.3.28 · 2026-10-30

- Text boxes sprout four little dots when you hover them: pull one and out comes an arrow, leaving the box square-on and turning neat rounded corners. Drop it on another box or shape and it stays hooked on, wherever you move either one.

## 0.3.27 · 2026-10-30

- The loupe's size and zoom are now sliders: from a modest 120 px to a generous 480 px, and from 2× all the way up to 8× for the tiniest print.
- Text boxes can have their own text colour: pick Text color next to Box color and the palette paints the letters instead of the box. Right-click it to go back to automatic black or white.

## 0.3.26 · 2026-10-30

- The Click sound of the pointer effects actually clicks now: it was so short that speakers waking up swallowed it whole.

## 0.3.25 · 2026-10-30

- Arrows and lines can now bend: drag the blue dot in their middle, right after drawing or once selected, and they curve through it, head and all. Bring it back near the straight line and it snaps straight again.
- The tray menu slims down to what you actually click: capture, board and the presentation switches, with every shortcut drawn as real keys.
- The tray menu now lists the Arrow, Rectangle and Ellipse shortcuts under Temporary shapes: a click lets you pick new keys on the spot, no detour through Settings.
- Everything you set once moves to a new Settings window: general options, all your shortcuts in one list, presentation sizes and the pointer effects.
- Pointer effects become tidy cards, one per effect with its own switch, so you only see the settings you are actually tweaking.
- Moving the on-screen keyboard is a switch in Settings now: no more padlock, and Settings stays open while you place it.
- Didn't know the mouse wheel sets the thickness of arrows, shapes, pen and text? Neither did one of our testers: a small label next to the pointer now says so, until you've used it once.
- A shortcut another app has grabbed now turns orange, instead of hiding behind a tiny "(in use)".
- Settings got a makeover: clearer type, an icon on every row, and short hints where a label was not enough. In the tray menu, Quit is now the power button and Clear board a bin, so nobody mistakes it for a rake anymore.

## 0.3.24 · 2026-10-29

- On Linux with labwc (Raspberry Pi OS), the Magnifier joins the tray menu: tick it and the screen under your pointer grows, drawn by labwc itself, so recordings see it too.
- It is square for now, as labwc only knows squares; it turns round, with the soft edge of Windows, as soon as labwc learns circles.

## 0.3.23 · 2026-10-29

- With two screens, the settings submenus no longer wander off to the neighbouring screen: when the menu sits at the right edge, they open on its left instead.

## 0.3.22 · 2026-10-28

- New Magnifier, switched on from the notification menu or Pointer effects: a round lens follows your pointer and enlarges whatever sits under it, at 2x, 3x or 4x, in three sizes.
- Give it a shortcut if you like: one press switches it on or off, or it shows only while you hold the key, for a quick peek.
- Its edge melts softly into the screen, the taskbar gets enlarged too, it never magnifies itself, and it works with or without the halo.
- Screen recorders and screen sharing see it too, so your audience finally squints less than you do.

## 0.3.21 · 2026-10-28

- The faint frame that showed around the on-screen keyboard while you typed is gone: now it's just the keys you press, floating on their own.

## 0.3.20 · 2026-10-28

- New Text box tool (B): click and type to get text on a rounded colour panel, or drag first to choose how wide it is and let the lines wrap by themselves. The text sits in the middle and turns black or white so it always reads.
- A text box behaves like any other annotation: move it, recolour it, copy it, undo it. Dragging a corner of a wrapped box changes its width, not its font, and it reopens just as editable from a .shoto file.

## 0.3.19 · 2026-10-28

- The on-screen keyboard and mouse now keep out of sight: only the keys and buttons you press show up, right where they sit, then fade away. Your audience sees what you do, not a keyboard parked on the screen.
- To place them, pick Move keyboard and mouse in the menu: they show in full until you lock them again, and once locked they never catch a click meant for the window below.
- The keyboard layout menu is gone: a keyboard that only shows the keys you press takes no room, so it's always the full one now.
- Moving the spotlight no longer flashes a thin see-through gap at the edge of its shadow.

## 0.3.18 · 2026-10-28

- The spotlight's shadow now fades in gently around the light instead of starting at a hard edge, for circles and bands alike. Less flashlight, more stage lighting.
- The Pointer effects window gets a switch to show or hide the halo, and tweaking any effect turns the halo on by itself: no more adjusting settings for a pointer you can't see.

## 0.3.17 · 2026-10-28

- The pointer's ribbon trail now flows in one smooth curve, even when you whip the mouse around: no more little corners giving away how it was drawn.
- Shaking the mouse no longer sets off a giant circle around the pointer. It kept firing during ordinary back-and-forth moves, so it's gone for good.

## 0.3.16 · 2026-10-28

- New Pointer effects window, right under the halo in the menu: pick a disc, a ring or a neon glow, add a trail of sparks or stars, ripples and sounds on clicks, a spotlight that dims everything else, and shake the mouse to find it. The window shows each change live, before your audience sees it.

## 0.3.15 · 2026-10-24

- Saved captures are now simply named 001, 002, 003 and so on. Less clutter, same order, and the count picks up where the old names left off.

## 0.3.14 · 2026-10-23

- Hovering with the paint bucket now traces a dotted outline around what it's about to fill, instead of a pale tint that looked like see-through paint.

## 0.3.13 · 2026-10-23

- Taking several captures in a row? The next one opens on the area you just used, ready to annotate. Click outside it for a fresh one; after five quiet minutes it starts blank again.
- Ctrl+C right after typing a text now copies the image, as you meant, instead of quietly copying that text.

## 0.3.12 · 2026-10-23

Nothing you would notice in this version: the work is under the hood.

## 0.3.11 · 2026-10-23

- Second take: when the toolbar has to sit above your selection, it now steps aside to the left of the size badge instead of climbing over it.

## 0.3.10 · 2026-10-23

- Selecting near the bottom of the screen no longer parks the toolbar on top of the size and full-screen buttons. Everyone gets their own spot now.

## 0.3.9 · 2026-10-22

- The crosshair now picks black or white to match what's underneath, so it no longer plays hide-and-seek on pale pages.
- The capture click now always plays, so its switch left the menu. Prefer silence? An empty custom sound file does the trick (see the README).

## 0.3.8 · 2026-10-22

- **New** · Shotoshot now speaks 15 languages. Pick yours when installing, or switch anytime from the menu.
- **New** · Searching an image on Google now opens the results in your language, not just in English.
- No more squinting at the toolbar: the tool in your hand lights up blue with a little bounce, and your drawing colour sits in a white ring.

## 0.3.7 · 2026-10-17

- **New** · The bucket now stops at the lines you've already drawn, like paint poured into a colouring book. Right-click takes a fill back off.
- **Fixed** · Search an image on Google and your capture now waits behind the browser instead of vanishing.

## 0.3.6 · 2026-10-17

- Scroll over a selected shape to grow or shrink it. It keeps its colour and starts from its own size.

## 0.3.5 · 2026-10-17

- **New** · You can start a shape, or erase, outside the capture area. Arrows pointing at things off the edge, finally.
- The eraser rubs out freehand ink wherever it passes, and the mouse wheel sets its size.
- Hover anything and Shotoshot shows what a click would grab, before you click.
- Redrawn toolbar icons, now in the colour you're drawing with.

## 0.3.4 · 2026-10-17

- **Fixed** · Three screens under Wayland? Shotoshot now captures each one properly instead of squashing them into one. Thanks to our first bug report from the outside world.

## 0.3.3 · 2026-10-17

- The arrow tool is in your hand from the start, and text gets a real blinking cursor.

## 0.3.2 · 2026-10-15

- Installing takes one click: no questions, and Shotoshot starts by itself.

## 0.3.1 · 2026-10-15

- **Fixed** · "Search with Google Lens" works again in Brave and Edge, where it used to show an empty "expired" page.

## 0.3.0 · 2026-10-11

- **New** · The Board: write notes straight onto your desktop wallpaper, one board per screen. They stay under your windows until you clear them (Alt+B).
- Zoom and pan each screen of the Board on its own.
- A new eraser takes whole shapes in one click or one sweep.

## 0.2.0 · 2026-10-10

- **New** · Save a capture as an editable .shoto image. Reopen it later and every arrow, box and text can still be moved. Explorer even shows a thumbnail.
- **New** · Paint bucket: fill a shape, recolour a line, or flood the whole capture.
- Presentation mode shows your keyboard and mouse separately, with a choice of layouts.
- The capture appears instantly, Print Screen stays yours even when the Snipping Tool tries to take it back, and Alt+Tab no longer loses your annotations.
- Save as PNG or JPEG, and Page Up / Page Down move a shape above or below the others.

## 0.1.0 · 2026-09-24

- Capture a zone, annotate it with arrows, boxes, text and highlighter, or draw live on your desktop while you present.
