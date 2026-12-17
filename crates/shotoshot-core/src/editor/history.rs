use super::*;
use std::collections::{HashMap, HashSet};

/// The pile's objects by id; ids are unique within a pile.
fn by_id(objects: &[Object]) -> HashMap<u64, &Object> {
    objects.iter().map(|o| (o.id, o)).collect()
}

/// The pile's ids, bottom first.
fn ids(objects: &[Object]) -> Vec<u64> {
    objects.iter().map(|o| o.id).collect()
}

/// Size of a new text when nothing else is asked.
const TEXT_SIZE: f64 = 24.;

/// What `Editor::add_text` and `Editor::update_text` give a text. A field left `None` takes,
/// for a new text, the default (estimated extent, 24 px, the drawing colour, the automatic
/// ink, no panel); for an edit, the text's own.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextSpec {
    /// The measured extent; `None` estimates it from the characters.
    pub extent: Option<Point>,
    pub size: Option<f64>,
    pub color: Option<[u8; 3]>,
    /// The panel of a new text; an edit keeps the text's own.
    pub label: Option<Label>,
    /// A panel's text ink, `Some(None)` being the black or white that contrasts with it.
    pub ink: Option<Option<[u8; 3]>>,
    /// Letters in a colour of their own; spans that do not fit the text are dropped.
    pub colors: Option<Vec<ColorSpan>>,
}
impl TextSpec {
    /// A text of `extent`, as the host measured it.
    pub fn measured(extent: Point) -> Self {
        Self {
            extent: Some(extent),
            ..Self::default()
        }
    }
    pub fn size(self, size: f64) -> Self {
        Self {
            size: Some(size),
            ..self
        }
    }
    pub fn color(self, color: [u8; 3]) -> Self {
        Self {
            color: Some(color),
            ..self
        }
    }
    pub fn label(self, label: Option<Label>) -> Self {
        Self { label, ..self }
    }
    /// A panel's text ink; `None` is the automatic black or white.
    pub fn ink(self, ink: Option<[u8; 3]>) -> Self {
        Self {
            ink: Some(ink),
            ..self
        }
    }
    pub fn colors(self, colors: Vec<ColorSpan>) -> Self {
        Self {
            colors: Some(colors),
            ..self
        }
    }
}

/// `colors` when they fit `text`, else none: a text never carries spans past its letters.
fn fitting(colors: Vec<ColorSpan>, text: &str) -> Vec<ColorSpan> {
    if crate::letters::spans_valid(&colors, text.chars().count()) {
        colors
    } else {
        Vec::new()
    }
}

/// A text's extent from its characters, when the host did not measure it.
fn estimated_extent(text: &str, size: f64) -> Point {
    Point {
        x: text.lines().map(|l| l.chars().count()).max().unwrap_or(1) as f64 * size * 0.65,
        y: text.lines().count().max(1) as f64 * size * 1.4,
    }
}

