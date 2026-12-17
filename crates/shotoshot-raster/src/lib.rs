//! ROLE: Portable CPU implementation of `Canvas` (tiny-skia paths, cosmic-text glyphs) for
//! Linux and macOS, plus the flattened export of a capture.
//! OWNER: One `Raster` per capture session keeps fonts, glyph cache, laid-out texts and
//! cached rasters.
//! INVARIANTS: Pixmaps are premultiplied RGBA; `Image` stays top-down BGRA at the edges.
//! Glyphs are composed straight into the pixels when text is not rotated.
pub mod present;
pub mod shade;
use cosmic_text::{
    Attrs, Buffer, Family, FontSystem, Metrics, PhysicalGlyph, Shaping, SwashCache, Weight, fontdb,
};
use shotoshot_core::{
    BlurPatch, Label, Object, Point, Rect, Shape, interior, paths, stroke_runs, text_lines,
};
use shotoshot_ui::{Canvas, Face, Image, Ink, annotation_font};
use std::{
    collections::HashMap,
    hash::{Hash, Hasher},
    sync::Arc,
    time::{Duration, Instant},
};
use tiny_skia::{
    FillRule, FilterQuality, LineCap, LineJoin, Mask, Paint, PathBuilder, Pixmap, PixmapPaint,
    Stroke, Transform,
};
/// Letters of `text` (a byte range) in their own colour, `None` for the text's ink.
type ColorRun = (std::ops::Range<usize>, Option<[u8; 3]>);

/// Line height relative to font size, close to the Windows UI font metrics.
const LINE_HEIGHT: f32 = 1.33;

/// How this renderer resolves a typeface: the system sans-serif, or the embedded font of
/// text annotations with the same glyphs as on Windows.
fn attrs(face: Face) -> Attrs<'static> {
    match face {
        Face::Interface => Attrs::new().family(Family::SansSerif),
        Face::Annotation => Attrs::new()
            .family(Family::Name(annotation_font::FAMILY))
            .weight(Weight(annotation_font::WEIGHT)),
    }
}
fn line_height(face: Face) -> f32 {
    match face {
        Face::Interface => LINE_HEIGHT,
        Face::Annotation => annotation_font::LINE_HEIGHT,
    }
}

