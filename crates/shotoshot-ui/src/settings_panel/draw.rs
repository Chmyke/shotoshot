//! ROLE: Paints the Settings window from its `Layout`: navigation, rows, cards, controls, the
//! pointer preview and the open language list.
//! INVARIANTS: The accent marks only what is on or chosen (rule R1 of the 2026-10-28 boards).
use super::*;
use crate::icon;
use crate::pointer;
use shotoshot_core::pointer::PULSE_MS;

pub const BACKGROUND: [u8; 3] = [0x20, 0x20, 0x20];
const CARD_FILL: [u8; 3] = [0x2b, 0x2b, 0x2b];
const INSET: [u8; 3] = [0x26, 0x26, 0x26];
const SELECTED: [u8; 3] = [0x2d, 0x2d, 0x2d];
const FIELD: [u8; 3] = [0x1d, 0x1d, 0x1d];
const CHOSEN: [u8; 3] = [0x3d, 0x3d, 0x3d];
const CAP: [u8; 3] = [0x36, 0x36, 0x36];
const CAP_EDGE: [u8; 3] = [0x5e, 0x5e, 0x5e];
const BUTTON: [u8; 3] = [0x37, 0x37, 0x37];
const BUTTON_EDGE: [u8; 3] = [0x48, 0x48, 0x48];
const ICON_INK: [u8; 3] = [0xd6, 0xd6, 0xd6];
const TEXT: [u8; 3] = [0xf0, 0xf0, 0xf0];
const SECONDARY: [u8; 3] = [0xc6, 0xc6, 0xc6];
const MUTED: [u8; 3] = [0x9a, 0x9a, 0x9a];
const RULE: [u8; 3] = [0x49, 0x49, 0x49];
pub const ACCENT: [u8; 3] = [0x60, 0xcd, 0xff];
/// A shortcut another program holds.
const WARN: [u8; 3] = [0xf0, 0xa0, 0x4b];
/// A refused shortcut, as the shortcut window shows it.
pub const ERROR: [u8; 3] = [0xf8, 0x51, 0x49];
/// The row of a shortcut being changed: a blue tint under the accent outline.
pub const EDITING: [u8; 3] = [0x1d, 0x2a, 0x31];
/// The two halves of the preview: a dark editor and a light page.
const PREVIEW_DARK: [u8; 3] = [0x1b, 0x1e, 0x24];
const PREVIEW_LIGHT: [u8; 3] = [0xf3, 0xf4, 0xf6];
const RADIUS: f64 = 6.;
/// The language list and its lit row: the notification menu's own colours.
const LIST: [u8; 3] = [0x2b, 0x2b, 0x2b];
const LIST_HOVER: [u8; 3] = [0x41, 0x41, 0x41];

impl Panel {
    pub fn paint<C: Canvas>(&self, canvas: &mut C, scale: f64, now: u64) -> Result<(), C::Error> {
        let zones = &self.layout;
        let px = |r: Rect| Rect {
            min: r.min * scale,
            max: r.max * scale,
        };
        let u = |value: f64| value * scale;
        canvas.fill_rect(
            px(area(0., 0., zones.size.x, zones.size.y)),
            Ink::solid(BACKGROUND),
        )?;
        for (page, r) in &zones.nav {
            let r = px(*r);
            if *page == self.page {
                canvas.fill_round_rect(r, u(5.), Ink::solid(SELECTED))?;
                let middle = r.center().y;
                canvas.fill_round_rect(
                    Rect {
                        min: Point {
                            x: r.min.x,
                            y: middle - u(8.),
                        },
                        max: Point {
                            x: r.min.x + u(3.),
                            y: middle + u(8.),
                        },
                    },
                    u(1.5),
                    Ink::solid(ACCENT),
                )?;
            }
            icon::draw(
                canvas,
                self.page_icon(*page),
                Point {
                    x: r.min.x + u(NAV_TEXT),
                    y: r.center().y - u(NAV_ICON / 2.),
                },
                u(NAV_ICON / 20.),
                ICON_INK,
            )?;
            let text_area = Rect {
                min: Point {
                    x: r.min.x + u(2. * NAV_TEXT + NAV_ICON),
                    y: r.min.y,
                },
                max: r.max,
            };
            left_text(
                canvas,
                self.text(self.page_name(*page)),
                text_area,
                u(LABEL_SIZE),
                TextStyle::Body,
                TEXT,
            )?;
        }
        left_text(
            canvas,
            self.text(self.page_name(self.page)),
            px(zones.title),
            u(TITLE_SIZE),
            TextStyle::Title,
            TEXT,
        )?;
        for (key, r) in &zones.groups {
            let r = px(*r);
            let low = Rect {
                min: Point {
                    x: r.min.x,
                    y: r.center().y,
                },
                max: r.max,
            };
            left_text(
                canvas,
                self.text(*key),
                low,
                u(LABEL_SIZE),
                TextStyle::Strong,
                TEXT,
            )?;
        }
        for block in &zones.blocks {
            canvas.fill_round_rect(px(*block), u(RADIUS), Ink::solid(CARD_FILL))?;
        }
        for inset in &zones.insets {
            let r = px(*inset);
            canvas.fill_round_rect(r, u(RADIUS), Ink::solid(INSET))?;
            // Square at the top, where the card's header continues it.
            canvas.fill_rect(
                Rect {
                    min: r.min,
                    max: Point {
                        x: r.max.x,
                        y: r.min.y + u(RADIUS),
                    },
                },
                Ink::solid(INSET),
            )?;
        }
        for zone in &zones.zones {
            self.paint_zone(canvas, zone, scale)?;
        }
        // The other rows step back while one is being changed.
        if let Some(edit) = &self.editing {
            for zone in &zones.zones {
                if matches!(zone.item, Item::Shortcut(row) if row != edit.row) {
                    canvas.fill_round_rect(
                        px(zone.row),
                        u(RADIUS),
                        Ink::with_alpha(BACKGROUND, 0.6),
                    )?;
                }
            }
        }
        if self.page == Page::Pointer && self.platform.effects() {
            self.paint_preview(canvas, scale, now)?;
        }
        if self.keyboard && self.language_list.is_none() {
            let focused = match self.focus {
                Item::Nav(page) => zones.nav.iter().find(|(p, _)| *p == page).map(|(_, r)| *r),
                item => zones.zone(item).map(|zone| zone.row),
            };
            if let Some(r) = focused {
                canvas.stroke_round_rect(px(r), u(RADIUS), Ink::solid(ACCENT), u(1.5))?;
            }
        }
        self.paint_language_list(canvas, scale)
    }

