use super::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;

/// The Ctrl flag in the key state of `WM_MOUSEWHEEL` (`MK_CONTROL`, whose module is not among
/// the enabled features).
pub(super) const MK_CONTROL: usize = 0x0008;

impl App {
    pub(super) fn handle(
        &mut self,
        hwnd: HWND,
        msg: u32,
        w: WPARAM,
        l: LPARAM,
    ) -> Result<Option<LRESULT>> {
        let point = Point {
            x: (l.0 as u16 as i16) as f64,
            y: ((l.0 >> 16) as u16 as i16) as f64,
        };
        match msg {
            WM_TIMER if w.0 == editor_events::RETRY => {
                editor_events::dispatch(hwnd, |message, w, l| {
                    self.handle(hwnd, message, w, l).map(|_| ())
                })?;
            }
            editor_process::READY => {
                if let Some(worker) = &mut self.worker
                    && worker.pid() == w.0 as u32
                    && let Some(window) = worker.ready(HWND(l.0 as _))
                {
                    self.activate_editor(window)?;
                }
            }
            editor_process::EXITED => self.editor_exited(hwnd, w.0 as u32)?,
            WM_TIMER if w.0 == EDITOR_TIMER => self.editor_late(hwnd),
            WM_TIMER if w.0 == BRUSH_TIMER => self.brush_timer(hwnd)?,
            // One-shot: the frame it asks for arms the next blink.
            WM_TIMER if w.0 == crate::session::CARET_TIMER => {
                unsafe {
                    let _ = KillTimer(Some(hwnd), crate::session::CARET_TIMER);
                }
                if self.session.is_some() {
                    invalidate(hwnd);
                }
            }
            WM_TIMER if w.0 == QUIT_TIMER => unsafe {
                let _ = KillTimer(Some(hwnd), QUIT_TIMER);
                PostQuitMessage(0);
            },
            instant::FINISHED => self.finish_instant_capture(),
            update_check::CHECKED => self.finish_update_check()?,
            WM_TIMER if w.0 == update_check::RETRY_TIMER => {
                unsafe {
                    let _ = KillTimer(Some(hwnd), update_check::RETRY_TIMER);
                }
                self.finish_update_check()?;
            }
            WM_TIMER if w.0 == instant::RETRY_TIMER => {
                unsafe {
                    let _ = KillTimer(Some(hwnd), instant::RETRY_TIMER);
                }
                self.finish_instant_capture();
            }
            notice::MESSAGE => {
                if self
                    .worker
                    .as_ref()
                    .is_some_and(|worker| worker.pid() == w.0 as u32)
                    && let Some(notice) = Notice::from_code(l.0 as usize)
                {
                    self.notify(notice);
                }
            }
            recall::REGION => {
                if self
                    .worker
                    .as_ref()
                    .is_some_and(|worker| worker.pid() == w.0 as u32)
                {
                    self.recall
                        .keep(recall::unpack(l), std::time::Instant::now());
                }
            }
            GOOGLE_FINISHED => self.finish_google_search(hwnd, crate::google_search::open),

            RENDERER_READY => {
                if let Some(s) = &mut self.session {
                    s.accelerate()?;
                    invalidate(hwnd);
                }
            }

            WM_PAINT => unsafe {
                let mut paint = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut paint);
                let result = if let Some(s) = &mut self.session {
                    s.paint_window(hwnd, hdc)
                } else if self.setup {
                    let mut rect = RECT::default();
                    let _ = GetClientRect(hwnd, &mut rect);
                    self.setup_ui.draw(hdc, rect)
                } else {
                    Ok(())
                };
                let _ = EndPaint(hwnd, &paint);
                result?;
                if let Some(s) = &mut self.session
                    && s.native.accelerate_after_paint
                {
                    s.native.accelerate_after_paint = false;
                    s.prepare_acceleration(hwnd, RENDERER_READY)?;
                }
                if let (Some(probe), Some(s)) = (&mut self.first_frame, &self.session)
                    && probe.painted(s.native.renderer.backend() == Backend::Hardware)?
                {
                    self.close_session(hwnd);
                }
            },
            WM_ERASEBKGND => return Ok(Some(LRESULT(1))),
            WM_COMMAND if self.session.is_some() => {
                invalidate(hwnd);
            }
            WM_HOTKEY if self.setup && self.setup_ui.inline => {
                // A registered shortcut pressed while a Settings or menu row listens is that
                // row's keys.
                self.row_edit_record(hwnd, (l.0 as u32) & 0xffff, (l.0 as u32) >> 16)?;
            }
            WM_HOTKEY if self.setup && !self.answers_behind_setup(hwnd, w.0) => {
                // A registered shortcut pressed in the window is recorded, listening or not.
                self.setup_ui.recording = true;
                self.setup_ui
                    .record((l.0 as u32) & 0xffff, (l.0 as u32) >> 16);
                invalidate(hwnd);
            }
            WM_HOTKEY if self.board_hotkey.matches(w.0) => super::board::spawn_session()?,
            WM_HOTKEY if self.instant.hotkey.matches(w.0) => self.start_instant_capture(hwnd),
            WM_HOTKEY if self.hotkey.matches(w.0) => self.start_capture(hwnd)?,
            CAPTURE_MESSAGE => {
                if w.0 != 0
                    && let Some(probe) = &mut self.first_frame
                {
                    probe.requested(w.0);
                }
                self.recall.offer(recall::unpack(l));
                self.start_capture(hwnd)?;
            }
            WM_KEYUP | WM_SYSKEYUP if self.setup && w.0 == VK_SNAPSHOT.0 as usize => {
                // Print Screen may arrive only on release; other keys record on key-down.
                self.setup_key(hwnd, w.0 as u32)?;
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                // Holding the recorded key must not activate the newly focused Save button.
                if !self.setup || l.0 & (1 << 30) == 0 {
                    self.key(hwnd, w.0 as u32)?;
                }
            }
            WM_KEYUP | WM_SYSKEYUP => {
                if let Some(s) = &mut self.session {
                    s.capture.editor.update_modifiers(modifiers());
                    s.capture.key_up(w.0 as u32);
                    invalidate(hwnd);
                } else if self.setup && self.setup_ui.recording {
                    self.setup_ui.held = input::held_modifiers();
                    invalidate(hwnd);
                }
            }
            WM_SETCURSOR if self.setup => unsafe {
                SetCursor(Some(LoadCursorW(None, IDC_ARROW)?));
                return Ok(Some(LRESULT(1)));
            },
            WM_SETCURSOR if self.session.is_some() => unsafe {
                let s = self.session.as_ref().unwrap();
                let mut location = POINT::default();
                GetCursorPos(&mut location)?;
                let _ = ScreenToClient(hwnd, &mut location);
                let cursor = s.cursor(Point {
                    x: location.x as f64,
                    y: location.y as f64,
                })?;
                SetCursor(Some(cursor));
                return Ok(Some(LRESULT(1)));
            },
            WM_DPICHANGED if self.setup => unsafe {
                let rect = &*(l.0 as *const RECT);
                SetWindowPos(
                    hwnd,
                    None,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )?;
                invalidate(hwnd);
            },
            WM_LBUTTONDOWN => {
                if self.setup {
                    let mut rect = RECT::default();
                    unsafe {
                        GetClientRect(hwnd, &mut rect)?;
                    }
                    let zones = self.setup_ui.zones();
                    if let Some(action) = zones.hit(
                        point.x * zones.size.x / rect.right as f64,
                        point.y * zones.size.y / rect.bottom as f64,
                    ) && (action != 2 || !self.setup_ui.recording)
                    {
                        self.setup_activate(hwnd, action)?;
                    }
                }
                if let Some(s) = &mut self.session {
                    s.capture.hover_hint.update(None, std::time::Instant::now());
                    unsafe {
                        let _ = KillTimer(Some(hwnd), crate::toolbar::HINT_TIMER);
                    }
                }
                if let Some(s) = &mut self.session
                    && let Some(a) = s.mouse_down(hwnd, point)?
                {
                    self.action(hwnd, a)?;
                }
                invalidate(hwnd);
            }
            WM_TIMER if w.0 == crate::toolbar::HINT_TIMER => {
                unsafe {
                    let _ = KillTimer(Some(hwnd), crate::toolbar::HINT_TIMER);
                }
                invalidate(hwnd);
            }
            WM_MOUSELEAVE => {
                if let Some(s) = &mut self.session {
                    s.capture.hover_hint.update(None, std::time::Instant::now());
                }
                unsafe {
                    let _ = KillTimer(Some(hwnd), crate::toolbar::HINT_TIMER);
                }
                invalidate(hwnd);
            }
            WM_MOUSEMOVE => {
                if let Some(s) = &mut self.session {
                    s.refresh_live_sample(point)?;
                    s.mouse_move(hwnd, point);
                    let target = s.capture.hover_target(point);
                    s.capture
                        .hover_hint
                        .update(target, std::time::Instant::now());
                    unsafe {
                        let mut tracking = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tracking);
                    }
                    // Hovering over nothing changes no pixel: repaint only what differs.
                    if s.frame_changed() {
                        invalidate(hwnd);
                    }
                }
            }
            WM_LBUTTONUP => {
                if let Some(s) = &mut self.session {
                    s.mouse_up(hwnd, point);
                    invalidate(hwnd);
                }
            }
            WM_RBUTTONDOWN => {
                if let Some(s) = &mut self.session
                    && s.secondary_down(hwnd, point)
                {
                    invalidate(hwnd);
                }
            }
            WM_MOUSEWHEEL => {
                if let Some(s) = &mut self.session {
                    let delta = (w.0 >> 16) as u16 as i16;
                    if w.0 & MK_CONTROL != 0 && s.zoom_wheel(delta) {
                        // The pointer did not move, but what lies under it did.
                        let pointer = s.capture.pointer;
                        s.mouse_move(hwnd, pointer);
                    } else {
                        s.wheel(hwnd, delta)?;
                    }
                    invalidate(hwnd);
                }
            }
            WM_MBUTTONDOWN => {
                if let Some(s) = &mut self.session
                    && s.pan_begin(hwnd, point)
                {
                    invalidate(hwnd);
                }
            }
            WM_MBUTTONUP => {
                if let Some(s) = &mut self.session {
                    s.pan_end(hwnd);
                    invalidate(hwnd);
                }
            }
            WM_CAPTURECHANGED => {
                if let Some(s) = &mut self.session {
                    s.cancel_gesture(hwnd);
                    s.capture.end_pan();
                    s.capture.hold_space(false);
                    if unsafe { GetForegroundWindow() } == hwnd {
                        s.focus_text();
                    }
                    invalidate(hwnd);
                }
            }
            WM_ACTIVATE if w.0 & 0xffff == WA_INACTIVE as usize => {
                // Space may be released over another window: forget it now.
                if let Some(s) = &mut self.session {
                    s.capture.hold_space(false);
                    s.capture.end_pan();
                    invalidate(hwnd);
                }
            }
            WM_TIMER if w.0 == PRINT_SCREEN_TIMER => self.check_print_screen_option(hwnd)?,
            WM_ACTIVATE if w.0 & 0xffff != WA_INACTIVE as usize => {
                // Back from Windows Settings: the option may be off already.
                if self.setup_ui.watching {
                    self.check_print_screen_option(hwnd)?;
                }
                if let Some(s) = &self.session
                    && s.capture.picker.is_none()
                    && !s.capture.eyedropper
                {
                    s.focus_text();
                }
            }
            WM_DISPLAYCHANGE => {
                self.prepared = None;
                if let Some(presentation) = &self.presentation {
                    presentation.borrow_mut().display_changed()?;
                }
                if let Some(session) = &self.session {
                    if session.board.is_some() {
                        self.close_session_saying(hwnd, Some(Key::ErrorDisplayChangedBoard));
                    } else {
                        self.close_session(hwnd);
                        message(hwnd, &Text::new(Key::ErrorDisplayChanged));
                    }
                }
                if !self.quit_after_capture {
                    // One bake once a storm of changes settles, whatever the screens show.
                    self.board_rebake_forced = true;
                    unsafe {
                        let _ = SetTimer(Some(hwnd), BOARD_TIMER, BOARD_SETTLE_MS, None);
                    }
                }
            }
            WM_SETTINGCHANGE
                if w.0 == SPI_SETDESKWALLPAPER.0 as usize && !self.quit_after_capture =>
            {
                // Our own bake raises this too: look only once things settle, then compare.
                unsafe {
                    let _ = SetTimer(Some(hwnd), BOARD_TIMER, BOARD_SETTLE_MS, None);
                }
            }
            WM_TIMER if w.0 == BOARD_TIMER => {
                unsafe {
                    let _ = KillTimer(Some(hwnd), BOARD_TIMER);
                }
                let forced = std::mem::take(&mut self.board_rebake_forced);
                if super::board::rebake_needed(
                    self.board_visible()?,
                    forced,
                    super::board::desktop_shows_ours,
                )? {
                    let _ = crate::board::bake::spawn();
                }
            }
            crate::presentation::PREFERENCES_CHANGED => {
                if let Some(presentation) = &self.presentation {
                    let preferences = presentation.borrow().preferences.clone();
                    if self.store_presentation_preferences(&preferences)? {
                        crate::language::apply(&self.settings);
                    }
                }
            }
            TRAY_MESSAGE => {
                if matches!(l.0 as u32, WM_LBUTTONUP | WM_RBUTTONUP) {
                    self.tray_click(hwnd)?;
                }
            }
            tray_menu::COMMAND => self.menu_command(hwnd, w.0 as u32, l.0 != 0)?,
            tray_menu::CLOSED => self.menu_closed(HWND(l.0 as _), w.0 != 0),
            tray_menu::EDIT => {
                if let Some(op) = tray_menu::EditOp::unpack(l.0) {
                    self.menu_edit(hwnd, w.0 as u32, op)?;
                }
            }
            WM_QUERYENDSESSION => {
                // Windows is logging off or shutting down: the notes go to disk now, the
                // wallpaper waits for the resident's next start. Never a message box here.
                if self.session.as_ref().is_some_and(|s| s.board.is_some())
                    && let Err(error) = self.save_board(hwnd)
                {
                    eprintln!("The board could not be saved before the session ends: {error}");
                }
                return Ok(Some(LRESULT(1)));
            }
            WM_ENDSESSION
                if shotoshot_core::store::gives_back_on_end_session(w.0 != 0, l.0 as u32) =>
            {
                // Windows closes Shotoshot to remove or update its Store package, which runs
                // nothing at uninstall: give the wallpaper back now, as the website's uninstaller
                // does (Mickael, 2026-11-21). After an update, the restarted resident bakes again.
                // Print Screen has nothing to give back: the package never changes its option.
                // PITFALL: this message is input-synchronous: a COM call to Explorer from this
                // thread fails (RPC_E_CANTCALLOUT_ININPUTSYNCCALL), and Windows starts no new
                // process of a package it is removing (both measured 2026-11-21). The wallpaper
                // goes back from a thread of its own, with its own COM apartment.
                let restored = std::thread::spawn(|| {
                    let _com = crate::ComApartment::new()?;
                    crate::board::bake::restore()
                })
                .join();
                match restored {
                    Ok(Err(error)) => eprintln!("The wallpaper could not be given back: {error}"),
                    Err(_) => eprintln!("The wallpaper could not be given back."),
                    Ok(Ok(())) => {}
                }
                // Windows ends the process after this message: stop now, before the change of
                // wallpaper comes back as a reason to bake the board again.
                unsafe {
                    PostQuitMessage(0);
                }
                return Ok(Some(LRESULT(0)));
            }
            WM_CLOSE => {
                if self.session.is_some() {
                    self.close_session(hwnd);
                } else if self.setup && (self.hotkey.active() || self.print_screen.is_store()) {
                    // In the Store package, the capture key may wait for the Windows option while
                    // the other shortcuts work: `close_setup` quits only without any.
                    self.close_setup(hwnd)?;
                } else {
                    unsafe {
                        PostQuitMessage(0);
                    }
                }
            }
            WM_DESTROY => unsafe {
                editor_events::take(hwnd);
                PostQuitMessage(0);
            },
            _ => return Ok(None),
        }
        let now = std::time::Instant::now();
        if let Some(s) = &mut self.session {
            let (current, field_ink) = (s.toolbar_color(), s.field_ink());
            s.capture.observe_toolbar(current, field_ink, now);
        }
        unsafe {
            let _ = KillTimer(Some(hwnd), crate::toolbar::HINT_TIMER);
            if let Some(delay) = self.session.as_ref().and_then(|s| s.capture.next_tick(now)) {
                SetTimer(Some(hwnd), crate::toolbar::HINT_TIMER, delay, None);
            }
        }
        self.persist_brush(hwnd)?;
        self.persist_custom_color()?;
        Ok(Some(LRESULT(0)))
    }

    /// Whether hot key `id` does its work although the shortcut window is open: that window is
    /// behind another one, so the user is not choosing keys, perhaps not even aware of it.
    fn answers_behind_setup(&self, hwnd: HWND, id: usize) -> bool {
        let behind = unsafe { GetForegroundWindow() } != hwnd;
        behind
            && (self.hotkey.matches(id)
                || self.instant.hotkey.matches(id)
                || self.board_hotkey.matches(id))
    }

    /// Keeps the fields the presentation changed by manipulation. Persisted settings are read
    /// back first, since another window may have saved duration, colors, shortcuts or the
    /// language while the notification was queued. Returns true when they were read back: only
    /// then can the language have changed (diagnostics keep English).
    pub(super) fn store_presentation_preferences(
        &mut self,
        preferences: &crate::settings::PresentationSettings,
    ) -> Result<bool> {
        let mut next = if self.persist_preferences {
            Settings::load().map_err(crate::settings::unreadable)?
        } else {
            self.settings.clone()
        };
        next.presentation.input_offset = preferences.input_offset;
        next.presentation.stroke_width = preferences.stroke_width;
        if self.persist_preferences {
            next.save().map_err(crate::settings::unsaved)?;
        }
        self.settings = next;
        Ok(self.persist_preferences)
    }

    /// Hands the prepared page to `open` (the browser). The capture stays open behind the
    /// browser, as after Alt+Tab: the taskbar, Alt+Tab or the capture shortcut bring it back.
    pub(super) fn finish_google_search(
        &mut self,
        hwnd: HWND,
        open: impl FnOnce(HWND, &std::path::Path) -> bool,
    ) {
        let Some(receiver) = self.google_search.take() else {
            return;
        };
        if let Some(s) = &mut self.session {
            s.capture.searching = false;
        }
        match receiver.try_recv() {
            Ok(Ok(page)) => {
                if !open(hwnd, std::path::Path::new(&page)) {
                    message(hwnd, &Text::new(Key::ErrorLensBrowser));
                }
            }
            Ok(Err(error)) => message(
                hwnd,
                &Text::with(Key::ErrorLensFailed, &[("detail", &error)]),
            ),
            Err(_) => message(hwnd, &Text::new(Key::ErrorLensInterrupted)),
        }
        invalidate(hwnd);
    }
}