#[derive(Debug)]
pub struct RasterError(pub &'static str);

/// How many laid-out texts are kept before the cache starts over: enough for every prefix
/// of a text being typed, measured on each pointer move, and the interface's labels.
const LAYOUTS_KEPT: usize = 512;

/// A text laid out once, drawn and measured from then on.
struct Layout {
    face: Face,
    size_bits: u32,
    text: String,
    buffer: Buffer,
    extent: Point,
}

/// The fonts of a `Raster` loading on their own thread, so that the capture and the window
/// do not wait for them (`FontSystem::new` reads every system font).
pub struct Loading(std::thread::JoinHandle<(FontSystem, Duration)>);
impl Loading {
    pub fn start() -> Self {
        Self(std::thread::spawn(|| {
            let started = Instant::now();
            let fonts = Raster::fonts();
            (fonts, started.elapsed())
        }))
    }
    /// The renderer once its fonts are in, and how long they took to load; a thread that
    /// failed loads them here.
    pub fn wait(self) -> (Raster, Duration) {
        match self.0.join() {
            Ok((fonts, took)) => (Raster::with_fonts(fonts), took),
            Err(_) => (Raster::new(), Duration::ZERO),
        }
    }
}

/// The desktop's sans-serif family on Linux: fontconfig's answer for `sans-serif`, asked in
/// its own process while the fonts load, so that GNOME, KDE and the others get their usual
/// interface font; a known family when fontconfig cannot say.
#[cfg(target_os = "linux")]
mod sans {
    use cosmic_text::fontdb::Database;
    use std::process::{Child, Command, Stdio};

    /// Families found on most desktops, in the order of preference without fontconfig.
    const KNOWN: [&str; 4] = ["DejaVu Sans", "Noto Sans", "Cantarell", "Liberation Sans"];

    /// Starts `fc-match`; None where fontconfig's tools are missing.
    pub fn ask() -> Option<Child> {
        Command::new("fc-match")
            .args(["-f", "%{family}", "sans-serif"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()
    }

    /// The family to draw the interface with, among those `db` holds.
    pub fn answer(asked: Option<Child>, db: &Database) -> Option<String> {
        let printed = asked
            .and_then(|child| child.wait_with_output().ok())
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned());
        let holds = |family: &str| {
            db.faces()
                .any(|face| face.families.iter().any(|(name, _)| name == family))
        };
        choose(printed.as_deref(), holds)
    }

    /// fontconfig's first family (it may list several, comma-separated) when the fonts hold
    /// it, else the first known family they hold.
    pub fn choose(printed: Option<&str>, holds: impl Fn(&str) -> bool) -> Option<String> {
        let asked = printed
            .and_then(|p| p.split(',').next())
            .map(str::trim)
            .filter(|f| !f.is_empty());
        asked
            .into_iter()
            .chain(KNOWN)
            .find(|family| holds(family))
            .map(str::to_owned)
    }

    #[cfg(test)]
    mod tests {
        use super::choose;

        #[test]
        fn fontconfig_names_the_family_when_the_fonts_hold_it() {
            let holds = |f: &str| ["Cantarell", "DejaVu Sans", "Noto Sans"].contains(&f);
            assert_eq!(
                choose(Some("Cantarell,Cantarell Regular"), holds).as_deref(),
                Some("Cantarell")
            );
            // A family fontdb did not load, or no fontconfig: the first known one.
            assert_eq!(
                choose(Some("Adwaita Sans"), holds).as_deref(),
                Some("DejaVu Sans")
            );
            assert_eq!(choose(None, holds).as_deref(), Some("DejaVu Sans"));
            assert_eq!(choose(Some(""), |_| false), None);
        }
    }
}

/// Session-lifetime rendering resources.
pub struct Raster {
    fonts: FontSystem,
    glyphs: SwashCache,
    /// Laid-out texts by the hash of (face, size, text), checked on each hit.
    layouts: HashMap<u64, Layout>,
    rasters: Vec<(&'static str, u64, Pixmap)>,
    /// What each blur makes of the capture, by object id with its version.
    blurs: Vec<(u64, u64, Pixmap)>,
    /// Coverage for fills with holes, kept at the size of the last target that needed one;
    /// only the rows of each fill's box are written.
    mask: Option<Mask>,
}
impl Default for Raster {
    fn default() -> Self {
        Self::new()
    }
}
impl Raster {
    pub fn new() -> Self {
        Self::with_fonts(Self::fonts())
    }
    /// The system fonts and the embedded annotation font; the interface's sans-serif is the
    /// desktop's own where it can be learnt (cosmic-text would otherwise ask for Open Sans).
    fn fonts() -> FontSystem {
        #[cfg(target_os = "linux")]
        let asked = sans::ask();
        let mut fonts = FontSystem::new();
        let annotation = fontdb::Source::Binary(Arc::new(annotation_font::DATA));
        fonts.db_mut().load_font_source(annotation);
        #[cfg(target_os = "linux")]
        if let Some(family) = sans::answer(asked, fonts.db()) {
            fonts.db_mut().set_sans_serif_family(family);
        }
        fonts
    }
    fn with_fonts(fonts: FontSystem) -> Self {
        Self {
            fonts,
            glyphs: SwashCache::new(),
            layouts: HashMap::new(),
            rasters: Vec::new(),
            blurs: Vec::new(),
            mask: None,
        }
    }
    /// Extent of interface `text` laid out at `size`, exactly as `Canvas::text` draws it.
    pub fn measure_text(&mut self, text: &str, size: f64) -> Point {
        self.extent(text, size, Face::Interface)
    }
    /// Extent of annotation `text` at `size`, exactly as annotations draw it.
    pub fn measure_annotation_text(&mut self, text: &str, size: f64) -> Point {
        self.extent(text, size, Face::Annotation)
    }
    /// The lines a label draws `text` on, without the spaces they end with: typed lines,
    /// broken at `wrap` when given. The break is decided here, then nothing breaks again.
    pub(crate) fn label_lines<'t>(
        &mut self,
        text: &'t str,
        size: f64,
        wrap: Option<f64>,
    ) -> Vec<&'t str> {
        let mut measure = |s: &str| self.measure_annotation_text(s, size).x;
        text_lines(text, wrap, &mut measure)
            .into_iter()
            .map(|line| text[line].trim_end())
            .collect()
    }
    /// Interface `text` broken into lines `width` wide, one per line of the result: what
    /// `Canvas::text`, which never breaks a line itself, draws as a paragraph.
    pub fn wrapped_text(&mut self, text: &str, size: f64, width: f64) -> String {
        let mut measure = |s: &str| self.measure_text(s, size).x;
        text_lines(text, Some(width), &mut measure)
            .into_iter()
            .map(|line| text[line].trim_end())
            .collect::<Vec<_>>()
            .join(
                "
",
            )
    }
    /// `text` broken into the lines a label `width` wide draws, one per line of the result.
    pub(crate) fn wrapped_annotation_text(&mut self, text: &str, size: f64, width: f64) -> String {
        self.label_lines(text, size, Some(width)).join("\n")
    }
    /// Extent of annotation `text` at `size` broken into lines `width` wide, exactly as a
    /// wrapped label draws it.
    pub fn measure_wrapped_annotation_text(&mut self, text: &str, size: f64, width: f64) -> Point {
        let lines = self.wrapped_annotation_text(text, size, width);
        self.measure_annotation_text(&lines, size)
    }
    fn extent(&mut self, text: &str, size: f64, face: Face) -> Point {
        let key = self.layout(text, size, face);
        self.layouts[&key].extent
    }
    /// The key of `text` laid out at `size` in `face`, laying it out on the first call.
    fn layout(&mut self, text: &str, size: f64, face: Face) -> u64 {
        let size = size as f32;
        let size_bits = size.to_bits();
        let mut hasher = std::hash::DefaultHasher::new();
        (face == Face::Annotation, size_bits, text).hash(&mut hasher);
        let key = hasher.finish();
        let hit = self
            .layouts
            .get(&key)
            .is_some_and(|l| l.face == face && l.size_bits == size_bits && l.text == text);
        if !hit {
            if self.layouts.len() >= LAYOUTS_KEPT {
                self.layouts.clear();
            }
            let fonts = &mut self.fonts;
            let mut buffer = Buffer::new(fonts, Metrics::new(size, size * line_height(face)));
            let mut borrowed = buffer.borrow_with(fonts);
            borrowed.set_size(None, None);
            borrowed.set_text(text, &attrs(face), Shaping::Advanced, None);
            borrowed.shape_until_scroll(false);
            let (mut width, mut height) = (0f32, 0f32);
            for run in buffer.layout_runs() {
                width = width.max(run.line_w);
                height = run.line_top + run.line_height;
            }
            let extent = Point {
                x: width as f64,
                y: height as f64,
            };
            self.layouts.insert(
                key,
                Layout {
                    face,
                    size_bits,
                    text: text.to_owned(),
                    buffer,
                    extent,
                },
            );
        }
        key
    }
    /// A drawing surface over `target` for one frame.
    pub fn canvas<'a>(&'a mut self, target: &'a mut Pixmap) -> SkiaCanvas<'a> {
        SkiaCanvas {
            raster: self,
            target,
            transform: Transform::identity(),
            base: Transform::identity(),
        }
    }
    /// The capture flattened with its annotations, cropped to `crop`, the `background`'s
    /// coats laid over the captured pixels, the blurred zones blurred. Only the crop is
    /// converted and drawn, shifted to its corner, and only the blurs that reach it flattened.
    pub fn export(
        &mut self,
        image: &Image,
        background: &[shotoshot_core::Paint],
        objects: &[Object],
        crop: Rect,
    ) -> Result<Image, RasterError> {
        image.check().map_err(RasterError)?;
        let [left, top, right, bottom] = crop_pixels(image, crop)?;
        let (width, height) = (right - left, bottom - top);
        let mut target = Pixmap::new(width, height).ok_or(RasterError("Pixmap too large"))?;
        let source = image.width as usize * 4;
        for (row, to) in target
            .data_mut()
            .chunks_exact_mut(width as usize * 4)
            .enumerate()
        {
            let at = (top as usize + row) * source + left as usize * 4;
            bgra_to_rgba(&image.pixels[at..at + width as usize * 4], to);
        }
        // Each blur shows what it hid of the capture as captured, whatever lies over it.
        for patch in BlurPatch::all(objects, image.width, image.height) {
            let zone = patch.zone;
            let (x0, y0) = (zone.x.max(left), zone.y.max(top));
            let (x1, y1) = (
                (zone.x + zone.width).min(right),
                (zone.y + zone.height).min(bottom),
            );
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let pixels = patch.pixels(&image.pixels, image.width);
            let span = (x1 - x0) as usize * 4;
            for y in y0..y1 {
                let from = ((y - zone.y) * zone.width + (x0 - zone.x)) as usize * 4;
                let to = ((y - top) * width + (x0 - left)) as usize * 4;
                bgra_to_rgba(
                    &pixels[from..from + span],
                    &mut target.data_mut()[to..to + span],
                );
            }
        }
        let whole = Rect {
            min: Point::default(),
            max: Point {
                x: image.width as f64,
                y: image.height as f64,
            },
        };
        let mut canvas = self.canvas(&mut target);
        let shift = Transform::from_translate(-(left as f32), -(top as f32));
        (canvas.base, canvas.transform) = (shift, shift);
        for coat in background {
            let ink = Ink::solid(coat.color);
            canvas.fill_rect_except(whole, &coat.hole_paths(objects, 0), ink)?;
        }
        canvas.annotations(objects, None)?;
        Ok(image_from_pixmap(&target, 0, 0))
    }
}

/// The whole pixels `[left, top, right, bottom)` of `image` that `crop` touches.
fn crop_pixels(image: &Image, crop: Rect) -> Result<[u32; 4], RasterError> {
    let left = crop.min.x.floor().clamp(0., image.width as f64) as u32;
    let top = crop.min.y.floor().clamp(0., image.height as f64) as u32;
    let right = crop.max.x.ceil().clamp(0., image.width as f64) as u32;
    let bottom = crop.max.y.ceil().clamp(0., image.height as f64) as u32;
    if right <= left || bottom <= top {
        return Err(RasterError("Empty capture region"));
    }
    Ok([left, top, right, bottom])
}

/// Opaque BGRA pixels to premultiplied RGBA.
fn bgra_to_rgba(from: &[u8], to: &mut [u8]) {
    for (to, from) in to
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(from.as_chunks::<4>().0)
    {
        *to = [from[2], from[1], from[0], 255];
    }
}

/// Opaque BGRA frame to a premultiplied RGBA pixmap.
pub fn pixmap_from_bgra(image: &Image) -> Result<Pixmap, RasterError> {
    image.check().map_err(RasterError)?;
    let mut pixmap =
        Pixmap::new(image.width, image.height).ok_or(RasterError("Pixmap too large"))?;
    bgra_to_rgba(&image.pixels, pixmap.data_mut());
    Ok(pixmap)
}
/// Pixmap back to an opaque BGRA frame (alpha forced to 255, as exports are opaque).
pub fn image_from_pixmap(pixmap: &Pixmap, left: i32, top: i32) -> Image {
    let mut image = Image::solid(pixmap.width(), pixmap.height(), [0, 0, 0, 255]);
    for (to, from) in image
        .pixels
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(pixmap.data().as_chunks::<4>().0)
    {
        *to = [from[2], from[1], from[0], 255];
    }
    image.left = left;
    image.top = top;
    image
}

pub struct SkiaCanvas<'a> {
    raster: &'a mut Raster,
    target: &'a mut Pixmap,
    // Rotation set by `set_rotation` after `base`, applied to every primitive.
    transform: Transform,
    // Where the canvas sits in the frame: identity, or a shift for a preview layer.
    base: Transform,
}
fn paint(ink: Ink) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(
        ink.rgb[0],
        ink.rgb[1],
        ink.rgb[2],
        (ink.alpha.clamp(0., 1.) * 255.).round() as u8,
    );
    paint.anti_alias = true;
    paint
}
fn sk_rect(r: Rect) -> Option<tiny_skia::Rect> {
    tiny_skia::Rect::from_ltrb(
        r.min.x as f32,
        r.min.y as f32,
        r.max.x as f32,
        r.max.y as f32,
    )
}
fn stroke(width: f64, round: bool) -> Stroke {
    Stroke {
        width: width as f32,
        line_cap: if round { LineCap::Round } else { LineCap::Butt },
        line_join: if round {
            LineJoin::Round
        } else {
            LineJoin::Miter
        },
        ..Stroke::default()
    }
}
fn round_rect(r: Rect, radius: f64) -> Option<tiny_skia::Path> {
    let radius = radius.min(r.size().x / 2.).min(r.size().y / 2.).max(0.) as f32;
    let (l, t, rt, b) = (
        r.min.x as f32,
        r.min.y as f32,
        r.max.x as f32,
        r.max.y as f32,
    );
    // Cubic quarter-circle approximation.
    let k = radius * 0.552_284_8;
    let mut pb = PathBuilder::new();
    pb.move_to(l + radius, t);
    pb.line_to(rt - radius, t);
    pb.cubic_to(rt - radius + k, t, rt, t + radius - k, rt, t + radius);
    pb.line_to(rt, b - radius);
    pb.cubic_to(rt, b - radius + k, rt - radius + k, b, rt - radius, b);
    pb.line_to(l + radius, b);
    pb.cubic_to(l + radius - k, b, l, b - radius + k, l, b - radius);
    pb.line_to(l, t + radius);
    pb.cubic_to(l, t + radius - k, l + radius - k, t, l + radius, t);
    pb.close();
    pb.finish()
}
fn polyline(points: &[Point], close: bool) -> Option<tiny_skia::Path> {
    let (first, rest) = points.split_first()?;
    let mut pb = PathBuilder::new();
    pb.move_to(first.x as f32, first.y as f32);
    for p in rest {
        pb.line_to(p.x as f32, p.y as f32);
    }
    if close {
        pb.close();
    }
    pb.finish()
}