    /// The open language list over the page, drawn like the notification menu: the language
    /// shown ticked, the lit row on a lighter band.
    fn paint_language_list<C: Canvas>(&self, canvas: &mut C, scale: f64) -> Result<(), C::Error> {
        let Some((frame, rows)) = self.language_list_rects() else {
            return Ok(());
        };
        let u = |value: f64| value * scale;
        let px = |r: Rect| Rect {
            min: r.min * scale,
            max: r.max * scale,
        };
        canvas.fill_round_rect(px(frame), u(RADIUS), Ink::solid(LIST))?;
        canvas.stroke_round_rect(
            px(frame).expanded(-u(0.5)),
            u(RADIUS),
            Ink::solid(RULE),
            u(1.),
        )?;
        for ((index, language), row) in Language::ALL.iter().enumerate().zip(rows) {
            let r = px(row);
            if self.language_list == Some(index) {
                canvas.fill_round_rect(
                    Rect {
                        min: r.min + Point { x: u(4.), y: u(1.) },
                        max: r.max - Point { x: u(4.), y: u(1.) },
                    },
                    u(4.),
                    Ink::solid(LIST_HOVER),
                )?;
            }
            if *language == self.language {
                icon::draw(
                    canvas,
                    Icon::Check,
                    Point {
                        x: r.min.x + u(12.),
                        y: r.center().y - u(8.),
                    },
                    u(0.8),
                    TEXT,
                )?;
            }
            left_text(
                canvas,
                language.native_name(),
                Rect {
                    min: Point {
                        x: r.min.x + u(LIST_TICK),
                        y: r.min.y,
                    },
                    max: r.max,
                },
                u(LABEL_SIZE),
                TextStyle::Body,
                TEXT,
            )?;
        }
        Ok(())
    }

