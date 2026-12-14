//! ROLE: Wayland outputs as the compositor lays them out (xdg-output), and the direct
//! screenshot of wlroots compositors (labwc, sway, Hyprland) through
//! `zwlr_screencopy_manager_v1` into shared memory: no portal round trip, no PNG written by
//! grim then decoded.
//! OWNER: `lib::capture` tries the screenshot first on Wayland; `monitors` reads the layout.
//! INVARIANTS: Any doubt is a failure the caller answers with the portal: protocol absent,
//! rotated or flipped output, pixel format other than 8-bit RGB, no answer in time. Never
//! anything X11 under Wayland. The desktop image is laid out like grim's: logical positions
//! times the largest output scale.
use crate::monitors::Area;
use shotoshot_ui::Image;
use std::{error::Error, os::fd::AsFd, sync::mpsc, time::Duration};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalList, GlobalListContents, registry_queue_init},
    protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool},
};
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::ZxdgOutputManagerV1, zxdg_output_v1,
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};

/// A screen copy takes a frame or two of the compositor: beyond this, it is stuck.
const COPY_LIMIT: Duration = Duration::from_secs(3);

type Shared<T> = Result<T, Box<dyn Error + Send + Sync>>;

/// An output as the compositor lays it out, in logical pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    /// The connector name (`HDMI-A-1`), as winit names the monitor too.
    pub name: Option<String>,
    pub logical: Area,
}

/// The outputs of this Wayland session in logical pixels; None outside Wayland or when the
/// compositor does not describe them (no xdg-output).
pub fn logical_outputs() -> Option<Vec<Output>> {
    std::env::var_os("WAYLAND_DISPLAY")?;
    let mut session = Session::open().ok()?;
    session.outputs().ok()?;
    Some(
        session
            .state
            .outputs
            .iter()
            .filter_map(|o| {
                Some(Output {
                    name: o.name.clone(),
                    logical: o.logical()?,
                })
            })
            .collect(),
    )
}

/// The whole desktop, copied by the compositor itself; an error when it cannot (the caller
/// then asks the portal).
pub fn screenshot() -> Result<Image, Box<dyn Error>> {
    let (sent, received) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sent.send(capture());
    });
    match received.recv_timeout(COPY_LIMIT) {
        Ok(result) => result.map_err(|e| -> Box<dyn Error> { e }),
        Err(_) => Err("screencopy: no answer in time".into()),
    }
}

#[derive(Clone, Debug, Default)]
struct OutputState {
    name: Option<String>,
    transform: Option<WEnum<wl_output::Transform>>,
    position: Option<(i32, i32)>,
    size: Option<(i32, i32)>,
}
impl OutputState {
    fn logical(&self) -> Option<Area> {
        let ((x, y), (w, h)) = (self.position?, self.size?);
        Some(Area {
            x,
            y,
            width: u32::try_from(w).ok().filter(|w| *w > 0)?,
            height: u32::try_from(h).ok().filter(|h| *h > 0)?,
        })
    }
}

/// The shared-memory buffer the compositor asks a copy to be written into.
#[derive(Clone, Copy, Debug)]
struct BufferSpec {
    format: wl_shm::Format,
    width: u32,
    height: u32,
    stride: u32,
}

#[derive(Clone, Debug, Default)]
struct FrameState {
    buffer: Option<BufferSpec>,
    described: bool,
    y_invert: bool,
    ready: bool,
    failed: bool,
}

#[derive(Default)]
struct State {
    outputs: Vec<OutputState>,
    frames: Vec<FrameState>,
    /// Screencopy before version 3 has no `buffer_done`: the shm buffer event says it all.
    buffer_done_event: bool,
}