impl Editor {
    pub(super) fn commit(&mut self, before: Vec<Object>) {
        if before == self.objects {
            return;
        }
        // PERF: History retains only changed objects, never full document snapshots or pixels.
        // Ids are looked up through a map so a step costs O(N), not O(N²), on large piles.
        let now = by_id(&self.objects);
        let then = by_id(&before);
        let removed = before
            .iter()
            .filter(|o| now.get(&o.id).copied() != Some(o))
            .cloned()
            .collect();
        let added = self
            .objects
            .iter()
            .filter(|o| then.get(&o.id).copied() != Some(o))
            .cloned()
            .collect();
        // Undo swaps objects in and out at the end of the pile: the order puts them back.
        self.undo.push(Change {
            before: removed,
            after: added,
            order: Some(Stacking {
                before: ids(&before),
                after: ids(&self.objects),
            }),
            background: None,
        });
        self.redo.clear();
    }
    /// One reversible step of its own; an unchanged background adds none.
    pub(super) fn set_background(&mut self, background: Vec<Paint>) {
        if background == self.background {
            return;
        }
        self.undo.push(Change {
            before: Vec::new(),
            after: Vec::new(),
            order: None,
            background: Some(Repaint {
                before: std::mem::replace(&mut self.background, background.clone()),
                after: background,
            }),
        });
        self.redo.clear();
    }
    /// Swaps `remove` for `add`, then puts the pile back in `order` (bottom first) when the
    /// step recorded one; a step that only changed objects leaves their places alone.
    pub(super) fn apply(&mut self, remove: &[Object], add: &[Object], order: Option<&[u64]>) {
        let remove: HashSet<u64> = remove.iter().map(|r| r.id).collect();
        self.objects.retain(|o| !remove.contains(&o.id));
        self.objects.extend_from_slice(add);
        if let Some(order) = order {
            let place: HashMap<u64, usize> =
                order.iter().enumerate().map(|(i, id)| (*id, i)).collect();
            self.objects.sort_by_key(|o| place.get(&o.id));
        }
        let present: HashSet<u64> = self.objects.iter().map(|o| o.id).collect();
        self.selected.retain(|id| present.contains(id));
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn undo(&mut self) {
        self.cancel();
        self.fresh = None;
        if let Some(c) = self.undo.pop() {
            self.apply(&c.after, &c.before, c.order.as_ref().map(|s| &s.before[..]));
            if let Some(repaint) = &c.background {
                self.background = repaint.before.clone();
            }
            self.redo.push(c);
        }
    }
    pub fn redo(&mut self) {
        self.cancel();
        self.fresh = None;
        if let Some(c) = self.redo.pop() {
            self.apply(&c.before, &c.after, c.order.as_ref().map(|s| &s.after[..]));
            if let Some(repaint) = &c.background {
                self.background = repaint.after.clone();
            }
            self.undo.push(c);
        }
    }
    pub fn nudge(&mut self, delta: Point) {
        if !delta.finite() {
            return;
        }
        self.cancel();
        let before = self.objects.clone();
        for o in &mut self.objects {
            if self.selected.contains(&o.id) {
                o.prepare_transform(&before, &self.selected);
                o.translate(delta);
            }
        }
        self.commit(before);
    }
    /// Every object and the background gone, as one reversible step; nothing when there is
    /// nothing to clear.
    pub fn clear(&mut self) {
        self.cancel();
        if self.objects.is_empty() && self.background.is_empty() {
            return;
        }
        let before = std::mem::take(&mut self.objects);
        self.selected.clear();
        let background = (!self.background.is_empty()).then(|| Repaint {
            before: std::mem::take(&mut self.background),
            after: Vec::new(),
        });
        self.undo.push(Change {
            order: Some(Stacking {
                before: ids(&before),
                after: Vec::new(),
            }),
            before,
            after: Vec::new(),
            background,
        });
        self.redo.clear();
    }
    pub fn delete_selection(&mut self) {
        let ids = std::mem::take(&mut self.selected);
        self.remove_objects(&ids);
    }
    /// Adds a text at `position`, as one step; its id, or `None` when refused (no words outside
    /// a panel, a position, extent or size out of range). See `TextSpec` for the defaults.
    pub fn add_text(&mut self, position: Point, text: String, spec: TextSpec) -> Option<u64> {
        let size = spec.size.unwrap_or(TEXT_SIZE);
        let extent = spec.extent.unwrap_or_else(|| estimated_extent(&text, size));
        let color = spec.color.unwrap_or(self.style.color);
        let (label, ink) = (spec.label, spec.ink.flatten());
        let colors = fitting(spec.colors.unwrap_or_default(), &text);
        // A box stays when validated empty (`kept_block`); a bare text needs words.
        if (text.trim().is_empty() && label.is_none())
            || !position.finite()
            || !extent.finite()
            || extent.x < 0.
            || extent.y < 0.
            || !size.is_finite()
            || !(8. ..=300.).contains(&size)
            || label
                .and_then(Label::wrap)
                .is_some_and(|w| !w.is_finite() || w <= 0.)
        {
            return None;
        }
        self.cancel();
        let before = self.objects.clone();
        self.next_id += 1;
        self.objects.push(Object {
            rotation: 0.,
            fill: Vec::new(),
            id: self.next_id,
            shape: Shape::Text {
                position,
                text,
                size,
                extent,
                label,
                ink: label.and(ink),
                colors,
            },
            style: Style {
                color,
                ..self.style
            },
        });
        self.commit(before);
        Some(self.next_id)
    }
    /// The edited text, with what `spec` gives (extent, size, colour, a panel's ink), as one
    /// step; what it leaves out stays the text's own. Nothing changes when a value left out
    /// cannot be read: no such object, or no size outside a text.
    pub fn update_text(&mut self, id: u64, text: String, spec: TextSpec) {
        let own = self.objects.iter().find(|o| o.id == id);
        let own_size = own.and_then(|o| match o.shape {
            Shape::Text { size, .. } => Some(size),
            _ => None,
        });
        let Some(new_size) = spec.size.or(own_size) else {
            return;
        };
        let Some(color) = spec.color.or(own.map(|o| o.style.color)) else {
            return;
        };
        let Some(ink) = spec.ink.or_else(|| {
            own.map(|o| match o.shape {
                Shape::Text { ink, .. } => ink,
                _ => None,
            })
        }) else {
            return;
        };
        let colors = spec.colors.or_else(|| {
            own.map(|o| match &o.shape {
                Shape::Text { colors, .. } => colors.clone(),
                _ => Vec::new(),
            })
        });
        let colors = fitting(colors.unwrap_or_default(), &text);
        let measured = spec
            .extent
            .unwrap_or_else(|| estimated_extent(&text, new_size));
        if !measured.finite()
            || measured.x < 0.
            || measured.y < 0.
            || !new_size.is_finite()
            || !(8. ..=300.).contains(&new_size)
        {
            return;
        }
        self.cancel();
        let before = self.objects.clone();
        if let Some(o) = self.objects.iter_mut().find(|o| o.id == id)
            && let Shape::Text {
                text: value,
                extent,
                size,
                label,
                ink: own,
                colors: own_colors,
                ..
            } = &mut o.shape
        {
            *value = text;
            *size = new_size;
            *extent = measured;
            *own = label.and(ink);
            *own_colors = colors;
            o.style.color = color;
        }
        self.commit(before);
    }
    /// Apply all measured font sizes as one reversible edit, or reject the entire batch.
    pub fn set_text_sizes(&mut self, sizes: &[(u64, f64, Point)]) -> bool {
        let objects = self.gesture.as_ref().map_or(&self.objects, |g| &g.before);
        if sizes.is_empty()
            || !sizes.iter().all(|&(id, size, extent)| {
                size.is_finite()
                    && (8. ..=300.).contains(&size)
                    && extent.finite()
                    && extent.x >= 0.
                    && extent.y >= 0.
                    && objects
                        .iter()
                        .any(|o| o.id == id && matches!(o.shape, Shape::Text { .. }))
            })
        {
            return false;
        }
        self.cancel();
        let before = self.objects.clone();
        for &(id, new_size, measured) in sizes {
            if let Some(o) = self.objects.iter_mut().find(|o| o.id == id)
                && let Shape::Text {
                    text,
                    size,
                    extent,
                    label,
                    ..
                } = &mut o.shape
            {
                // An empty box grows with its font, as its line would.
                let height = extent.y * new_size / *size;
                *extent = kept_block(text, *label, measured, new_size, height);
                *size = new_size;
            }
        }
        self.commit(before);
        true
    }
    pub fn set_text_size(&mut self, id: u64, size: f64, extent: Point) -> bool {
        self.set_text_sizes(&[(id, size, extent)])
    }
    /// The lines of text `id` laid out again at `extent` during a gesture that resized its
    /// label, so its panel follows before the gesture commits; nothing outside a gesture.
    pub fn reflow(&mut self, id: u64, measured: Point) {
        if self.gesture.is_none() || !measured.finite() || measured.x < 0. || measured.y < 0. {
            return;
        }
        if let Some(o) = self.objects.iter_mut().find(|o| o.id == id)
            && let Shape::Text {
                text,
                size,
                extent,
                label,
                ..
            } = &mut o.shape
        {
            *extent = kept_block(text, *label, measured, *size, extent.y);
        }
    }
    pub fn copy_selected(&self) -> Vec<Object> {
        self.objects
            .iter()
            .filter(|o| self.selected.contains(&o.id))
            .cloned()
            .map(|mut o| {
                o.prepare_transform(&self.objects, &self.selected);
                o
            })
            .collect()
    }
    pub fn paste_objects(&mut self, clipboard: &[Object], offset: Point) -> bool {
        if clipboard.is_empty() || !offset.finite() {
            return false;
        }
        self.cancel();
        let before = self.objects.clone();
        let remap: Vec<_> = clipboard
            .iter()
            .map(|o| {
                self.next_id += 1;
                (o.id, self.next_id)
            })
            .collect();
        let copied_ids: Vec<_> = remap.iter().map(|(old, _)| *old).collect();
        self.selected.clear();
        for (original, (_, id)) in clipboard.iter().zip(&remap) {
            let mut object = original.clone();
            object.prepare_transform(clipboard, &copied_ids);
            object.id = *id;
            // A wall left behind would spare the inside of a shape the copy does not hold.
            remap_walls(&mut object.fill, |wall| {
                Some(remap.iter().find(|(old, _)| *old == wall)?.1)
            });
            if let Shape::Arrow {
                start_attach,
                end_attach,
                ..
            } = &mut object.shape
            {
                for attachment in [start_attach, end_attach] {
                    *attachment = attachment.and_then(|mut a| {
                        a.target = remap.iter().find(|(old, _)| *old == a.target)?.1;
                        Some(a)
                    });
                }
            }
            object.translate(offset);
            self.selected.push(object.id);
            self.objects.push(object);
        }
        self.commit(before);
        true
    }
    /// The current style onto the shape being drawn or the selection; a blur, whose strength
    /// follows its zone, is left alone.
    pub fn apply_style(&mut self) {
        if self.drawing() {
            // Keep the drawing transaction open: all live style changes belong to
            // the same undo entry as the stroke, committed only on pointer release.
            if let Some(object) = self.objects.last_mut().filter(|o| !o.is_blur()) {
                object.style = self.style;
            }
            return;
        }
        self.cancel();
        let before = self.objects.clone();
        for o in &mut self.objects {
            if self.selected.contains(&o.id) && !o.is_blur() {
                o.style = self.style;
                if let Shape::Stroke { widths, .. } = &mut o.shape {
                    widths.fill(self.style.width);
                }
            }
        }
        self.commit(before);
    }
    fn drawing(&self) -> bool {
        self.gesture
            .as_ref()
            .is_some_and(|g| matches!(g.kind, GestureKind::Draw))
    }
    /// The current colour onto the shape being drawn or the selection; widths stay. A blur
    /// has no colour: it is left alone.
    pub fn apply_color(&mut self) {
        let color = self.style.color;
        if self.drawing() {
            if let Some(object) = self.objects.last_mut().filter(|o| !o.is_blur()) {
                object.style.color = color;
            }
            return;
        }
        self.cancel();
        let before = self.objects.clone();
        for o in &mut self.objects {
            if self.selected.contains(&o.id) && !o.is_blur() {
                o.style.color = color;
                // A plain text takes the colour whole; a panel keeps its letters' inks.
                if let Shape::Text {
                    label: None,
                    colors,
                    ..
                } = &mut o.shape
                {
                    colors.clear();
                }
            }
        }
        self.commit(before);
    }
    /// `ink` onto the text of every selected panel (`None`: the automatic black or white),
    /// as one undo step; plain texts and shapes are left alone. True when one changed.
    pub fn apply_ink(&mut self, ink: Option<[u8; 3]>) -> bool {
        if self.drawing() {
            return false;
        }
        self.cancel();
        let before = self.objects.clone();
        for o in &mut self.objects {
            if self.selected.contains(&o.id)
                && let Shape::Text {
                    label: Some(_),
                    ink: own,
                    colors,
                    ..
                } = &mut o.shape
            {
                *own = ink;
                colors.clear();
            }
        }
        let changed = before != self.objects;
        self.commit(before);
        changed
    }
    /// Each selected shape's own width through `step`, colours untouched, as one undo step;
    /// blurs, whose strength follows their zone, are left alone. Returns the first one's new
    /// width; None while drawing or with no stroke or shape selected.
    pub fn step_selected_widths(&mut self, step: impl Fn(f64) -> f64) -> Option<f64> {
        if self.drawing() || self.selected.is_empty() {
            return None;
        }
        self.cancel();
        let before = self.objects.clone();
        let mut first = None;
        for o in &mut self.objects {
            if self.selected.contains(&o.id) && !o.is_blur() {
                let width = step(o.style.width);
                o.style.width = width;
                if let Shape::Stroke { widths, .. } = &mut o.shape {
                    widths.fill(width);
                }
                first.get_or_insert(width);
            }
        }
        self.commit(before);
        first
    }
}
