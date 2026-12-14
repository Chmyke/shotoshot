//! ROLE: The shade outside the region laid by copying rows of a capture shaded once, instead
//! of blending black over most of the screen at every frame.
//! OWNER: The Linux editor, one per capture shown.
//! INVARIANTS: Byte for byte what `Capture::draw_shade` paints after
//! `draw_underlay_unshaded`, or not used: only while the region lies on whole pixels (no
//! partly shaded pixel) and every blur inside it (the shade goes over blurs).
use crate::Raster;
use shotoshot_core::{BlurPatch, Point, Rect};
use shotoshot_ui::{Canvas, Capture, SHADE};
use tiny_skia::Pixmap;

/// The capture with the shade over all of it, made by the very call that shades a frame.
pub struct Shaded(Pixmap);

impl Shaded {
    pub fn new(raster: &mut Raster, backdrop: &Pixmap) -> Self {
        let mut shaded = backdrop.clone();
        let screen = Rect {
            min: Point::default(),
            max: Point {
                x: backdrop.width() as f64,
                y: backdrop.height() as f64,
            },
        };
        // The canvas of this crate never fails a plain rectangle.
        let _ = raster.canvas(&mut shaded).fill_rect(screen, SHADE);
        Self(shaded)
    }
    /// Starts `frame` over `backdrop` (the capture of `capture`, this copy's source). True
    /// when the shade is already in it, shaded rows outside the region and the backdrop
    /// inside; false when `frame` is the plain backdrop and `draw_shade` remains to do.
    pub fn start(&self, backdrop: &Pixmap, frame: &mut Pixmap, capture: &Capture) -> bool {
        let (width, height) = (backdrop.width(), backdrop.height());
        let same = |p: &Pixmap| p.width() == width && p.height() == height;
        let inside = (same(frame) && same(&self.0))
            .then(|| inside(capture, width, height))
            .flatten();
        let Some([x0, y0, x1, y1]) = inside else {
            frame.data_mut().copy_from_slice(backdrop.data());
            return false;
        };
        let row = width as usize * 4;
        let (left, right) = (x0 as usize * 4, x1 as usize * 4);
        let shaded = self.0.data();
        let plain = backdrop.data();
        for (y, line) in frame.data_mut().chunks_exact_mut(row).enumerate() {
            let at = y * row;
            if (y as u32) < y0 || (y as u32) >= y1 {
                line.copy_from_slice(&shaded[at..at + row]);
            } else {
                line[..left].copy_from_slice(&shaded[at..at + left]);
                line[left..right].copy_from_slice(&plain[at + left..at + right]);
                line[right..].copy_from_slice(&shaded[at + right..at + row]);
            }
        }
        true
    }
}