struct Session {
    globals: GlobalList,
    queue: EventQueue<State>,
    state: State,
}
impl Session {
    fn open() -> Shared<Self> {
        let connection = Connection::connect_to_env()?;
        let (globals, queue) = registry_queue_init::<State>(&connection)?;
        Ok(Self {
            globals,
            queue,
            state: State::default(),
        })
    }
    /// Binds every output and its logical description, filled once the compositor answers.
    fn outputs(&mut self) -> Shared<Vec<wl_output::WlOutput>> {
        let handle = self.queue.handle();
        let manager: ZxdgOutputManagerV1 = self.globals.bind(&handle, 1..=3, ())?;
        let registry = self.globals.registry();
        let outputs: Vec<wl_output::WlOutput> = self
            .globals
            .contents()
            .clone_list()
            .into_iter()
            .filter(|g| g.interface == wl_output::WlOutput::interface().name)
            .enumerate()
            .map(|(i, g)| registry.bind(g.name, g.version.min(4), &handle, i))
            .collect();
        self.state.outputs = vec![OutputState::default(); outputs.len()];
        for (i, output) in outputs.iter().enumerate() {
            manager.get_xdg_output(output, &handle, i);
        }
        // Outputs answer the bind, then their xdg descriptions answer the second trip.
        self.queue.roundtrip(&mut self.state)?;
        self.queue.roundtrip(&mut self.state)?;
        manager.destroy();
        if outputs.is_empty() {
            return Err("no Wayland output".into());
        }
        Ok(outputs)
    }
    fn dispatch_until(&mut self, done: impl Fn(&State) -> bool) -> Shared<()> {
        while !done(&self.state) {
            self.queue.blocking_dispatch(&mut self.state)?;
        }
        Ok(())
    }
}

fn capture() -> Shared<Image> {
    let mut session = Session::open()?;
    let handle = session.queue.handle();
    let manager: ZwlrScreencopyManagerV1 = session.globals.bind(&handle, 1..=3, ())?;
    let shm: wl_shm::WlShm = session.globals.bind(&handle, 1..=1, ())?;
    session.state.buffer_done_event = manager.version() >= 3;
    let outputs = session.outputs()?;
    for output in &session.state.outputs {
        if output.transform != Some(WEnum::Value(wl_output::Transform::Normal)) {
            return Err("screencopy: rotated, flipped or undescribed output".into());
        }
    }
    session.state.frames = vec![FrameState::default(); outputs.len()];
    let frames: Vec<ZwlrScreencopyFrameV1> = outputs
        .iter()
        .enumerate()
        .map(|(i, output)| manager.capture_output(0, output, &handle, i))
        .collect();
    session.dispatch_until(|s| s.frames.iter().all(|f| f.described || f.failed))?;
    let mut copies = Vec::with_capacity(frames.len());
    for (i, frame) in frames.iter().enumerate() {
        let state = &session.state.frames[i];
        let spec = state
            .buffer
            .filter(|_| !state.failed)
            .ok_or("screencopy: no shared-memory buffer offered")?;
        let len = spec.stride as usize * spec.height as usize;
        let file = crate::shm_file::create(len as u64)?;
        let pool = shm.create_pool(file.as_fd(), i32::try_from(len)?, &handle, ());
        let buffer = pool.create_buffer(
            0,
            spec.width as i32,
            spec.height as i32,
            spec.stride as i32,
            spec.format,
            &handle,
            (),
        );
        frame.copy(&buffer);
        copies.push((file, pool, buffer, spec, len));
    }
    session.dispatch_until(|s| s.frames.iter().all(|f| f.ready || f.failed))?;
    let mut shots = Vec::with_capacity(copies.len());
    for (i, (file, pool, buffer, spec, len)) in copies.into_iter().enumerate() {
        buffer.destroy();
        pool.destroy();
        frames[i].destroy();
        let state = &session.state.frames[i];
        if state.failed {
            return Err("screencopy: the compositor could not copy an output".into());
        }
        let raw = crate::shm_file::read(&file, len)?;
        let pixels = to_bgra(raw, spec, state.y_invert).ok_or("screencopy: pixel format")?;
        let logical = session.state.outputs[i]
            .logical()
            .ok_or("screencopy: output without a logical size")?;
        shots.push(Shot {
            logical,
            width: spec.width,
            height: spec.height,
            pixels,
        });
    }
    manager.destroy();
    let _ = session.queue.roundtrip(&mut session.state);
    Ok(compose(shots).ok_or("screencopy: outputs of inconsistent sizes")?)
}

/// `raw`, a copy in `spec`'s layout, as top-down opaque BGRA; None for a format other than
/// 8-bit RGB with or without alpha. Little-endian `ARGB8888` is already B, G, R, A in memory.
fn to_bgra(mut raw: Vec<u8>, spec: BufferSpec, y_invert: bool) -> Option<Vec<u8>> {
    use wl_shm::Format;
    let swap = match spec.format {
        Format::Argb8888 | Format::Xrgb8888 => false,
        Format::Abgr8888 | Format::Xbgr8888 => true,
        _ => return None,
    };
    let row = spec.width as usize * 4;
    let stride = spec.stride as usize;
    let height = spec.height as usize;
    if stride < row || raw.len() < stride * height {
        return None;
    }
    let mut pixels = if stride == row && !y_invert {
        raw.truncate(row * height);
        raw
    } else {
        let mut packed = Vec::with_capacity(row * height);
        for r in 0..height {
            let from = if y_invert { height - 1 - r } else { r } * stride;
            packed.extend_from_slice(&raw[from..from + row]);
        }
        packed
    };
    for pixel in pixels.as_chunks_mut::<4>().0 {
        if swap {
            pixel.swap(0, 2);
        }
        pixel[3] = 255;
    }
    Some(pixels)
}

