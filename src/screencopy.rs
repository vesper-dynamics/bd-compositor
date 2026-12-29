//! Explicit opt-in, one-shot wlr-screencopy v1 for this compositor's scene only.
//! No host capture, disk writes, background capture, or clipboard access.
use crate::server::Server;
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, ExportMem, Offscreen,
            gles::{GlesRenderbuffer, GlesRenderer},
        },
    },
    input::pointer::CursorImageStatus,
    output::Output,
    reexports::{
        wayland_protocols_wlr::screencopy::v1::server::{
            zwlr_screencopy_frame_v1 as frame, zwlr_screencopy_manager_v1 as manager,
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
            protocol::{wl_buffer::WlBuffer, wl_shm},
        },
    },
    utils::{IsAlive, Logical, Physical, Rectangle, Size, Transform},
    wayland::shm::{BufferData, with_buffer_contents, with_buffer_contents_mut},
};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const MAX_BYTES: usize = 64 * 1024 * 1024;
const MIN_INTERVAL: Duration = Duration::from_millis(100);
type Region = Rectangle<i32, Physical>;

pub(crate) struct FrameData {
    region: Option<Region>,
    geometry: CaptureGeometry,
    cursor: bool,
    used: AtomicBool,
}
struct Pending {
    frame: frame::ZwlrScreencopyFrameV1,
    buffer: WlBuffer,
}
pub(crate) struct CaptureState {
    queued: Option<Pending>,
    last: Option<Instant>,
    start: Instant,
}
impl Default for CaptureState {
    fn default() -> Self {
        Self {
            queued: None,
            last: None,
            start: Instant::now(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CaptureGeometry {
    logical: Size<i32, Logical>,
    physical: Size<i32, Physical>,
    scale_120: u32,
}
fn region_for(
    geometry: CaptureGeometry,
    requested: Option<(i32, i32, i32, i32)>,
) -> Option<Region> {
    let physical = geometry.physical;
    let logical = geometry.logical;
    if physical.w <= 0
        || physical.h <= 0
        || logical.w <= 0
        || logical.h <= 0
        || geometry.scale_120 == 0
        || bytes(physical.w, physical.h)? > MAX_BYTES
    {
        return None;
    }
    if requested.is_none() {
        return Some(Rectangle::from_size(physical));
    }
    let (x, y, w, h) = requested?;
    if w <= 0 || h <= 0 {
        return None;
    }
    let left = i64::from(x).max(0);
    let top = i64::from(y).max(0);
    let right = (i64::from(x) + i64::from(w)).min(i64::from(logical.w));
    let bottom = (i64::from(y) + i64::from(h)).min(i64::from(logical.h));
    if right <= left || bottom <= top {
        return None;
    }
    // Convert both clipped logical endpoints once. Adjacent crops share an
    // identical rounded boundary; clamp the last partial logical pixel to
    // the true framebuffer extents.
    let edge = |value: i64, maximum: i32| {
        ((value * i64::from(geometry.scale_120) + 60) / 120).clamp(0, i64::from(maximum)) as i32
    };
    let l = edge(left, physical.w);
    let t = edge(top, physical.h);
    // xdg-output rounds logical extents to nearest; the outermost partial
    // pixel strip still belongs to the physical output at that boundary.
    let r = if right == i64::from(logical.w) {
        physical.w
    } else {
        edge(right, physical.w)
    };
    let b = if bottom == i64::from(logical.h) {
        physical.h
    } else {
        edge(bottom, physical.h)
    };
    (l < r && t < b).then_some(Rectangle::new((l, t).into(), (r - l, b - t).into()))
}
fn bytes(w: i32, h: i32) -> Option<usize> {
    usize::try_from(w)
        .ok()?
        .checked_mul(usize::try_from(h).ok()?)?
        .checked_mul(4)
}
fn buffer_range(
    data: BufferData,
    pool_len: usize,
    region: Region,
) -> Option<std::ops::Range<usize>> {
    if data.format != wl_shm::Format::Argb8888
        || data.width != region.size.w
        || data.height != region.size.h
        || data.stride != region.size.w.checked_mul(4)?
    {
        return None;
    }
    let offset = usize::try_from(data.offset).ok()?;
    let end = offset.checked_add(bytes(data.width, data.height)?)?;
    (end <= pool_len).then_some(offset..end)
}
fn current_geometry(server: &Server) -> CaptureGeometry {
    CaptureGeometry {
        logical: server
            .logical_output_geometry()
            .map(|r| r.size)
            .unwrap_or_default(),
        physical: server
            .output
            .current_mode()
            .map(|mode| mode.size)
            .unwrap_or_default(),
        scale_120: (server.output.current_scale().fractional_scale() * 120.).round() as u32,
    }
}

impl Server {
    pub(crate) fn enable_screencopy(&self) {
        self.dh
            .create_global::<Self, manager::ZwlrScreencopyManagerV1, _>(1, ());
    }
    pub(crate) fn fail_pending_capture(&mut self) {
        if let Some(pending) = self.capture.queued.take()
            && pending.frame.is_alive()
        {
            pending.frame.failed();
        }
    }
    pub(crate) fn capture_pending(&mut self, renderer: &mut GlesRenderer) {
        let Some(pending) = self.capture.queued.take() else {
            return;
        };
        if !pending.frame.is_alive() || !pending.buffer.is_alive() {
            return;
        }
        let Some(data) = pending.frame.data::<FrameData>() else {
            return;
        };
        let Some(region) = data.region else {
            pending.frame.failed();
            return;
        };
        if self.lock.active() || current_geometry(self) != data.geometry {
            pending.frame.failed();
            return;
        }
        self.capture.last = Some(Instant::now());
        let result = render_capture(self, renderer, data, region, &pending.buffer);
        if result.is_ok() {
            let timestamp = self.capture.start.elapsed();
            let seconds = timestamp.as_secs();
            pending.frame.flags(frame::Flags::empty());
            pending.frame.ready(
                (seconds >> 32) as u32,
                seconds as u32,
                timestamp.subsec_nanos(),
            );
        } else {
            pending.frame.failed();
        }
    }
}

impl GlobalDispatch<manager::ZwlrScreencopyManagerV1, ()> for Server {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<manager::ZwlrScreencopyManagerV1>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(resource, ());
    }
}
impl Dispatch<manager::ZwlrScreencopyManagerV1, ()> for Server {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &manager::ZwlrScreencopyManagerV1,
        request: manager::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        use manager::Request::*;
        let (new, cursor, output, requested) = match request {
            CaptureOutput {
                frame,
                overlay_cursor,
                output,
            } => (frame, overlay_cursor, output, None),
            CaptureOutputRegion {
                frame,
                overlay_cursor,
                output,
                x,
                y,
                width,
                height,
            } => (frame, overlay_cursor, output, Some((x, y, width, height))),
            Destroy => return,
            _ => return,
        };
        let geometry = current_geometry(state);
        let selected = (!state.lock.active()
            && Output::from_resource(&output).as_ref() == Some(&state.output))
        .then(|| region_for(geometry, requested))
        .flatten();
        let resource = init.init(
            new,
            FrameData {
                region: selected,
                geometry,
                cursor: cursor == 1,
                used: AtomicBool::new(false),
            },
        );
        if let Some(region) = selected {
            resource.buffer(
                wl_shm::Format::Argb8888,
                region.size.w as u32,
                region.size.h as u32,
                (region.size.w * 4) as u32,
            );
        } else {
            resource.failed();
        }
    }
}
impl Dispatch<frame::ZwlrScreencopyFrameV1, FrameData> for Server {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &frame::ZwlrScreencopyFrameV1,
        request: frame::Request,
        data: &FrameData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        match request {
            frame::Request::Copy { buffer } => {
                if data.used.swap(true, Ordering::Relaxed) {
                    resource.post_error(frame::Error::AlreadyUsed, "Capture frame already used");
                    return;
                }
                let Some(region) = data.region else {
                    resource.failed();
                    return;
                };
                if !with_buffer_contents(&buffer, |_, len, info| {
                    buffer_range(info, len, region).is_some()
                })
                .unwrap_or(false)
                {
                    resource.post_error(
                        frame::Error::InvalidBuffer,
                        "Capture requires exact ARGB8888 shared-memory dimensions and stride",
                    );
                    return;
                }
                if state.capture.queued.is_some()
                    || state
                        .capture
                        .last
                        .is_some_and(|last| last.elapsed() < MIN_INTERVAL)
                {
                    resource.failed();
                    return;
                }
                state.capture.queued = Some(Pending {
                    frame: resource.clone(),
                    buffer,
                });
            }
            frame::Request::Destroy
                if state
                    .capture
                    .queued
                    .as_ref()
                    .is_some_and(|p| &p.frame == resource) =>
            {
                state.capture.queued = None;
            }
            _ => {}
        }
    }
}

fn render_capture(
    server: &Server,
    renderer: &mut GlesRenderer,
    data: &FrameData,
    region: Region,
    buffer: &WlBuffer,
) -> Result<(), Box<dyn std::error::Error>> {
    let size = data.geometry.physical;
    let mut offscreen: GlesRenderbuffer =
        renderer.create_buffer(Fourcc::Argb8888, (size.w, size.h).into())?;
    let mut target = renderer.bind(&mut offscreen)?;
    let cursor = match (&server.cursor, data.cursor) {
        (_, false) => CursorImageStatus::Hidden,
        (_, true) if server.pointer_locked() => CursorImageStatus::Hidden,
        (CursorImageStatus::Surface(surface), true) if !surface.alive() => {
            CursorImageStatus::default_named()
        }
        (status, true) => status.clone(),
    };
    let sync = crate::scene::render(
        server,
        renderer,
        &mut target,
        size,
        crate::scene::SceneOptions {
            transform: Transform::Normal,
            cursor: &cursor,
            draw_named_cursor: data.cursor,
            draw_drag_icon: data.cursor,
        },
    )?;
    sync.wait()?;
    // Normal transform into an offscreen GLES target uses scene top-left
    // coordinates; read the full target once, then crop without exposing any
    // bytes outside the requested clipped region.
    let mapping = renderer.copy_framebuffer(
        &target,
        Rectangle::from_size((size.w, size.h).into()),
        Fourcc::Argb8888,
    )?;
    let pixels = renderer.map_texture(&mapping)?;
    if Some(pixels.len()) != bytes(size.w, size.h) {
        return Err("Unexpected capture mapping size".into());
    }
    let mut cropped =
        Vec::with_capacity(bytes(region.size.w, region.size.h).ok_or("Invalid capture extent")?);
    for y in region.loc.y..region.loc.y + region.size.h {
        let start = ((y * size.w + region.loc.x) * 4) as usize;
        cropped.extend_from_slice(&pixels[start..start + (region.size.w * 4) as usize]);
    }
    write_shm(buffer, region, &cropped)
}

// Safe boundaries: Smithay supplies a checked, writable mapping and SIGBUS
// protection for truncated client SHM. Validate offset, stride, size and pool
// length again before copying only our independently owned pixel slice.
#[allow(unsafe_code)]
fn write_shm(
    buffer: &WlBuffer,
    region: Region,
    pixels: &[u8],
) -> Result<(), Box<dyn std::error::Error>> {
    let ok = with_buffer_contents_mut(buffer, |ptr, len, data| {
        let Some(range) = buffer_range(data, len, region) else {
            return false;
        };
        if range.len() != pixels.len() {
            return false;
        }
        // SAFETY: range is within Smithay's mapped client pool; pixels is from a
        // separate allocation and cannot alias client shared memory.
        unsafe {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), ptr.add(range.start), range.len());
        }
        true
    })?;
    if ok {
        Ok(())
    } else {
        Err("Capture buffer changed or invalid".into())
    }
}
#[test]
fn capture_clips_and_rejects_overflow() {
    let size = CaptureGeometry {
        logical: (3440, 1440).into(),
        physical: (3440, 1440).into(),
        scale_120: 120,
    };
    assert_eq!(
        region_for(size, Some((-10, -20, 100, 100))).unwrap(),
        Rectangle::new((0, 0).into(), (90, 80).into())
    );
    assert!(region_for(size, Some((i32::MAX, 0, i32::MAX, 20))).is_none());
    assert!(region_for(size, Some((0, 0, -1, 10))).is_none());
    assert!(
        region_for(
            CaptureGeometry {
                logical: (32768, 32768).into(),
                physical: (32768, 32768).into(),
                scale_120: 120
            },
            None
        )
        .is_none()
    );
}