impl SkiaCanvas<'_> {
    fn stroke_path(&mut self, path: Option<tiny_skia::Path>, ink: Ink, s: &Stroke) {
        if let Some(path) = path {
            self.target
                .stroke_path(&path, &paint(ink), s, self.transform, None);
        }
    }
    fn fill_path(&mut self, path: Option<tiny_skia::Path>, ink: Ink, transform: Transform) {
        if let Some(path) = path {
            let transform = transform.post_concat(self.transform);
            self.target
                .fill_path(&path, &paint(ink), FillRule::Winding, transform, None);
        }
    }
    /// `area` filled except inside the closed `holes`, which may overlap. The coverage mask
    /// is as large as the target (tiny-skia wants it so) but only the rows and columns of
    /// the area's box are written: cleared, holed, then inverted there.
    fn fill_except(&mut self, area: Option<tiny_skia::Path>, holes: &[Vec<Point>], ink: Ink) {
        if holes.is_empty() {
            return self.fill_path(area, ink, Transform::identity());
        }
        let Some(area) = area.and_then(|a| a.transform(self.transform)) else {
            return;
        };
        let (width, height) = (self.target.width(), self.target.height());
        let bounds = area.bounds();
        let x0 = (bounds.left().floor() - 1.).max(0.) as usize;
        let y0 = (bounds.top().floor() - 1.).max(0.) as usize;
        let x1 = ((bounds.right().ceil() + 1.).max(0.) as usize).min(width as usize);
        let y1 = ((bounds.bottom().ceil() + 1.).max(0.) as usize).min(height as usize);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let mask = match &mut self.raster.mask {
            Some(mask) if mask.width() == width && mask.height() == height => mask,
            slot => match Mask::new(width, height) {
                Some(mask) => slot.insert(mask),
                None => return,
            },
        };
        let row = width as usize;
        for y in y0..y1 {
            mask.data_mut()[y * row + x0..y * row + x1].fill(0);
        }
        for hole in holes {
            if let Some(path) = polyline(hole, true) {
                mask.fill_path(&path, FillRule::Winding, true, self.transform);
            }
        }
        for y in y0..y1 {
            for coverage in &mut mask.data_mut()[y * row + x0..y * row + x1] {
                *coverage = 255 - *coverage;
            }
        }
        self.target.fill_path(
            &area,
            &paint(ink),
            FillRule::Winding,
            Transform::identity(),
            Some(mask),
        );
    }
    /// The bytes `line` of `text`, one line laid from `min`, each of the colour `runs` (byte
    /// ranges of `text`, `None` for `ink`) drawn where the line before it ends.
    fn lettered_line(
        &mut self,
        (text, line, runs): (&str, std::ops::Range<usize>, &[ColorRun]),
        min: Point,
        size: f64,
        ink: Ink,
        transform: Transform,
    ) {
        for (run, color) in runs {
            let (from, to) = (run.start.max(line.start), run.end.min(line.end));
            if from >= to {
                continue;
            }
            let before = self
                .raster
                .measure_annotation_text(&text[line.start..from], size)
                .x;
            let at = min + Point { x: before, y: 0. };
            let r = Rect {
                min: at,
                max: at + Point { x: 1e6, y: 1e6 },
            };
            let ink = color.map_or(ink, Ink::solid);
            self.text_at(
                &text[from..to],
                r,
                (Face::Annotation, size),
                ink,
                transform,
                false,
            );
        }
    }
    /// `text` laid out from `r.min`, each glyph's coverage composed into the pixels when
    /// `transform` only moves it, drawn as a small bitmap through the transform otherwise.
    /// `clip` cuts what lies at or past `r.max`, in the text's own coordinates.
    fn text_at(
        &mut self,
        text: &str,
        r: Rect,
        (face, size): (Face, f64),
        ink: Ink,
        transform: Transform,
        clip: bool,
    ) {
        let raster = &mut *self.raster;
        let key = raster.layout(text, size, face);
        let glyphs: Vec<PhysicalGlyph> = raster.layouts[&key]
            .buffer
            .layout_runs()
            .flat_map(|run| {
                run.glyphs
                    .iter()
                    .map(move |glyph| glyph.physical((0., run.line_y), 1.))
            })
            .collect();
        let alpha = (ink.alpha.clamp(0., 1.) * 255.).round() as u8;
        let transform = transform.post_concat(self.transform);
        let moved_only = !transform.has_scale() && !transform.has_skew();
        let (origin_x, origin_y) = (r.min.x as f32, r.min.y as f32);
        let limit = clip.then_some((r.max.x as f32, r.max.y as f32));
        for glyph in glyphs {
            let Some(image) = raster.glyphs.get_image(&mut raster.fonts, glyph.cache_key) else {
                continue;
            };
            let placement = image.placement;
            // The glyph's top-left corner in the text's coordinates, as cosmic-text lays it.
            let x = origin_x + (glyph.x + placement.left) as f32;
            let y = origin_y + (glyph.y - placement.top) as f32;
            // Columns and rows at or past the limit are cut.
            let kept = |start: f32, limit: Option<f32>, full: u32| {
                limit.map_or(full, |limit| {
                    ((limit - start).ceil().max(0.) as u32).min(full)
                })
            };
            let source = GlyphPixels {
                data: &image.data,
                colored: matches!(image.content, cosmic_text::SwashContent::Color),
                stride: placement.width,
                width: kept(x, limit.map(|l| l.0), placement.width),
                height: kept(y, limit.map(|l| l.1), placement.height),
            };
            if source.width == 0 || source.height == 0 {
                continue;
            }
            if moved_only {
                let at = (
                    (x + transform.tx).round() as i32,
                    (y + transform.ty).round() as i32,
                );
                compose(self.target, at, &source, ink.rgb, alpha);
            } else if let Some(bitmap) = tinted(&source, ink.rgb, alpha) {
                let paint = PixmapPaint {
                    quality: FilterQuality::Bilinear,
                    ..PixmapPaint::default()
                };
                let at = Transform::from_translate(x, y).post_concat(transform);
                self.target
                    .draw_pixmap(0, 0, bitmap.as_ref(), &paint, at, None);
            }
        }
    }
}