/// One output's copy: its logical rectangle on the desktop and its pixels (BGRA).
#[derive(Debug)]
struct Shot {
    logical: Area,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

/// The desktop image of `shots`: each copy at its logical place times the largest scale, a
/// smaller scale enlarged to it (nearest pixel); None when a copy's scale differs between
/// its width and its height. One output is its own copy, untouched.
fn compose(mut shots: Vec<Shot>) -> Option<Image> {
    let scale_of = |s: &Shot| s.width as f64 / s.logical.width as f64;
    for shot in &shots {
        let (sx, sy) = (
            scale_of(shot),
            shot.height as f64 / shot.logical.height as f64,
        );
        if (sx - sy).abs() * shot.logical.width.max(shot.logical.height) as f64 > 1.5 {
            return None;
        }
    }
    if shots.len() == 1 {
        let shot = shots.pop()?;
        return Some(Image {
            width: shot.width,
            height: shot.height,
            pixels: shot.pixels,
            left: 0,
            top: 0,
        });
    }
    let scale = shots.iter().map(scale_of).fold(0., f64::max);
    let left = shots.iter().map(|s| s.logical.x).min()?;
    let top = shots.iter().map(|s| s.logical.y).min()?;
    let right = shots
        .iter()
        .map(|s| s.logical.x + s.logical.width as i32)
        .max()?;
    let bottom = shots
        .iter()
        .map(|s| s.logical.y + s.logical.height as i32)
        .max()?;
    let at = |v: i32| (v as f64 * scale).round() as usize;
    let (width, height) = (at(right - left), at(bottom - top));
    let mut image = Image::solid(width as u32, height as u32, [0, 0, 0, 255]);
    for shot in &shots {
        let (x0, y0) = (at(shot.logical.x - left), at(shot.logical.y - top));
        let w = at(shot.logical.width as i32).min(width - x0);
        let h = at(shot.logical.height as i32).min(height - y0);
        let (sw, sh) = (shot.width as usize, shot.height as usize);
        for r in 0..h {
            let source = (r * sh / h).min(sh - 1) * sw * 4;
            let target = ((y0 + r) * width + x0) * 4;
            if w == sw {
                image.pixels[target..target + w * 4]
                    .copy_from_slice(&shot.pixels[source..source + w * 4]);
            } else {
                for c in 0..w {
                    let s = source + (c * sw / w).min(sw - 1) * 4;
                    let t = target + c * 4;
                    image.pixels[t..t + 4].copy_from_slice(&shot.pixels[s..s + 4]);
                }
            }
        }
    }
    Some(image)
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<wl_output::WlOutput, usize> for State {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(output) = state.outputs.get_mut(*index) else {
            return;
        };
        match event {
            wl_output::Event::Geometry { transform, .. } => output.transform = Some(transform),
            wl_output::Event::Name { name } => output.name = Some(name),
            _ => {}
        }
    }
}
impl Dispatch<zxdg_output_v1::ZxdgOutputV1, usize> for State {
    fn event(
        state: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(output) = state.outputs.get_mut(*index) else {
            return;
        };
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => output.position = Some((x, y)),
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                output.size = Some((width, height))
            }
            zxdg_output_v1::Event::Name { name } => {
                output.name.get_or_insert(name);
            }
            _ => {}
        }
    }
}
impl Dispatch<ZwlrScreencopyFrameV1, usize> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let done_event = state.buffer_done_event;
        let Some(frame) = state.frames.get_mut(*index) else {
            return;
        };
        use zwlr_screencopy_frame_v1::Event;
        match event {
            Event::Buffer {
                format: WEnum::Value(format),
                width,
                height,
                stride,
            } => {
                frame.buffer = Some(BufferSpec {
                    format,
                    width,
                    height,
                    stride,
                });
                frame.described |= !done_event;
            }
            Event::BufferDone => frame.described = true,
            Event::Flags {
                flags: WEnum::Value(flags),
            } => frame.y_invert = flags.contains(zwlr_screencopy_frame_v1::Flags::YInvert),
            Event::Ready { .. } => frame.ready = true,
            Event::Failed => frame.failed = true,
            _ => {}
        }
    }
}
delegate_noop!(State: ignore ZxdgOutputManagerV1);
delegate_noop!(State: ignore ZwlrScreencopyManagerV1);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_buffer::WlBuffer);