#[test]
fn validates_exact_buffer_attributes_and_bounds() {
    let region = Rectangle::new((0, 0).into(), (80, 60).into());
    let good = BufferData {
        offset: 16,
        width: 80,
        height: 60,
        stride: 320,
        format: wl_shm::Format::Argb8888,
    };
    assert_eq!(buffer_range(good, 19216, region), Some(16..19216));
    assert!(buffer_range(good, 19215, region).is_none());
    assert!(
        buffer_range(
            BufferData {
                stride: 324,
                ..good
            },
            30000,
            region
        )
        .is_none()
    );
    assert!(buffer_range(BufferData { offset: -1, ..good }, 30000, region).is_none());
    assert!(
        buffer_range(
            BufferData {
                format: wl_shm::Format::Xrgb8888,
                ..good
            },
            30000,
            region
        )
        .is_none()
    );
}

#[test]
fn scaled_capture_has_physical_geometry_and_shared_edges() {
    let geometry = CaptureGeometry {
        logical: (1024, 611).into(),
        physical: (1280, 764).into(),
        scale_120: 150,
    };
    assert_eq!(
        region_for(geometry, None).unwrap(),
        Rectangle::from_size((1280, 764).into())
    );
    assert_eq!(
        region_for(geometry, Some((0, 0, 80, 60))).unwrap().size,
        (100, 75).into()
    );
    assert_eq!(
        region_for(geometry, Some((-5, -5, 85, 65))).unwrap().size,
        (100, 75).into()
    );
    assert!(region_for(geometry, Some((1023, 611, 10, 10))).is_none());
    assert_eq!(
        region_for(geometry, Some((1023, 610, 10, 10))).unwrap(),
        Rectangle::new((1279, 763).into(), (1, 1).into())
    );
    let odd = CaptureGeometry {
        logical: (255, 255).into(),
        physical: (766, 766).into(),
        scale_120: 360,
    };
    assert_eq!(
        region_for(odd, Some((0, 0, 255, 255))).unwrap().size,
        (766, 766).into()
    );
}
