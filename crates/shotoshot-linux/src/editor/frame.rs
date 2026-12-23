//! ROLE: What one frame of the Linux editor shows, drawn through any canvas: the renderer
//! paints it, a fingerprint sums it up, so a pointer move that changes nothing on screen
//! repaints nothing (as the Windows editor does, `shotoshot_ui::fingerprint`).
//! OWNER: `Editor::paint` and `Editor::fingerprint`, from the same `Scene`.
//! INVARIANTS: One drawing path for both, so the fingerprint cannot drift from the paint.
//! The capture's pixels are under it already (the backdrop, shaded or not).
use shotoshot_core::{Point, Rect};
use shotoshot_ui::{
    Canvas, Capture, DimensionFields, TextField, Tone, draw_notice, fingerprint::Fingerprint,
    notice_size, top_center,
};
use std::time::Instant;

/// Everything a frame shows over the capture's pixels.
pub(super) struct Scene<'a> {
    pub capture: &'a Capture,
    pub field: Option<&'a TextField>,
    pub dimensions: Option<&'a DimensionFields>,
    /// Why the last action failed, at the top.
    pub notice: Option<&'a str>,
    /// Whether the open field's caret is on (its blink).
    pub caret: bool,
    pub now: Instant,
    /// False when the host laid the shade itself (`shotoshot_raster::shade`).
    pub shade: bool,
}

