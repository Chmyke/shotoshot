//! ROLE: Direct root-window screenshot on X11 sessions (no portal needed, no dialog).
//! INVARIANTS: Only 32-bit ZPixmap visuals (all common X servers); anything else is refused.
//! The server writes into shared memory when it offers MIT-SHM 1.2 (file descriptors), else
//! the image travels through the socket (GetImage), as before.
use shotoshot_ui::Image;
use std::{error::Error, os::fd::OwnedFd};
use x11rb::{
    connection::{Connection, RequestConnection},
    protocol::{
        shm::{self, ConnectionExt as _},
        xproto::{ConnectionExt as _, ImageFormat, ImageOrder, Window},
    },
    rust_connection::RustConnection,
};

pub fn screenshot() -> Result<Image, Box<dyn Error>> {
    screenshot_by().map(|(image, _)| image)
}

/// Where the pointer is on the root window.
pub(crate) fn pointer() -> Result<(i32, i32), Box<dyn Error>> {
    let (connection, screen) = x11rb::connect(None)?;
    let root = connection.setup().roots[screen].root;
    let at = connection.query_pointer(root)?.reply()?;
    Ok((at.root_x.into(), at.root_y.into()))
}

/// The screenshot and how its pixels came: "MIT-SHM" or "GetImage".
pub fn screenshot_by() -> Result<(Image, &'static str), Box<dyn Error>> {
    let (connection, screen) = x11rb::connect(None)?;
    let setup = connection.setup();
    let root = &setup.roots[screen];
    let (width, height) = (root.width_in_pixels, root.height_in_pixels);
    let (window, len) = (root.root, width as usize * height as usize * 4);
    let (depth, mut pixels, transfer) = match shared(&connection, window, width, height, len) {
        Ok((depth, pixels)) => (depth, pixels, "MIT-SHM"),
        Err(_) => {
            let reply = connection
                .get_image(ImageFormat::Z_PIXMAP, window, 0, 0, width, height, !0)?
                .reply()?;
            (reply.depth, reply.data, "GetImage")
        }
    };
    let bits = setup
        .pixmap_formats
        .iter()
        .find(|f| f.depth == depth)
        .map(|f| f.bits_per_pixel);
    if bits != Some(32) || setup.image_byte_order != ImageOrder::LSB_FIRST {
        return Err("unsupported X11 pixel format".into());
    }
    if pixels.len() != len {
        return Err("unexpected X11 image size".into());
    }
    // Little-endian 32-bit pixels are B, G, R, X: the server's buffer is the image, once
    // its padding byte is made opaque.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel[3] = 255;
    }
    let image = Image {
        width: width as u32,
        height: height as u32,
        pixels,
        left: 0,
        top: 0,
    };
    Ok((image, transfer))
}

/// The root window written by the server into a shared file (MIT-SHM 1.2): its depth and
/// pixels. An error when the server lacks the extension or the version.
fn shared(
    connection: &RustConnection,
    window: Window,
    width: u16,
    height: u16,
    len: usize,
) -> Result<(u8, Vec<u8>), Box<dyn Error>> {
    connection
        .extension_information(shm::X11_EXTENSION_NAME)?
        .ok_or("no MIT-SHM")?;
    let version = connection.shm_query_version()?.reply()?;
    if (version.major_version, version.minor_version) < (1, 2) {
        return Err("MIT-SHM without file descriptors".into());
    }
    let file = crate::shm_file::create(len as u64)?;
    let segment = connection.generate_id()?;
    connection
        .shm_attach_fd(segment, OwnedFd::from(file.try_clone()?), false)?
        .check()?;
    let reply = connection
        .shm_get_image(
            window,
            0,
            0,
            width,
            height,
            !0,
            ImageFormat::Z_PIXMAP.into(),
            segment,
            0,
        )
        .map(|cookie| cookie.reply());
    connection.shm_detach(segment)?;
    let reply = reply??;
    if reply.size as usize != len {
        return Err("unexpected MIT-SHM image size".into());
    }
    Ok((reply.depth, crate::shm_file::read(&file, len)?))
}