    fn paint_zone<C: Canvas>(
        &self,
        canvas: &mut C,
        zone: &Zone,
        scale: f64,
    ) -> Result<(), C::Error> {
        let u = |value: f64| value * scale;
        let px = |r: Rect| Rect {
            min: r.min * scale,
            max: r.max * scale,
        };
        let row = px(zone.row);
        let control = px(zone.control);
        let label_area = Rect {
            min: Point {
                x: row.min.x + u(zone.item.label_left()),
                y: row.min.y,
            },
            max: Point {
                x: control.min.x,
                y: row.max.y,
            },
        };
        let label = self.label(zone.item);
        if let Item::Shortcut(row_item) = zone.item
            && let Some(edit) = self.editing.as_ref().filter(|edit| edit.row == row_item)
        {
            return self.paint_editing(canvas, zone, edit, &label, scale);
        }
        // As in the menu, the eye of Show board is struck through while the board is hidden.
        let glyph = match zone.item.icon() {
            Icon::Eye if !self.is_shown(Shown::Board) => Icon::EyeOff,
            glyph => glyph,
        };
        if glyph != Icon::None {
            icon::draw(
                canvas,
                glyph,
                Point {
                    x: row.min.x + u(ROW_PAD),
                    y: row.center().y - u(ICON / 2.),
                },
                scale,
                ICON_INK,
            )?;
        }
        match zone.item {
            Item::Reset => {
                return left_text(canvas, &label, row, u(LABEL_SIZE), TextStyle::Body, ACCENT);
            }
            Item::Card(card) => {
                two_lines(
                    canvas,
                    (&label, LABEL_SIZE, TEXT),
                    (&self.summary(card), NOTE_SIZE, MUTED),
                    label_area,
                    scale,
                )?;
            }
            Item::Shortcut(row_item)
                if self.before.as_ref().is_some_and(|(r, _)| *r == row_item) =>
            {
                let before = self.before.as_ref().map_or(&[][..], |(_, keys)| &keys[..]);
                let note = Text::with_in(
                    self.language,
                    Key::SettingsEditSaved,
                    &[("keys", &before.join("+"))],
                )
                .to_string();
                let undo = self.undo_button(row_item).map_or(control, px);
                two_lines(
                    canvas,
                    (&label, LABEL_SIZE, TEXT),
                    (&note, NOTE_SIZE, ACCENT),
                    Rect {
                        min: label_area.min,
                        max: Point {
                            x: undo.min.x - u(8.),
                            y: label_area.max.y,
                        },
                    },
                    scale,
                )?;
                square_button(canvas, undo, scale)?;
                restore_glyph(canvas, undo.center(), SECONDARY, scale)?;
            }
            Item::Shortcut(row_item) if self.values.shortcuts[row_item.index()].in_use => {
                two_lines(
                    canvas,
                    (&label, LABEL_SIZE, TEXT),
                    (self.text(Key::SettingsInUse), NOTE_SIZE, WARN),
                    label_area,
                    scale,
                )?;
            }
            Item::Updates => {
                // A newer version is what is new here; a failed check warns, as a held shortcut.
                let ink = match self.update {
                    UpdateState::Available(_) => ACCENT,
                    UpdateState::Failed => WARN,
                    _ => SECONDARY,
                };
                two_lines(
                    canvas,
                    (&label, LABEL_SIZE, TEXT),
                    (&self.update_note(), NOTE_SIZE, ink),
                    label_area,
                    scale,
                )?;
            }
            item if item.note().is_some() => {
                let note = item.note().map_or("", |key| self.text(key));
                two_lines(
                    canvas,
                    (&label, LABEL_SIZE, TEXT),
                    (note, NOTE_SIZE, SECONDARY),
                    label_area,
                    scale,
                )?;
            }
            Item::Field(_) => {
                left_text(
                    canvas,
                    &label,
                    label_area,
                    u(LABEL_SIZE),
                    TextStyle::Body,
                    SECONDARY,
                )?;
            }
            _ => left_text(
                canvas,
                &label,
                label_area,
                u(LABEL_SIZE),
                TextStyle::Body,
                TEXT,
            )?,
        }
        match zone.item {
            Item::Startup => switch(canvas, control, self.values.startup, scale),
            Item::Live => switch(canvas, control, self.values.live, scale),
            Item::MiniToolbar => switch(canvas, control, self.values.mini_toolbar, scale),
            Item::ObsMirror => switch(canvas, control, self.values.obs_mirror, scale),
            Item::Shortcut(row_item) => self.paint_keys(canvas, row_item, control, scale),
            Item::InputScale | Item::InterfaceScale | Item::Duration => {
                self.paint_segments(canvas, zone.item, control, scale)
            }
            Item::MoveInput => switch(canvas, control, self.values.moving_input, scale),
            Item::Shown(shown) => switch(canvas, control, self.is_shown(shown), scale),
            Item::Language => {
                canvas.fill_round_rect(control, u(4.), Ink::solid(BUTTON))?;
                canvas.stroke_round_rect(
                    control.expanded(-u(0.5)),
                    u(4.),
                    Ink::solid(BUTTON_EDGE),
                    u(1.),
                )?;
                left_text(
                    canvas,
                    self.language_name(),
                    Rect {
                        min: Point {
                            x: control.min.x + u(SEGMENT_PAD),
                            y: control.min.y,
                        },
                        max: control.max,
                    },
                    u(LABEL_SIZE),
                    TextStyle::Body,
                    TEXT,
                )?;
                chevron_vertical(
                    canvas,
                    Point {
                        x: control.max.x - u(SEGMENT_PAD / 2. + CHEVRON / 2.),
                        y: control.center().y,
                    },
                    self.language_list.is_some(),
                    scale,
                )
            }
            Item::Card(card) => {
                chevron_vertical(
                    canvas,
                    Point {
                        x: control.min.x + u(CHEVRON / 2.),
                        y: control.center().y,
                    },
                    self.open == Some(card),
                    scale,
                )?;
                if !self.platform.effects() {
                    return Ok(());
                }
                switch(canvas, control, self.card_on(card), scale)
            }
            Item::Updates => {
                // The Add button's look; its text dims while the check runs.
                let middle = control.center().y;
                let button = Rect {
                    min: Point {
                        x: control.min.x,
                        y: middle - u(BUTTON_HEIGHT / 2.),
                    },
                    max: Point {
                        x: control.max.x,
                        y: middle + u(BUTTON_HEIGHT / 2.),
                    },
                };
                canvas.fill_round_rect(button, u(5.), Ink::solid(BUTTON))?;
                canvas.stroke_round_rect(
                    button.expanded(-u(0.5)),
                    u(5.),
                    Ink::solid(BUTTON_EDGE),
                    u(1.),
                )?;
                let ink = if self.update == UpdateState::Checking {
                    MUTED
                } else {
                    TEXT
                };
                centered(
                    canvas,
                    self.update_button(),
                    button,
                    u(LABEL_SIZE),
                    TextStyle::Body,
                    ink,
                )
            }
            Item::Field(field) => self.paint_field(canvas, field, control, scale),
            Item::Nav(_) | Item::Reset => Ok(()),
        }
    }