#[cfg(test)]
mod tests {
    use super::*;

    fn area(x: i32, y: i32, width: u32, height: u32) -> Area {
        Area {
            x,
            y,
            width,
            height,
        }
    }
    /// A copy of `width` x `height` filled with `value` in every colour byte.
    fn shot(logical: Area, width: u32, height: u32, value: u8) -> Shot {
        Shot {
            logical,
            width,
            height,
            pixels: [value, value, value, 255].repeat((width * height) as usize),
        }
    }
    fn at(image: &Image, x: u32, y: u32) -> u8 {
        image.pixels[((y * image.width + x) * 4) as usize]
    }

    #[test]
    fn copies_become_opaque_top_down_bgra() {
        let spec = |format, stride| BufferSpec {
            format,
            width: 2,
            height: 2,
            stride,
        };
        // Rows of R, G, B, A in memory (XBGR8888), with two padding bytes per row.
        let raw = vec![
            1, 2, 3, 0, 4, 5, 6, 0, 9, 9, 7, 8, 9, 0, 10, 11, 12, 0, 9, 9,
        ];
        let out = to_bgra(raw.clone(), spec(wl_shm::Format::Xbgr8888, 10), false).unwrap();
        assert_eq!(
            out,
            [3, 2, 1, 255, 6, 5, 4, 255, 9, 8, 7, 255, 12, 11, 10, 255]
        );
        let flipped = to_bgra(raw, spec(wl_shm::Format::Xbgr8888, 10), true).unwrap();
        assert_eq!(&flipped[..4], &[9, 8, 7, 255]);
        // Already B, G, R: only made opaque, without a copy.
        let raw = vec![1, 2, 3, 0, 4, 5, 6, 0, 7, 8, 9, 0, 10, 11, 12, 0];
        let out = to_bgra(raw, spec(wl_shm::Format::Argb8888, 8), false).unwrap();
        assert_eq!(&out[..8], &[1, 2, 3, 255, 4, 5, 6, 255]);
        assert!(to_bgra(vec![0; 8], spec(wl_shm::Format::Rgb565, 4), false).is_none());
        assert!(to_bgra(vec![0; 8], spec(wl_shm::Format::Xrgb8888, 8), false).is_none());
    }

    #[test]
    fn one_output_is_its_own_copy() {
        let image = compose(vec![shot(area(0, 0, 1280, 720), 1920, 1080, 7)]).unwrap();
        assert_eq!((image.width, image.height), (1920, 1080));
    }

    #[test]
    fn outputs_are_laid_out_at_the_largest_scale() {
        // A 2x laptop left of a 1x screen, lower by 100 logical pixels.
        let image = compose(vec![
            shot(area(0, 0, 1280, 800), 2560, 1600, 1),
            shot(area(1280, 100, 1920, 1080), 1920, 1080, 2),
        ])
        .unwrap();
        assert_eq!((image.width, image.height), (6400, 2360));
        assert_eq!(at(&image, 2559, 1599), 1);
        assert_eq!(at(&image, 2560, 199), 0, "outside every output stays black");
        assert_eq!(at(&image, 2560, 200), 2);
        assert_eq!(at(&image, 6399, 2359), 2);
        // A portrait screen above another, both 1x.
        let image = compose(vec![
            shot(area(0, 0, 1080, 1920), 1080, 1920, 3),
            shot(area(1080, 840, 1920, 1080), 1920, 1080, 4),
        ])
        .unwrap();
        assert_eq!((image.width, image.height), (3000, 1920));
        assert_eq!(at(&image, 1079, 0), 3);
        assert_eq!(at(&image, 1080, 840), 4);
    }

    #[test]
    fn a_copy_stretched_one_way_only_is_refused() {
        assert!(
            compose(vec![
                shot(area(0, 0, 1920, 1080), 1920, 1080, 1),
                shot(area(1920, 0, 1920, 1080), 1920, 2160, 2),
            ])
            .is_none()
        );
    }
}