/// The pixels of one rasterised glyph: a coverage byte per pixel, or straight RGBA when
/// `colored` (emoji); `width` × `height` of them are drawn, on rows `stride` pixels long.
struct GlyphPixels<'a> {
    data: &'a [u8],
    colored: bool,
    stride: u32,
    width: u32,
    height: u32,
}
impl GlyphPixels<'_> {
    /// Straight colour and coverage of the pixel at (`col`, `row`), tinted `rgb` at `alpha`.
    fn pixel(&self, col: u32, row: u32, rgb: [u8; 3], alpha: u8) -> ([u8; 3], u8) {
        let i = (row * self.stride + col) as usize;
        let (rgb, coverage) = if self.colored {
            let p = &self.data[i * 4..i * 4 + 4];
            ([p[0], p[1], p[2]], p[3])
        } else {
            (rgb, self.data[i])
        };
        (rgb, div255(coverage as u32 * alpha as u32))
    }
}
/// `x / 255`, rounded, for `x` up to `255 * 255`.
fn div255(x: u32) -> u8 {
    ((x + 128 + ((x + 128) >> 8)) >> 8) as u8
}
/// Lays `glyph` over `target` with its top-left corner at `at`, source-over on the
/// premultiplied pixels, clipped to the target.
fn compose(target: &mut Pixmap, at: (i32, i32), glyph: &GlyphPixels, rgb: [u8; 3], alpha: u8) {
    let (width, height) = (target.width() as i32, target.height() as i32);
    let stride = target.width() as usize * 4;
    let data = target.data_mut();
    for row in 0..glyph.height as i32 {
        let y = at.1 + row;
        if y < 0 || y >= height {
            continue;
        }
        let first = (-at.0).max(0);
        let last = (width - at.0).min(glyph.width as i32);
        for col in first..last {
            let (color, coverage) = glyph.pixel(col as u32, row as u32, rgb, alpha);
            if coverage == 0 {
                continue;
            }
            let i = y as usize * stride + (at.0 + col) as usize * 4;
            let keep = 255 - coverage as u32;
            let dst = &mut data[i..i + 4];
            for (channel, value) in dst.iter_mut().zip([color[0], color[1], color[2], 255]) {
                *channel = div255(value as u32 * coverage as u32 + *channel as u32 * keep);
            }
        }
    }
}
/// `glyph` as a premultiplied bitmap of its own, for drawing through a transform.
fn tinted(glyph: &GlyphPixels, rgb: [u8; 3], alpha: u8) -> Option<Pixmap> {
    let mut bitmap = Pixmap::new(glyph.width, glyph.height)?;
    for (i, pixel) in bitmap
        .data_mut()
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .enumerate()
    {
        let (col, row) = (i as u32 % glyph.width, i as u32 / glyph.width);
        let (color, coverage) = glyph.pixel(col, row, rgb, alpha);
        *pixel = [
            div255(color[0] as u32 * coverage as u32),
            div255(color[1] as u32 * coverage as u32),
            div255(color[2] as u32 * coverage as u32),
            coverage,
        ];
    }
    Some(bitmap)
}