    /// A shortcut row being changed: tinted and outlined, its keys replaced by a dashed box that
    /// waits for them, then the default and cancel buttons, all within the row's own height.
    fn paint_editing<C: Canvas>(
        &self,
        canvas: &mut C,
        zone: &Zone,
        edit: &RowEdit,
        label: &str,
        scale: f64,
    ) -> Result<(), C::Error> {
        let u = |value: f64| value * scale;
        let px = |r: Rect| Rect {
            min: r.min * scale,
            max: r.max * scale,
        };
        let row = px(zone.row);
        let refused = !edit.error.is_empty();
        let edge = if refused { ERROR } else { ACCENT };
        canvas.fill_round_rect(row, u(RADIUS), Ink::solid(EDITING))?;
        canvas.stroke_round_rect(row.expanded(-u(0.75)), u(RADIUS), Ink::solid(edge), u(1.5))?;
        icon::draw(
            canvas,
            zone.item.icon(),
            Point {
                x: row.min.x + u(ROW_PAD),
                y: row.center().y - u(ICON / 2.),
            },
            scale,
            ICON_INK,
        )?;
        let Some([slot, default, cancel]) = self.edit_parts(edit.row).map(|parts| parts.map(px))
        else {
            return Ok(());
        };
        let note = if refused {
            edit.error.as_str()
        } else if edit.held.is_empty() {
            self.text(Key::SettingsEditPress)
        } else {
            self.text(Key::SettingsEditMore)
        };
        two_lines(
            canvas,
            (label, LABEL_SIZE, TEXT),
            (note, NOTE_SIZE, if refused { ERROR } else { SECONDARY }),
            Rect {
                min: Point {
                    x: row.min.x + u(zone.item.label_left()),
                    y: row.min.y,
                },
                max: Point {
                    x: slot.min.x - u(8.),
                    y: row.max.y,
                },
            },
            scale,
        )?;
        waiting_keys(
            canvas,
            [slot, default, cancel],
            &edit.held,
            None,
            edge,
            scale,
        )
    }

    fn paint_keys<C: Canvas>(
        &self,
        canvas: &mut C,
        row: ShortcutRow,
        r: Rect,
        scale: f64,
    ) -> Result<(), C::Error> {
        let u = |value: f64| value * scale;
        let keys = &self.values.shortcuts[row.index()];
        let clear = row.pointer_index().is_some() && !keys.caps.is_empty();
        let right = if row.pointer_index().is_some() {
            r.max.x - u(CLEAR)
        } else {
            r.max.x
        };
        if keys.caps.is_empty() {
            // A plain button: the accent marks only what is on (rule R1).
            let middle = r.center().y;
            let button = Rect {
                min: Point {
                    x: right - u(self.add_width()),
                    y: middle - u(BUTTON_HEIGHT / 2.),
                },
                max: Point {
                    x: right,
                    y: middle + u(BUTTON_HEIGHT / 2.),
                },
            };
            canvas.fill_round_rect(button, u(5.), Ink::solid(BUTTON))?;
            canvas.stroke_round_rect(
                button.expanded(-u(0.5)),
                u(5.),
                Ink::solid(BUTTON_EDGE),
                u(1.),
            )?;
            return centered(
                canvas,
                self.text(Key::SettingsAdd),
                button,
                u(LABEL_SIZE),
                TextStyle::Body,
                TEXT,
            );
        }
        keycaps(
            canvas,
            &keys.caps,
            right,
            r.center().y,
            11.,
            scale,
            keys.in_use,
        )?;
        if clear {
            let c = Point {
                x: r.max.x - u(CLEAR / 2.) + u(2.),
                y: r.center().y,
            };
            let arm = u(4.);
            for (a, b) in [
                (Point { x: -arm, y: -arm }, Point { x: arm, y: arm }),
                (Point { x: -arm, y: arm }, Point { x: arm, y: -arm }),
            ] {
                canvas.line(c + a, c + b, Ink::solid(MUTED), u(1.5))?;
            }
        }
        Ok(())
    }