/// The unshaded pixels `[x0, y0, x1, y1)` of a `width` × `height` frame when copying rows
/// gives exactly the painted shade: the region on whole pixels (or none yet) and every blur
/// inside it. `None` otherwise.
fn inside(capture: &Capture, width: u32, height: u32) -> Option<[u32; 4]> {
    let patches = BlurPatch::all(capture.editor.objects(), width, height);
    let Some(r) = capture.region else {
        return patches.is_empty().then_some([0, 0, 0, 0]);
    };
    let whole = [r.min.x, r.min.y, r.max.x, r.max.y]
        .iter()
        .all(|v| v.fract() == 0.);
    if !whole {
        return None;
    }
    let clamp = |v: f64, max: u32| v.clamp(0., max as f64) as u32;
    let (x0, y0) = (clamp(r.min.x, width), clamp(r.min.y, height));
    let (x1, y1) = (
        clamp(r.max.x, width).max(x0),
        clamp(r.max.y, height).max(y0),
    );
    let held = patches.iter().all(|p| {
        let z = p.zone;
        z.x >= x0 && z.y >= y0 && z.x + z.width <= x1 && z.y + z.height <= y1
    });
    held.then_some([x0, y0, x1, y1])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixmap_from_bgra;
    use shotoshot_core::{Modifiers, Tool};
    use shotoshot_ui::Image;

    fn at(x: f64, y: f64) -> Point {
        Point { x, y }
    }
    /// A capture whose every pixel differs from its neighbours.
    fn capture() -> Capture {
        let (w, h) = (240u32, 160u32);
        let mut image = Image::solid(w, h, [0, 0, 0, 255]);
        for (i, p) in image.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (i as u32 % w, i as u32 / w);
            *p = [(x * 7 + y) as u8, (y * 5 + x * 3) as u8, (x ^ y) as u8, 255];
        }
        let mut c = Capture::new(image);
        c.selecting = false;
        c
    }
    fn draw(c: &mut Capture, tool: Tool, from: Point, to: Point) {
        let e = &mut c.editor;
        e.tool = tool;
        e.begin(from, Modifiers::default());
        e.update(to);
        e.finish();
    }
    /// The frame as painted before: the backdrop, then the whole underlay through the canvas.
    fn painted(raster: &mut Raster, backdrop: &Pixmap, c: &Capture) -> Vec<u8> {
        let mut frame = backdrop.clone();
        c.draw_underlay(&mut raster.canvas(&mut frame)).unwrap();
        frame.data().to_vec()
    }
    /// The frame as the shaded copy starts it; whether it did.
    fn started(raster: &mut Raster, backdrop: &Pixmap, c: &Capture) -> (Vec<u8>, bool) {
        let shaded = Shaded::new(raster, backdrop);
        let mut frame = Pixmap::new(backdrop.width(), backdrop.height()).unwrap();
        let done = shaded.start(backdrop, &mut frame, c);
        let mut canvas = raster.canvas(&mut frame);
        c.draw_underlay_unshaded(&mut canvas).unwrap();
        if !done {
            c.draw_shade(&mut canvas).unwrap();
        }
        (frame.data().to_vec(), done)
    }

    #[test]
    fn rows_of_the_shaded_copy_give_the_painted_shade_byte_for_byte() {
        let mut raster = Raster::new();
        let mut c = capture();
        let backdrop = pixmap_from_bgra(&c.image).unwrap();
        let check = |raster: &mut Raster, c: &Capture, fast: bool| {
            let (new, done) = started(raster, &backdrop, c);
            assert_eq!(done, fast, "{:?}", c.region);
            assert!(new == painted(raster, &backdrop, c), "{:?}", c.region);
        };
        c.region = None;
        check(&mut raster, &c, true);
        for (min, max) in [
            (at(40., 30.), at(200., 120.)),
            (at(0., 0.), at(240., 160.)),
            (at(0., 10.), at(100., 160.)),
            (at(-20., -5.), at(300., 90.)),
            (at(239., 159.), at(240., 160.)),
        ] {
            c.region = Rect::new(min, max);
            check(&mut raster, &c, true);
        }
        // Part of a pixel shaded: the canvas lays the shade.
        for (min, max) in [
            (at(40.5, 30.), at(200., 120.)),
            (at(40., 30.25), at(200.75, 120.5)),
        ] {
            c.region = Rect::new(min, max);
            check(&mut raster, &c, false);
        }
        // A background coat and a blur inside the region keep the fast way.
        c.region = Rect::new(at(20., 20.), at(220., 140.));
        draw(&mut c, Tool::Rectangle, at(40., 40.), at(120., 100.));
        c.editor.style.color = [28, 31, 40];
        c.editor.fill_at(at(30., 30.), false);
        draw(&mut c, Tool::Blur, at(130., 50.), at(200., 120.));
        assert!(!c.editor.background().is_empty());
        check(&mut raster, &c, true);
        // A blur reaching out of the region is shaded over: the canvas does it.
        draw(&mut c, Tool::Blur, at(5., 5.), at(60., 60.));
        check(&mut raster, &c, false);
    }
}
