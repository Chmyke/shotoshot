//! ROLE: Keyboard handling of a capture session.
//! INVARIANTS: Key codes are Windows virtual-key codes, the canonical format across
//! platforms; each platform translates its own key events into them.
use crate::{Capture, Host, toolbar::Action};
use shotoshot_core::{Modifiers, Point, Tool};

pub(crate) const KEY_TAB: u32 = 9;
pub(crate) const KEY_SPACE: u32 = 32;
pub(crate) const KEY_ENTER: u32 = 13;
pub(crate) const KEY_ESCAPE: u32 = 27;
pub(crate) const KEY_PAGE_UP: u32 = 33;
pub(crate) const KEY_PAGE_DOWN: u32 = 34;
pub(crate) const KEY_LEFT: u32 = 37;
pub(crate) const KEY_UP: u32 = 38;
pub(crate) const KEY_RIGHT: u32 = 39;
pub(crate) const KEY_DOWN: u32 = 40;
pub(crate) const KEY_DELETE: u32 = 46;
const KEY_0: u32 = 48;
const KEY_NUMPAD_0: u32 = 96;
const KEY_A: u32 = 65;
const KEY_C: u32 = 67;
const KEY_V: u32 = 86;

/// What the platform must do after a key press.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum KeyOutcome {
    /// Nothing changed; no repaint.
    Ignored,
    /// The capture changed; repaint.
    Handled,
    /// Run a toolbar action, then repaint.
    Action(Action),
    /// Ctrl+C: copy selected annotations, or the image when none is selected (a text
    /// selected by its own commit does not count).
    CopyAnnotations,
    /// Ctrl+V: paste annotations copied from this session.
    PasteAnnotations,
    /// Escape with nothing pending: end the session.
    Close,
}