    fn paint_segments<C: Canvas>(
        &self,
        canvas: &mut C,
        item: Item,
        r: Rect,
        scale: f64,
    ) -> Result<(), C::Error> {
        let u = |value: f64| value * scale;
        canvas.fill_round_rect(r, u(RADIUS), Ink::solid(FIELD))?;
        canvas.stroke_round_rect(r.expanded(-u(0.5)), u(RADIUS), Ink::solid(RULE), u(1.))?;
        let current = self.segment(item);
        let mut x = r.min.x + u(2.);
        for (index, (name, width)) in self
            .segment_names(item)
            .iter()
            .zip(self.segment_widths(item))
            .enumerate()
        {
            let cell = Rect {
                min: Point {
                    x,
                    y: r.min.y + u(2.),
                },
                max: Point {
                    x: x + u(width),
                    y: r.max.y - u(2.),
                },
            };
            let chosen = current == Some(index);
            if chosen {
                canvas.fill_round_rect(cell, u(4.), Ink::solid(CHOSEN))?;
                canvas.line(
                    Point {
                        x: cell.min.x + u(8.),
                        y: cell.max.y - u(1.),
                    },
                    Point {
                        x: cell.max.x - u(8.),
                        y: cell.max.y - u(1.),
                    },
                    Ink::solid(ACCENT),
                    u(2.),
                )?;
            }
            centered(
                canvas,
                name,
                cell,
                u(SMALL_SIZE),
                TextStyle::Body,
                if chosen { TEXT } else { SECONDARY },
            )?;
            x += u(width);
        }
        Ok(())
    }

    fn paint_field<C: Canvas>(
        &self,
        canvas: &mut C,
        field: Field,
        r: Rect,
        scale: f64,
    ) -> Result<(), C::Error> {
        let u = |value: f64| value * scale;
        match field.control() {
            Control::Segments => self.paint_segments(canvas, Item::Field(field), r, scale),
            Control::Slider => {
                let ((low, high), _) = field.range();
                let value = self.number(field);
                let fraction = match self.drag {
                    Some((dragged, fraction)) if dragged == field => fraction,
                    _ => (value - low) as f64 / (high - low).max(1) as f64,
                };
                let left = r.min.x + u(8.);
                let right = r.max.x - u(8.);
                let knob = left + (right - left) * fraction;
                let middle = r.center().y;
                canvas.line(
                    Point { x: left, y: middle },
                    Point {
                        x: right,
                        y: middle,
                    },
                    Ink::solid(RULE),
                    u(4.),
                )?;
                canvas.line(
                    Point { x: left, y: middle },
                    Point { x: knob, y: middle },
                    Ink::solid(ACCENT),
                    u(4.),
                )?;
                canvas.fill_ellipse(
                    Point { x: knob, y: middle },
                    Point { x: u(8.), y: u(8.) },
                    Ink::solid(CHOSEN),
                )?;
                canvas.fill_ellipse(
                    Point { x: knob, y: middle },
                    Point { x: u(5.), y: u(5.) },
                    Ink::solid(TEXT),
                )
            }
            Control::Colors => {
                let current = self.color(field);
                for (index, rgb) in COLORS.iter().enumerate() {
                    let center = swatch_center(r, index, scale);
                    canvas.fill_ellipse(
                        center,
                        Point {
                            x: u(SWATCH),
                            y: u(SWATCH),
                        },
                        Ink::solid(*rgb),
                    )?;
                    if *rgb == current {
                        canvas.stroke_ellipse(
                            center,
                            Point {
                                x: u(SWATCH + 3.),
                                y: u(SWATCH + 3.),
                            },
                            Ink::solid(TEXT),
                            u(1.5),
                        )?;
                    }
                }
                Ok(())
            }
            Control::Switch => switch(canvas, r, self.switch(field), scale),
        }
    }

    fn paint_preview<C: Canvas>(
        &self,
        canvas: &mut C,
        scale: f64,
        now: u64,
    ) -> Result<(), C::Error> {
        let effect_scale = scale * PREVIEW_SCALE;
        let pulse = now.saturating_sub(self.last_click);
        let halo = pointer::HaloState {
            color: self.halo_color,
            pressed: pulse < 150,
            pulse: (pulse < PULSE_MS).then(|| pulse as f64 / PULSE_MS as f64),
        };
        let r = Rect {
            min: self.layout.preview.min * scale,
            max: self.layout.preview.max * scale,
        };
        // One page, dark on the left and light on the right: the effects cross both.
        canvas.fill_round_rect(r, scale * RADIUS, Ink::solid(PREVIEW_LIGHT))?;
        let half = Rect {
            min: r.min,
            max: Point {
                x: r.center().x,
                y: r.max.y,
            },
        };
        canvas.fill_round_rect(half, scale * RADIUS, Ink::solid(PREVIEW_DARK))?;
        canvas.fill_rect(
            Rect {
                min: Point {
                    x: half.max.x - scale * RADIUS,
                    y: half.min.y,
                },
                max: half.max,
            },
            Ink::solid(PREVIEW_DARK),
        )?;
        // Lines of "text" on the page, so that the spotlight and the trail have something to
        // cover.
        let middle = r.center().x;
        for (left, right, ink) in [
            (r.min.x, middle, Ink::with_alpha([0x8a, 0x94, 0xa6], 0.5)),
            (middle, r.max.x, Ink::with_alpha([0x6b, 0x72, 0x80], 0.35)),
        ] {
            let mut y = r.min.y + scale * 22.;
            let mut line = 0;
            while y < r.max.y - scale * 14. {
                let length = [0.78, 0.55, 0.9, 0.66, 0.42][line % 5];
                let from = left + scale * 14.;
                let to = from + (right - left - scale * 28.) * length;
                canvas.line(Point { x: from, y }, Point { x: to, y }, ink, scale * 4.)?;
                y += scale * 18.;
                line += 1;
            }
        }
        // Preview positions are offsets from the middle, in logical pixels.
        let center = r.center();
        let to_canvas = |p: Point| center + p * effect_scale;
        if !self.halo_on {
            return Ok(());
        }
        if let Some(at) = self.preview.shown() {
            pointer::spotlight(canvas, r, to_canvas(at), &self.settings, effect_scale)?;
        }
        let placed = self.preview.mapped(to_canvas);
        pointer::paint(
            canvas,
            Point { x: 0., y: 0. },
            &placed,
            &self.settings,
            halo,
            effect_scale,
            now,
        )
    }
}