impl Canvas for SkiaCanvas<'_> {
    type Error = RasterError;
    fn size(&self) -> Point {
        Point {
            x: self.target.width() as f64,
            y: self.target.height() as f64,
        }
    }
    fn fill_rect(&mut self, r: Rect, ink: Ink) -> Result<(), RasterError> {
        if let Some(rect) = sk_rect(r) {
            self.target
                .fill_rect(rect, &paint(ink), self.transform, None);
        }
        Ok(())
    }
    fn fill_rect_except(
        &mut self,
        r: Rect,
        holes: &[Vec<Point>],
        ink: Ink,
    ) -> Result<(), RasterError> {
        if holes.is_empty() {
            return self.fill_rect(r, ink);
        }
        self.fill_except(sk_rect(r).map(PathBuilder::from_rect), holes, ink);
        Ok(())
    }
    fn stroke_rect(&mut self, r: Rect, ink: Ink, width: f64) -> Result<(), RasterError> {
        let path = sk_rect(r).map(PathBuilder::from_rect);
        self.stroke_path(path, ink, &stroke(width, false));
        Ok(())
    }
    fn fill_round_rect(&mut self, r: Rect, radius: f64, ink: Ink) -> Result<(), RasterError> {
        self.fill_path(round_rect(r, radius), ink, Transform::identity());
        Ok(())
    }
    fn stroke_round_rect(
        &mut self,
        r: Rect,
        radius: f64,
        ink: Ink,
        width: f64,
    ) -> Result<(), RasterError> {
        self.stroke_path(round_rect(r, radius), ink, &stroke(width, false));
        Ok(())
    }
    fn fill_ellipse(&mut self, center: Point, radius: Point, ink: Ink) -> Result<(), RasterError> {
        let path = sk_rect(Rect {
            min: center - radius,
            max: center + radius,
        })
        .and_then(PathBuilder::from_oval);
        self.fill_path(path, ink, Transform::identity());
        Ok(())
    }
    fn stroke_ellipse(
        &mut self,
        center: Point,
        radius: Point,
        ink: Ink,
        width: f64,
    ) -> Result<(), RasterError> {
        let path = sk_rect(Rect {
            min: center - radius,
            max: center + radius,
        })
        .and_then(PathBuilder::from_oval);
        self.stroke_path(path, ink, &stroke(width, false));
        Ok(())
    }
    fn line(&mut self, a: Point, b: Point, ink: Ink, width: f64) -> Result<(), RasterError> {
        self.stroke_path(polyline(&[a, b], false), ink, &stroke(width, false));
        Ok(())
    }
    fn fill_polygon(&mut self, points: &[Point], ink: Ink) -> Result<(), RasterError> {
        self.fill_path(polyline(points, true), ink, Transform::identity());
        Ok(())
    }
    fn polyline(
        &mut self,
        points: &[Point],
        closed: bool,
        ink: Ink,
        width: f64,
    ) -> Result<(), RasterError> {
        self.stroke_path(polyline(points, closed), ink, &stroke(width, true));
        Ok(())
    }
    fn text(&mut self, text: &str, r: Rect, size: f64, ink: Ink) -> Result<(), RasterError> {
        self.text_at(
            text,
            r,
            (Face::Interface, size),
            ink,
            Transform::identity(),
            true,
        );
        Ok(())
    }
    fn annotation_text(
        &mut self,
        text: &str,
        r: Rect,
        size: f64,
        ink: Ink,
    ) -> Result<(), RasterError> {
        self.text_at(
            text,
            r,
            (Face::Annotation, size),
            ink,
            Transform::identity(),
            true,
        );
        Ok(())
    }
    fn set_rotation(&mut self, rotation: Option<(Point, f64)>) -> Result<(), RasterError> {
        self.transform = rotation
            .map_or(Transform::identity(), |(center, radians)| {
                Transform::from_rotate_at(
                    radians.to_degrees() as f32,
                    center.x as f32,
                    center.y as f32,
                )
            })
            .post_concat(self.base);
        Ok(())
    }
    fn measure_text(&mut self, text: &str, size: f64) -> Result<Point, RasterError> {
        Ok(self.raster.measure_text(text, size))
    }
    fn measure_annotation_text(&mut self, text: &str, size: f64) -> Result<Point, RasterError> {
        Ok(self.raster.measure_annotation_text(text, size))
    }
    fn raster(
        &mut self,
        key: &'static str,
        version: u64,
        size: (u32, u32),
        pixels: &mut dyn FnMut() -> Vec<u8>,
        dst: Rect,
    ) -> Result<(), RasterError> {
        let rasters = &mut self.raster.rasters;
        let index = match rasters.iter().position(|(k, _, _)| *k == key) {
            Some(i) if rasters[i].1 == version => i,
            found => {
                let bgra = pixels();
                let mut pixmap = Pixmap::new(size.0, size.1).ok_or(RasterError("Empty raster"))?;
                if bgra.len() != pixmap.data().len() {
                    return Err(RasterError("Raster buffer length"));
                }
                for (to, from) in pixmap
                    .data_mut()
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(bgra.as_chunks::<4>().0)
                {
                    *to = [from[2], from[1], from[0], from[3]];
                }
                match found {
                    Some(i) => {
                        rasters[i] = (key, version, pixmap);
                        i
                    }
                    None => {
                        rasters.push((key, version, pixmap));
                        rasters.len() - 1
                    }
                }
            }
        };
        let source = &self.raster.rasters[index].2;
        let scale = Transform::from_row(
            (dst.size().x / size.0 as f64) as f32,
            0.,
            0.,
            (dst.size().y / size.1 as f64) as f32,
            dst.min.x as f32,
            dst.min.y as f32,
        );
        let paint = PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..PixmapPaint::default()
        };
        let scale = scale.post_concat(self.transform);
        self.target
            .draw_pixmap(0, 0, source.as_ref(), &paint, scale, None);
        Ok(())
    }
    fn blurs(
        &mut self,
        patches: &[BlurPatch],
        pixels: &mut dyn FnMut(usize) -> Vec<u8>,
    ) -> Result<(), RasterError> {
        self.raster
            .blurs
            .retain(|(id, _, _)| patches.iter().any(|p| p.id == *id));
        for (i, patch) in patches.iter().enumerate() {
            let cache = &mut self.raster.blurs;
            let version = patch.version();
            let index = match cache.iter().position(|(id, _, _)| *id == patch.id) {
                Some(at) if cache[at].1 == version => at,
                found => {
                    let zone = patch.zone;
                    let mut pixmap =
                        Pixmap::new(zone.width, zone.height).ok_or(RasterError("Empty blur"))?;
                    let bgra = pixels(i);
                    if bgra.len() != pixmap.data().len() {
                        return Err(RasterError("Blur buffer length"));
                    }
                    for (to, from) in pixmap
                        .data_mut()
                        .as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .zip(bgra.as_chunks::<4>().0)
                    {
                        *to = [from[2], from[1], from[0], 255];
                    }
                    match found {
                        Some(at) => {
                            cache[at] = (patch.id, version, pixmap);
                            at
                        }
                        None => {
                            cache.push((patch.id, version, pixmap));
                            cache.len() - 1
                        }
                    }
                }
            };
            let at = Transform::from_translate(patch.zone.x as f32, patch.zone.y as f32)
                .post_concat(self.transform);
            let source = &self.raster.blurs[index].2;
            self.target
                .draw_pixmap(0, 0, source.as_ref(), &PixmapPaint::default(), at, None);
        }
        Ok(())
    }
    fn annotations(&mut self, objects: &[Object], skip: Option<u64>) -> Result<(), RasterError> {
        for (index, o) in objects.iter().enumerate() {
            if Some(o.id) == skip {
                continue;
            }
            match &o.shape {
                Shape::Text {
                    position,
                    text,
                    size,
                    extent,
                    label,
                    ink: _,
                    colors,
                } => {
                    let center = o.local_bounds().center();
                    let transform = Transform::from_rotate_at(
                        o.rotation.to_degrees() as f32,
                        center.x as f32,
                        center.y as f32,
                    );
                    if label.is_some() {
                        let panel = round_rect(o.local_bounds(), Label::radius(*size));
                        self.fill_path(panel, Ink::solid(o.style.color), transform);
                    }
                    let ink = Ink::solid(o.text_ink());
                    let line_height = *size * annotation_font::LINE_HEIGHT as f64;
                    let runs = shotoshot_core::letters::colored_runs(text, colors);
                    let Some(label) = label else {
                        if colors.is_empty() {
                            let r = Rect {
                                min: *position,
                                max: *position + *extent + Point { x: 20., y: 20. },
                            };
                            self.text_at(text, r, (Face::Annotation, *size), ink, transform, false);
                        } else {
                            // Line by line, as the text lays itself out, each run in its colour.
                            let mut start = 0;
                            for (row, line) in text.split('\n').enumerate() {
                                let shown = line.strip_suffix('\r').unwrap_or(line);
                                let min = *position
                                    + Point {
                                        x: 0.,
                                        y: row as f64 * line_height,
                                    };
                                let lettered =
                                    (text.as_str(), start..start + shown.len(), &runs[..]);
                                self.lettered_line(lettered, min, *size, ink, transform);
                                start += line.len() + 1;
                            }
                        }
                        continue;
                    };
                    // Each line of a label sits in the middle of its panel.
                    let width = label.wrap().unwrap_or(extent.x);
                    let lines = self.raster.label_lines(text, *size, label.wrap());
                    for (row, line) in lines.into_iter().enumerate() {
                        let measured = self.raster.measure_annotation_text(line, *size).x;
                        let min = *position
                            + Point {
                                x: ((width - measured) / 2.).max(0.),
                                y: row as f64 * line_height,
                            };
                        if colors.is_empty() {
                            let r = Rect {
                                min,
                                max: min + Point { x: 1e6, y: 1e6 },
                            };
                            self.text_at(line, r, (Face::Annotation, *size), ink, transform, false);
                        } else {
                            // `label_lines` gives slices of `text`: where each one starts.
                            let start = line.as_ptr() as usize - text.as_ptr() as usize;
                            let lettered = (text.as_str(), start..start + line.len(), &runs[..]);
                            self.lettered_line(lettered, min, *size, ink, transform);
                        }
                    }
                }
                // A blur belongs to the capture: `blurs` drew it under everything.
                Shape::Blur(_) => {}
                Shape::Stroke { highlight, .. } => {
                    // A pen loop's coats lie under its ink.
                    if let Some(inside) = interior(o, objects) {
                        for coat in &o.fill {
                            let holes = coat.hole_paths(objects, index + 1);
                            let area = polyline(&inside, true);
                            self.fill_except(area, &holes, Ink::solid(coat.color));
                        }
                    }
                    // Fill the union once, so translucent highlighter runs do not
                    // become darker where two thicknesses meet.
                    let mut union = PathBuilder::new();
                    for (points, width) in stroke_runs(o) {
                        if let Some(outline) = polyline(&points, false)
                            .and_then(|p| p.stroke(&stroke(width, true), 1.))
                        {
                            union.push_path(&outline);
                        }
                    }
                    let ink = Ink::with_alpha(o.style.color, if *highlight { 0.3 } else { 1. });
                    self.fill_path(union.finish(), ink, Transform::identity());
                }
                _ => {
                    let arrow = matches!(o.shape, Shape::Arrow { .. });
                    let ink = Ink::solid(o.style.color);
                    let headed = matches!(o.shape, Shape::Arrow { head: true, .. });
                    let s = stroke(o.style.width, arrow && !headed);
                    for path in paths(o, objects) {
                        if path.is_empty() {
                            continue;
                        }
                        let closed = path.len() > 2 && path.first() == path.last();
                        for coat in o.fill.iter().filter(|_| !arrow) {
                            let interior = polyline(&path, true);
                            let holes = coat.hole_paths(objects, index + 1);
                            self.fill_except(interior, &holes, Ink::solid(coat.color));
                        }
                        if arrow && closed {
                            self.fill_path(polyline(&path, true), ink, Transform::identity());
                        } else {
                            if headed {
                                self.fill_ellipse(
                                    path[0],
                                    Point {
                                        x: o.style.width * 0.5,
                                        y: o.style.width * 0.5,
                                    },
                                    ink,
                                )?;
                            }
                            self.stroke_path(polyline(&path, closed), ink, &s);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