impl Scene<'_> {
    pub fn draw<C: Canvas>(&self, canvas: &mut C) -> Result<(), C::Error> {
        let capture = self.capture;
        let field = self.field;
        capture.draw_underlay_unshaded(canvas)?;
        if self.shade {
            capture.draw_shade(canvas)?;
        }
        if capture.region.is_some() {
            let editing = field.and_then(|f| f.object);
            capture.draw_annotations(canvas, editing)?;
            if let Some(field) = field {
                field.draw(canvas, self.caret, capture.ui_scale())?;
            }
            capture.draw_frame(canvas, field.is_none())?;
            if !capture.selecting {
                let current = capture.toolbar_color(field.map(TextField::shown_color));
                let field_ink = field.map(TextField::shown_ink);
                capture.draw_toolbar(canvas, current, field_ink, self.now)?;
                let over_toolbar = capture.toolbar_contains(capture.pointer);
                let feedback = capture.picker.is_none()
                    && (field.is_none() || capture.eyedropper)
                    && (!over_toolbar || capture.eyedropper);
                if feedback && capture.eyedropper {
                    capture.draw_magnifier(canvas)?;
                } else if feedback {
                    if capture.width_ring_visible() {
                        capture.draw_width_ring(canvas)?;
                    }
                    capture.draw_wheel_hint(canvas)?;
                }
                if let Some(picker) = &capture.picker {
                    picker.draw(canvas)?;
                }
            }
            let fields = self.dimensions;
            capture.draw_dimensions(canvas, fields.is_some(), fields.and_then(|f| f.error))?;
            if let Some(fields) = fields {
                fields.draw(canvas, self.caret)?;
            }
            capture.draw_hover_hint(canvas, self.now, fields.is_some())?;
        }
        let screen = Rect {
            min: Point::default(),
            max: Point {
                x: capture.image.width as f64,
                y: capture.image.height as f64,
            },
        };
        capture.draw_selection_hint(canvas, screen)?;
        if let Some(message) = self.notice {
            let scale = capture.ui_scale();
            // The search under way is the only news here; everything else is a failure.
            let tone = if capture.searching {
                Tone::News
            } else {
                Tone::Failure
            };
            let size = notice_size(canvas, message, scale, tone)?;
            let bounds = top_center(screen, size, scale);
            draw_notice(canvas, bounds, message, scale, tone)?;
        }
        Ok(())
    }
    /// The fingerprint of this frame, measured through `measure`; `None` while part of it
    /// escapes the fingerprint: an open field (its caret blinks, its text moves) or a
    /// gesture editing the pile, which the fingerprint only summarises.
    pub fn fingerprint<C: Canvas>(&self, measure: &mut C) -> Result<Option<u64>, C::Error> {
        if self.field.is_some() || self.dimensions.is_some() || self.capture.editor.is_drawing() {
            return Ok(None);
        }
        let mut canvas = Fingerprint::new(measure);
        self.draw(&mut canvas)?;
        Ok(Some(canvas.finish()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shotoshot_core::{Modifiers, Tool};
    use shotoshot_raster::Raster;
    use shotoshot_ui::{Image, Monitor, toolbar::Action};
    use tiny_skia::Pixmap;

    /// A host for `Capture` calls that need one: no native field.
    struct Host;
    impl shotoshot_ui::Host for Host {
        type Error = std::convert::Infallible;
        fn capture_pointer(&mut self) {}
        fn release_pointer(&mut self) {}
        fn focus_text(&mut self) {}
        fn text_active(&self) -> bool {
            false
        }
        fn set_text_color(&mut self, _: [u8; 3]) {}
        fn set_text_ink(&mut self, _: Option<[u8; 3]>) {}
        fn cancel_text_drag(&mut self) -> bool {
            false
        }
        fn begin_text(&mut self, _: &mut Capture, _: Point) -> Result<(), Self::Error> {
            Ok(())
        }
        fn finish_text(&mut self, _: &mut Capture, _: bool) {}
        fn text_pointer_down(&mut self, _: Point) -> Result<bool, Self::Error> {
            Ok(false)
        }
        fn text_pointer_move(&mut self, _: Point) -> bool {
            false
        }
        fn text_pointer_up(&mut self) -> bool {
            false
        }
        fn text_size(&self) -> Option<f32> {
            None
        }
        fn set_text_size(&mut self, _: f32) -> Result<(), Self::Error> {
            Ok(())
        }
        fn set_text_label(&mut self, _: Point, _: Option<shotoshot_core::Label>, _: f64) {}
        fn measure_text(&mut self, text: &str, size: f64) -> Result<Point, Self::Error> {
            Ok(Point {
                x: text.len() as f64 * size * 0.5,
                y: size,
            })
        }
        fn measure_wrapped_text(
            &mut self,
            text: &str,
            size: f64,
            _: f64,
        ) -> Result<Point, Self::Error> {
            self.measure_text(text, size)
        }
        fn dimensions_active(&self) -> bool {
            false
        }
        fn begin_dimensions(&mut self, _: &mut Capture) -> Result<(), Self::Error> {
            Ok(())
        }
        fn finish_dimensions(&mut self, _: &mut Capture, _: bool) -> bool {
            true
        }
        fn dimension_pointer_down(
            &mut self,
            _: &mut Capture,
            _: Point,
        ) -> Result<bool, Self::Error> {
            Ok(false)
        }
        fn dimension_pointer_move(&mut self, _: Point) {}
        fn dimension_pointer_up(&mut self) -> bool {
            false
        }
        fn dimension_key(&mut self, _: &mut Capture, _: u32) -> bool {
            false
        }
    }

    fn capture() -> Capture {
        let mut c = Capture::new(Image::solid(800, 600, [40, 60, 80, 255]));
        c.monitors = vec![Monitor {
            bounds: Rect {
                min: Point::default(),
                max: Point { x: 800., y: 600. },
            },
            scale: 1.,
        }];
        c.region = Rect::new(Point { x: 100., y: 100. }, Point { x: 500., y: 400. });
        c.selecting = false;
        c.wheel_hint = false;
        c
    }
    fn scene(c: &Capture, now: Instant) -> Scene<'_> {
        Scene {
            capture: c,
            field: None,
            dimensions: None,
            notice: None,
            caret: false,
            now,
            shade: true,
        }
    }
    fn sum(raster: &mut Raster, target: &mut Pixmap, c: &Capture, now: Instant) -> Option<u64> {
        scene(c, now)
            .fingerprint(&mut raster.canvas(target))
            .unwrap()
    }

    #[test]
    fn the_same_state_gives_the_same_fingerprint_and_a_hover_changes_it() {
        let mut raster = Raster::new();
        let mut target = Pixmap::new(800, 600).unwrap();
        let mut c = capture();
        let m = Modifiers::default();
        let at = |x, y| Point { x, y };
        c.action(&mut Host, Action::Tool(Tool::Rectangle));
        c.pointer_down(&mut Host, at(150., 150.), m).unwrap();
        c.pointer_up(&mut Host, at(250., 250.), m);
        c.action(&mut Host, Action::Tool(Tool::Select));
        let now = Instant::now();
        c.pointer_move(&mut Host, at(400., 350.), m);
        let empty = sum(&mut raster, &mut target, &c, now);
        assert!(empty.is_some());
        assert_eq!(sum(&mut raster, &mut target, &c, now), empty, "same state");
        c.pointer_move(&mut Host, at(401., 352.), m);
        assert_eq!(
            sum(&mut raster, &mut target, &c, now),
            empty,
            "nothing under either point"
        );
        c.pointer_move(&mut Host, at(151., 200.), m);
        assert_ne!(
            sum(&mut raster, &mut target, &c, now),
            empty,
            "the rectangle under the pointer is framed"
        );
        c.pointer_move(&mut Host, at(400., 350.), m);
        assert_eq!(sum(&mut raster, &mut target, &c, now), empty);
        // A notice shown is part of the frame.
        let mut with_notice = scene(&c, now);
        with_notice.notice = Some("Disk full");
        let noticed = with_notice
            .fingerprint(&mut raster.canvas(&mut target))
            .unwrap();
        assert_ne!(noticed, empty);
        // Nothing is drawn into the target by a fingerprint.
        assert!(target.data().iter().all(|b| *b == 0));
    }

    #[test]
    fn the_fingerprint_follows_the_paint_shade_or_not() {
        let mut raster = Raster::new();
        let c = capture();
        let now = Instant::now();
        let mut target = Pixmap::new(800, 600).unwrap();
        let shaded = sum(&mut raster, &mut target, &c, now);
        let mut laid = scene(&c, now);
        laid.shade = false;
        let unshaded = laid.fingerprint(&mut raster.canvas(&mut target)).unwrap();
        assert_ne!(shaded, unshaded, "the shade is drawn by one, not the other");
        // Painting draws pixels where the fingerprint drew none.
        scene(&c, now)
            .draw(&mut raster.canvas(&mut target))
            .unwrap();
        assert!(target.data().iter().any(|b| *b != 0));
    }
}