/// The logical width of a row of keycaps whose texts measure `widths` at `SMALL_SIZE`.
pub fn keycaps_width(widths: impl IntoIterator<Item = f64>) -> f64 {
    let mut total = 0.;
    let mut count = 0;
    for width in widths {
        total += width.max(10.) + 2. * CAP_PAD;
        count += 1;
    }
    total + CAP_GAP * (count.max(1) - 1) as f64
}
/// Draws `caps` as keycaps ending at `right` and centred on `middle`, in device pixels, each
/// `half_height` logical pixels above and below it; `in_use` when another program holds them.
pub fn keycaps<C: Canvas>(
    canvas: &mut C,
    caps: &[String],
    right: f64,
    middle: f64,
    half_height: f64,
    scale: f64,
    in_use: bool,
) -> Result<(), C::Error> {
    let u = |value: f64| value * scale;
    let ink = if in_use { WARN } else { CAP_EDGE };
    let mut widths = Vec::with_capacity(caps.len());
    for cap in caps {
        let text = canvas
            .measure_styled_text(cap, u(SMALL_SIZE), TextStyle::Body)?
            .x;
        widths.push(text.max(u(10.)) + u(2. * CAP_PAD));
    }
    let total = widths.iter().sum::<f64>() + u(CAP_GAP) * (widths.len().max(1) - 1) as f64;
    let mut x = right - total;
    for (cap, width) in caps.iter().zip(widths) {
        let key = Rect {
            min: Point {
                x,
                y: middle - u(half_height),
            },
            max: Point {
                x: x + width,
                y: middle + u(half_height),
            },
        };
        canvas.fill_round_rect(key, u(4.), Ink::solid(CAP))?;
        canvas.stroke_round_rect(key.expanded(-u(0.5)), u(4.), Ink::solid(ink), u(1.))?;
        // The thicker bottom edge of a keycap.
        canvas.line(
            Point {
                x: key.min.x + u(3.),
                y: key.max.y - u(0.5),
            },
            Point {
                x: key.max.x - u(3.),
                y: key.max.y - u(0.5),
            },
            Ink::solid(ink),
            u(1.5),
        )?;
        centered(
            canvas,
            cap,
            key,
            u(SMALL_SIZE),
            TextStyle::Body,
            if in_use { WARN } else { TEXT },
        )?;
        x += width + u(CAP_GAP);
    }
    Ok(())
}
/// The right of a listening shortcut row: the dashed box waiting for keys, with the modifiers
/// `held` so far and a caret, then the default and cancel buttons, in device pixels.
/// `placeholder` fills the empty box where a row has no room for a second line (the menu).
pub fn waiting_keys<C: Canvas>(
    canvas: &mut C,
    [slot, default, cancel]: [Rect; 3],
    held: &[String],
    placeholder: Option<&str>,
    edge: [u8; 3],
    scale: f64,
) -> Result<(), C::Error> {
    let u = |value: f64| value * scale;
    dashed_round_rect(canvas, slot, edge, scale)?;
    // The keys held so far, then the caret where the next one lands.
    let mut caret = slot.center().x;
    if !held.is_empty() {
        let mut widths = Vec::with_capacity(held.len());
        for cap in held {
            widths.push(
                canvas
                    .measure_styled_text(cap, u(SMALL_SIZE), TextStyle::Body)?
                    .x
                    / scale,
            );
        }
        let right = slot.center().x + u(keycaps_width(widths) / 2.);
        let half_height = (slot.max.y - slot.min.y) / scale / 2. - 3.;
        keycaps(
            canvas,
            held,
            right,
            slot.center().y,
            half_height,
            scale,
            false,
        )?;
        caret = right + u(6.);
    } else if let Some(text) = placeholder {
        let extent = canvas
            .measure_styled_text(text, u(SMALL_SIZE), TextStyle::Body)?
            .x;
        let left = slot.center().x - (extent + u(6.)) / 2.;
        let box_ = Rect {
            min: Point {
                x: left,
                y: slot.min.y,
            },
            max: Point {
                x: left + extent,
                y: slot.max.y,
            },
        };
        centered(canvas, text, box_, u(SMALL_SIZE), TextStyle::Body, MUTED)?;
        caret = box_.max.x + u(6.);
    }
    canvas.line(
        Point {
            x: caret,
            y: slot.center().y - u(7.),
        },
        Point {
            x: caret,
            y: slot.center().y + u(7.),
        },
        Ink::solid(edge),
        u(1.5),
    )?;
    square_button(canvas, default, scale)?;
    restore_glyph(canvas, default.center(), SECONDARY, scale)?;
    let c = cancel.center();
    let arm = u(4.);
    for (a, b) in [
        (Point { x: -arm, y: -arm }, Point { x: arm, y: arm }),
        (Point { x: -arm, y: arm }, Point { x: arm, y: -arm }),
    ] {
        canvas.line(c + a, c + b, Ink::solid(SECONDARY), u(1.6))?;
    }
    Ok(())
}
/// A small square button of a shortcut row.
pub fn square_button<C: Canvas>(canvas: &mut C, r: Rect, scale: f64) -> Result<(), C::Error> {
    canvas.fill_round_rect(r, scale * 5., Ink::solid(BUTTON))?;
    canvas.stroke_round_rect(
        r.expanded(-scale * 0.5),
        scale * 5.,
        Ink::solid(BUTTON_EDGE),
        scale,
    )
}
/// The arrow that turns back: the default keys, or the keys from before.
pub fn restore_glyph<C: Canvas>(
    canvas: &mut C,
    c: Point,
    rgb: [u8; 3],
    scale: f64,
) -> Result<(), C::Error> {
    let radius = scale * 5.;
    // Most of a circle, open at the top left, where its arrowhead sits.
    let arc: Vec<Point> = (0..=20)
        .map(|i| {
            let angle = (-150. + 270. * i as f64 / 20.).to_radians();
            Point {
                x: c.x + radius * angle.cos(),
                y: c.y + radius * angle.sin(),
            }
        })
        .collect();
    canvas.polyline(&arc, false, Ink::solid(rgb), scale * 1.6)?;
    let tip = arc[0];
    canvas.polyline(
        &[
            Point {
                x: tip.x,
                y: tip.y - scale * 4.,
            },
            tip,
            Point {
                x: tip.x + scale * 4.,
                y: tip.y,
            },
        ],
        false,
        Ink::solid(rgb),
        scale * 1.6,
    )
}
/// A rounded box drawn in dashes, where keys are awaited.
fn dashed_round_rect<C: Canvas>(
    canvas: &mut C,
    r: Rect,
    rgb: [u8; 3],
    scale: f64,
) -> Result<(), C::Error> {
    let dash = scale * 4.;
    let inset = scale * 5.;
    let ink = Ink::solid(rgb);
    let width = scale;
    let (top, bottom) = (r.min.y + width / 2., r.max.y - width / 2.);
    let (left, right) = (r.min.x + width / 2., r.max.x - width / 2.);
    let mut x = left + inset;
    while x < right - inset {
        let end = (x + dash).min(right - inset);
        canvas.line(Point { x, y: top }, Point { x: end, y: top }, ink, width)?;
        canvas.line(
            Point { x, y: bottom },
            Point { x: end, y: bottom },
            ink,
            width,
        )?;
        x += 2. * dash;
    }
    let mut y = top + inset;
    while y < bottom - inset {
        let end = (y + dash).min(bottom - inset);
        canvas.line(Point { x: left, y }, Point { x: left, y: end }, ink, width)?;
        canvas.line(
            Point { x: right, y },
            Point { x: right, y: end },
            ink,
            width,
        )?;
        y += 2. * dash;
    }
    Ok(())
}
fn switch<C: Canvas>(canvas: &mut C, r: Rect, on: bool, scale: f64) -> Result<(), C::Error> {
    let u = |value: f64| value * scale;
    let middle = r.center().y;
    let track = Rect {
        min: Point {
            x: r.max.x - u(SWITCH.x),
            y: middle - u(SWITCH.y / 2.),
        },
        max: Point {
            x: r.max.x,
            y: middle + u(SWITCH.y / 2.),
        },
    };
    if on {
        canvas.fill_round_rect(track, u(SWITCH.y / 2.), Ink::solid(ACCENT))?;
        canvas.fill_ellipse(
            Point {
                x: track.max.x - u(SWITCH.y / 2.),
                y: middle,
            },
            Point { x: u(5.), y: u(5.) },
            Ink::solid(BACKGROUND),
        )
    } else {
        canvas.stroke_round_rect(
            track.expanded(-u(0.5)),
            u(SWITCH.y / 2. - 0.5),
            Ink::solid(MUTED),
            u(1.),
        )?;
        canvas.fill_ellipse(
            Point {
                x: track.min.x + u(SWITCH.y / 2.),
                y: middle,
            },
            Point {
                x: u(4.5),
                y: u(4.5),
            },
            Ink::solid(SECONDARY),
        )
    }
}
/// A small arrow pointing down: a card to open.
fn chevron<C: Canvas>(canvas: &mut C, at: Point, scale: f64) -> Result<(), C::Error> {
    let arm = 4. * scale;
    let points = [
        at + Point {
            x: -arm,
            y: -arm / 2.,
        },
        at + Point { x: 0., y: arm / 2. },
        at + Point {
            x: arm,
            y: -arm / 2.,
        },
    ];
    canvas.polyline(&points, false, Ink::solid(SECONDARY), 1.5 * scale)
}
/// The arrow of a card: up when it is open, down when it is folded.
fn chevron_vertical<C: Canvas>(
    canvas: &mut C,
    at: Point,
    up: bool,
    scale: f64,
) -> Result<(), C::Error> {
    if !up {
        return chevron(canvas, at, scale);
    }
    let arm = 4. * scale;
    canvas.polyline(
        &[
            at + Point {
                x: -arm,
                y: arm / 2.,
            },
            at + Point {
                x: 0.,
                y: -arm / 2.,
            },
            at + Point {
                x: arm,
                y: arm / 2.,
            },
        ],
        false,
        Ink::solid(SECONDARY),
        1.5 * scale,
    )
}
/// A text line vertically centred in `r`, starting at its left edge.
fn left_text<C: Canvas>(
    canvas: &mut C,
    text: &str,
    r: Rect,
    size: f64,
    style: TextStyle,
    rgb: [u8; 3],
) -> Result<(), C::Error> {
    let extent = canvas.measure_styled_text(text, size, style)?;
    let top = r.center().y - extent.y / 2.;
    canvas.styled_text(
        text,
        Rect {
            min: Point { x: r.min.x, y: top },
            // Measuring and drawing round differently: never wrap or clip the last glyph.
            max: Point {
                x: r.min.x + extent.x + size,
                y: top + extent.y * 2.,
            },
        },
        size,
        Ink::solid(rgb),
        style,
    )
}
/// A name with a smaller explanation under it, both centred in `r` together.
fn two_lines<C: Canvas>(
    canvas: &mut C,
    (first, first_size, first_ink): (&str, f64, [u8; 3]),
    (second, second_size, second_ink): (&str, f64, [u8; 3]),
    r: Rect,
    scale: f64,
) -> Result<(), C::Error> {
    let a = canvas.measure_styled_text(first, first_size * scale, TextStyle::Body)?;
    let b = canvas.measure_styled_text(second, second_size * scale, TextStyle::Caption)?;
    let top = r.center().y - (a.y + b.y) / 2.;
    let line = |y: f64, extent: Point| Rect {
        min: Point { x: r.min.x, y },
        max: Point {
            x: r.min.x,
            y: y + extent.y,
        },
    };
    let first_area = line(top, a);
    left_text(
        canvas,
        first,
        Rect {
            max: Point {
                x: first_area.max.x,
                y: first_area.max.y,
            },
            ..first_area
        },
        first_size * scale,
        TextStyle::Body,
        first_ink,
    )?;
    left_text(
        canvas,
        second,
        line(top + a.y, b),
        second_size * scale,
        TextStyle::Caption,
        second_ink,
    )
}
fn centered<C: Canvas>(
    canvas: &mut C,
    text: &str,
    r: Rect,
    size: f64,
    style: TextStyle,
    rgb: [u8; 3],
) -> Result<(), C::Error> {
    let extent = canvas.measure_styled_text(text, size, style)?;
    let min = r.center() - extent * 0.5;
    canvas.styled_text(
        text,
        Rect {
            min,
            max: min + extent + Point { x: size, y: 0. },
        },
        size,
        Ink::solid(rgb),
        style,
    )
}

#[cfg(test)]
mod contrast_tests {
    use super::*;

    /// WCAG contrast ratio of two sRGB colours.
    fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
        let luminance = |rgb: [u8; 3]| {
            let channel = |c: u8| {
                let c = c as f64 / 255.;
                if c <= 0.03928 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(rgb[0]) + 0.7152 * channel(rgb[1]) + 0.0722 * channel(rgb[2])
        };
        let (light, dark) = {
            let (x, y) = (luminance(a), luminance(b));
            (x.max(y), x.min(y))
        };
        (light + 0.05) / (dark + 0.05)
    }

    #[test]
    fn every_text_reads_on_its_background() {
        // Labels, explanations, card summaries and warnings on rows; names on the window.
        for ink in [TEXT, SECONDARY, MUTED, WARN, ICON_INK] {
            for ground in [CARD_FILL, INSET] {
                let ratio = contrast(ink, ground);
                assert!(ratio >= 4.5, "{ink:?} on {ground:?}: {ratio:.2}");
            }
        }
        assert!(contrast(TEXT, BUTTON) >= 4.5);
        assert!(contrast(TEXT, BACKGROUND) >= 4.5);
        assert!(contrast(ACCENT, BACKGROUND) >= 4.5);
    }
}