impl Capture {
    pub fn key<H: Host>(&mut self, host: &mut H, key: u32, m: Modifiers) -> KeyOutcome {
        if host.dimension_key(self, key) {
            return KeyOutcome::Handled;
        }
        self.editor.update_modifiers(m);
        if let Some(picker) = &self.picker {
            match key {
                KEY_ENTER => {
                    let rgb = picker.color();
                    self.picker = None;
                    self.accept_custom_color(host, rgb);
                    host.focus_text();
                }
                KEY_ESCAPE => {
                    self.cancel_gesture(host);
                    host.focus_text();
                }
                _ => {}
            }
            return KeyOutcome::Handled;
        }
        if self.eyedropper {
            if key != KEY_ESCAPE {
                return KeyOutcome::Ignored;
            }
            self.cancel_gesture(host);
            host.focus_text();
            return KeyOutcome::Handled;
        }
        if host.text_active() {
            return KeyOutcome::Ignored;
        }
        if key == KEY_TAB {
            self.toolbar_visible = !self.toolbar_visible;
            return KeyOutcome::Handled;
        }
        if key == KEY_ESCAPE {
            return if self.cancel_gesture(host) {
                KeyOutcome::Handled
            } else {
                KeyOutcome::Close
            };
        }
        if key == KEY_SPACE && !self.views.is_empty() {
            self.hold_space(true);
            return KeyOutcome::Handled;
        }
        if m.ctrl && !m.alt && !m.shift && matches!(key, KEY_0 | KEY_NUMPAD_0) && self.reset_view()
        {
            self.adopt_scale();
            return KeyOutcome::Handled;
        }
        // With no annotation selected, the arrows adjust the region itself.
        let amount = if m.shift { 10. } else { 1. };
        let arrow = match key {
            KEY_LEFT => Some(Point { x: -amount, y: 0. }),
            KEY_RIGHT => Some(Point { x: amount, y: 0. }),
            KEY_UP => Some(Point { x: 0., y: -amount }),
            KEY_DOWN => Some(Point { x: 0., y: amount }),
            _ => None,
        };
        if let Some(by) = arrow
            && !m.alt
            && self.editor.selected.is_empty()
        {
            self.nudge_region(by, m.ctrl);
            return KeyOutcome::Handled;
        }
        if m.ctrl {
            let plain = !m.alt && !m.shift;
            if plain && key == KEY_A {
                if self.selecting {
                    return KeyOutcome::Action(Action::FullScreen);
                }
                self.select_all();
                return KeyOutcome::Handled;
            }
            return if plain && key == KEY_C && self.selection_is_committed_text() {
                KeyOutcome::Action(Action::Copy)
            } else if plain && key == KEY_C {
                KeyOutcome::CopyAnnotations
            } else if plain && key == KEY_V {
                KeyOutcome::PasteAnnotations
            } else {
                crate::toolbar::shortcut_action(key, true, m.shift, m.alt)
                    .map_or(KeyOutcome::Handled, KeyOutcome::Action)
            };
        }
        if let Some(a) = crate::toolbar::shortcut_action(key, false, m.shift, m.alt) {
            // A reopened file has no live desktop, nor a platform without live capture; a board
            // has no capture to blur.
            if (a == Action::Live && (self.reopened || !self.live_available))
                || (a == Action::Tool(Tool::Blur) && self.board)
            {
                return KeyOutcome::Handled;
            }
            return KeyOutcome::Action(a);
        }
        match key {
            KEY_DELETE => self.editor.delete_selection(),
            // Through the pile, as the arrows move across the plane; Shift goes all the way.
            KEY_PAGE_UP => self.editor.raise_selection(m.shift),
            KEY_PAGE_DOWN => self.editor.lower_selection(m.shift),
            _ => {
                if let Some(by) = arrow {
                    self.editor.nudge(by);
                }
            }
        }
        KeyOutcome::Handled
    }
    /// Every annotation selected, the select tool in hand to move them.
    fn select_all(&mut self) {
        let ids: Vec<u64> = self.editor.objects().iter().map(|o| o.id).collect();
        if !ids.is_empty() {
            self.editor.cancel();
            self.editor.tool = Tool::Select;
            self.editor.selected = ids;
            // A choice, no longer the text its own commit left selected; and a tool in hand.
            self.committed_text = None;
            self.bucket = false;
        }
    }
    /// A key released; only Space matters, which ends the pan modifier.
    pub fn key_up(&mut self, key: u32) {
        if key == KEY_SPACE {
            self.hold_space(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Image, test_host::FakeHost};
    use shotoshot_core::{Rect, TextSpec};

    fn capture() -> Capture {
        let mut c = Capture::new(Image::solid(900, 600, [0, 0, 0, 255]));
        c.region = Rect::new(Point { x: 100., y: 100. }, Point { x: 600., y: 400. });
        c.selecting = false;
        c
    }
    fn ctrl() -> Modifiers {
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        }
    }
    #[test]
    fn g_arms_the_bucket_and_keys_keep_working_while_it_waits() {
        let mut c = capture();
        let mut host = FakeHost::default();
        let none = Modifiers::default();
        assert_eq!(c.key(&mut host, 71, none), KeyOutcome::Action(Action::Fill));
        c.action(&mut host, Action::Fill);
        // Unlike the eyedropper, the bucket leaves the keyboard free: 6 picks its colour.
        let black = Action::Color(crate::toolbar::COLORS[5]);
        assert_eq!(c.key(&mut host, 54, none), KeyOutcome::Action(black));
        assert_eq!(c.key(&mut host, KEY_ESCAPE, none), KeyOutcome::Handled);
        assert!(!c.bucket);
        assert_eq!(c.key(&mut host, KEY_ESCAPE, none), KeyOutcome::Close);
    }
    #[test]
    fn ctrl_c_copies_the_image_after_a_text_commit_until_the_next_press() {
        let mut c = capture();
        let mut host = FakeHost::default();
        c.editor.add_text(
            Point { x: 200., y: 200. },
            "Note".into(),
            TextSpec::default(),
        );
        let id = c.editor.objects()[0].id;
        c.select_committed_text(id);
        assert_eq!(
            c.key(&mut host, KEY_C, ctrl()),
            KeyOutcome::Action(Action::Copy)
        );
        // The user's own click on it makes it a choice: Ctrl+C copies the text.
        c.pointer_down(&mut host, Point { x: 205., y: 210. }, Modifiers::default())
            .unwrap();
        c.editor.select_only(id);
        assert_eq!(c.key(&mut host, KEY_C, ctrl()), KeyOutcome::CopyAnnotations);
    }
    #[test]
    fn a_click_off_the_text_being_typed_settles_it_without_opening_another() {
        let mut c = capture();
        let mut host = FakeHost::default();
        c.editor.tool = shotoshot_core::Tool::Text;
        let first = Point { x: 200., y: 200. };
        c.pointer_down(&mut host, first, Modifiers::default())
            .unwrap();
        assert!(host.text_open);
        c.pointer_down(&mut host, Point { x: 400., y: 300. }, Modifiers::default())
            .unwrap();
        assert!(!host.text_open, "settled, no new empty text");
        assert_eq!(host.text_at, Some(first));
        // The next click on free space starts a new text, as before.
        c.pointer_down(&mut host, Point { x: 400., y: 300. }, Modifiers::default())
            .unwrap();
        assert!(host.text_open);
    }
    #[test]
    fn escape_closes_only_when_nothing_is_pending() {
        let mut c = capture();
        let mut host = FakeHost::default();
        c.eyedropper = true;
        let none = Modifiers::default();
        assert_eq!(c.key(&mut host, KEY_ESCAPE, none), KeyOutcome::Handled);
        assert!(!c.eyedropper);
        assert_eq!(c.key(&mut host, KEY_ESCAPE, none), KeyOutcome::Close);
    }
    #[test]
    fn shortcuts_tab_and_clipboard_keys_map_to_outcomes() {
        let mut c = capture();
        let mut host = FakeHost::default();
        let none = Modifiers::default();
        assert_eq!(
            c.key(&mut host, 82, none),
            KeyOutcome::Action(Action::Tool(Tool::Rectangle))
        );
        assert_eq!(c.key(&mut host, KEY_C, ctrl()), KeyOutcome::CopyAnnotations);
        assert_eq!(
            c.key(&mut host, KEY_V, ctrl()),
            KeyOutcome::PasteAnnotations
        );
        assert_eq!(c.key(&mut host, KEY_TAB, none), KeyOutcome::Handled);
        assert!(!c.toolbar_visible);
    }
    #[test]
    fn arrows_nudge_the_selection_and_text_editing_swallows_keys() {
        let mut c = capture();
        let mut host = FakeHost::default();
        c.editor
            .begin(Point { x: 200., y: 200. }, Modifiers::default());
        c.editor.update(Point { x: 300., y: 300. });
        c.editor.finish();
        c.editor.select_only(c.editor.objects()[0].id);
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        c.key(&mut host, KEY_RIGHT, shift);
        assert_eq!(c.editor.objects()[0].bounds().min.x, 210.);
        host.text_open = true;
        assert_eq!(
            c.key(&mut host, KEY_DELETE, Modifiers::default()),
            KeyOutcome::Ignored
        );
        assert_eq!(c.editor.objects().len(), 1);
    }
    #[test]
    fn a_capture_can_be_framed_from_the_keyboard_alone() {
        let none = Modifiers::default();
        let shift = Modifiers {
            shift: true,
            ..none
        };
        let mut host = FakeHost::default();
        for start in [(70, none), (KEY_A, ctrl())] {
            let mut c = Capture::new(Image::solid(900, 600, [0, 0, 0, 255]));
            let KeyOutcome::Action(action) = c.key(&mut host, start.0, start.1) else {
                panic!("{start:?} selects the screen");
            };
            c.action(&mut host, action);
            assert!(!c.selecting);
            assert_eq!(
                c.region,
                Rect::new(Point::default(), Point { x: 900., y: 600. })
            );
            // Ctrl resizes from the right and bottom edges, the arrows alone move.
            let both = Modifiers {
                shift: true,
                ..ctrl()
            };
            c.key(&mut host, KEY_LEFT, both);
            c.key(&mut host, KEY_UP, ctrl());
            c.key(&mut host, KEY_RIGHT, none);
            c.key(&mut host, KEY_DOWN, shift);
            assert_eq!(
                c.region,
                Rect::new(Point { x: 1., y: 1. }, Point { x: 891., y: 600. }),
                "moved, never off the screen"
            );
        }
    }
    #[test]
    fn f_does_nothing_while_a_region_is_being_dragged() {
        let mut c = Capture::new(Image::solid(900, 600, [0, 0, 0, 255]));
        let mut host = FakeHost::default();
        let none = Modifiers::default();
        c.pointer_down(&mut host, Point { x: 10., y: 10. }, none)
            .unwrap();
        c.pointer_move(&mut host, Point { x: 90., y: 90. }, none);
        c.action(&mut host, Action::FullScreen);
        assert!(c.selecting);
        assert_eq!(c.region.unwrap().max, Point { x: 90., y: 90. });
    }
    #[test]
    fn ctrl_a_selects_every_annotation() {
        let mut c = capture();
        let mut host = FakeHost::default();
        for at in [200., 300.] {
            c.editor.begin(Point { x: at, y: at }, Modifiers::default());
            c.editor.update(Point {
                x: at + 50.,
                y: at + 50.,
            });
            c.editor.finish();
        }
        c.editor.selected.clear();
        assert_eq!(c.key(&mut host, KEY_A, ctrl()), KeyOutcome::Handled);
        assert_eq!(c.editor.selected.len(), 2);
        assert_eq!(c.editor.tool, Tool::Select);
    }
    #[test]
    fn ctrl_a_makes_a_committed_text_a_choice_and_puts_the_bucket_down() {
        let mut c = capture();
        let mut host = FakeHost::default();
        c.editor.add_text(
            Point { x: 200., y: 200. },
            "Note".into(),
            TextSpec::default(),
        );
        c.select_committed_text(c.editor.objects()[0].id);
        c.bucket = true;
        c.key(&mut host, KEY_A, ctrl());
        assert!(!c.bucket);
        assert_eq!(c.key(&mut host, KEY_C, ctrl()), KeyOutcome::CopyAnnotations);
    }
    #[test]
    fn page_keys_move_the_selection_through_the_pile_and_shift_sends_it_to_the_end() {
        let mut c = capture();
        let mut host = FakeHost::default();
        for (from, to) in [(200., 300.), (210., 310.), (220., 320.)] {
            c.editor
                .begin(Point { x: from, y: from }, Modifiers::default());
            c.editor.update(Point { x: to, y: to });
            c.editor.finish();
        }
        let ids = |c: &Capture| c.editor.objects().iter().map(|o| o.id).collect::<Vec<_>>();
        c.editor.select_only(1);
        let none = Modifiers::default();
        assert_eq!(c.key(&mut host, KEY_PAGE_UP, none), KeyOutcome::Handled);
        assert_eq!(ids(&c), vec![2, 1, 3]);
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        c.key(&mut host, KEY_PAGE_UP, shift);
        assert_eq!(ids(&c), vec![2, 3, 1]);
        c.key(&mut host, KEY_PAGE_DOWN, none);
        assert_eq!(ids(&c), vec![2, 1, 3]);
        c.key(&mut host, KEY_PAGE_DOWN, shift);
        assert_eq!(ids(&c), vec![1, 2, 3]);
    }
}
