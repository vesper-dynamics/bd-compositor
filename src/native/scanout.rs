//! Native GPU ownership and scanout. No direct opens outside the libseat session.
use crate::server::Server;
use smithay::{
    backend::{
        allocator::{
            Format, Fourcc,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{DrmDevice, DrmDeviceFd, DrmDeviceNotifier, GbmBufferedSurface, VrrSupport},
        egl::{EGLContext, EGLDisplay},
        renderer::{Bind, gles::GlesRenderer},
        session::{Session, libseat::LibSeatSession},
        udev::UdevBackend,
    },
    reexports::{
        drm::control::{Device, Mode, connector, crtc},
        rustix::fs::OFlags,
    },
    utils::{DeviceFd, IsAlive, Transform},
};
use std::path::Path;

type Buffer = GbmBufferedSurface<GbmAllocator<DrmDeviceFd>, ()>;
type OutputChoice = (connector::Handle, crtc::Handle, Mode, String);

// Inspect read-only kernel connector status before acquiring the one card.
// Never open every GPU just to find a connected monitor.
fn card_has_output(sysfs: &Path, card: &Path, requested: Option<&str>) -> bool {
    let Some(name) = card.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let prefix = format!("{name}-");
    let Ok(entries) = std::fs::read_dir(sysfs) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let filename = entry.file_name();
        let Some(connector) = filename.to_str().and_then(|n| n.strip_prefix(&prefix)) else {
            return false;
        };
        !connector.starts_with("Writeback-")
            && requested.is_none_or(|n| n == connector)
            && std::fs::read_to_string(entry.path().join("status"))
                .is_ok_and(|status| status.trim() == "connected")
    })
}

pub(super) struct Scanout {
    buffer: Option<Buffer>,
    pub renderer: GlesRenderer,
    gbm: GbmDevice<DrmDeviceFd>,
    pub drm: DrmDevice,
    formats: Vec<Format>,
    pub mode: Mode,
    pub connector: connector::Handle,
    pub crtc: crtc::Handle,
    pub name: String,
    pub size_mm: (i32, i32),
    pub pending: bool,
    vrr: bool,
}

fn find_output(
    fd: &DrmDeviceFd,
    requested: Option<&str>,
    mode_request: Option<super::modes::RequestedMode>,
) -> Result<Option<OutputChoice>, Box<dyn std::error::Error>> {
    let resources = fd.resource_handles()?;
    for &handle in resources.connectors() {
        let info = fd.get_connector(handle, true)?;
        let name = format!("{}-{}", info.interface().as_str(), info.interface_id());
        if info.state() != connector::State::Connected
            || name.starts_with("Writeback-")
            || requested.is_some_and(|n| n != name)
        {
            continue;
        }
        let Some(mode) = super::modes::select(info.modes(), mode_request) else {
            continue;
        };
        let mut encoders = info.encoders().to_vec();
        if let Some(current) = info.current_encoder() {
            encoders.retain(|e| *e != current);
            encoders.insert(0, current);
        }
        for encoder in encoders {
            let encoder = fd.get_encoder(encoder)?;
            let possible = resources.filter_crtcs(encoder.possible_crtcs());
            if let Some(crtc) = encoder
                .crtc()
                .filter(|c| possible.contains(c))
                .or_else(|| possible.first().copied())
            {
                return Ok(Some((handle, crtc, mode, name)));
            }
        }
    }
    Ok(None)
}

impl Scanout {
    pub fn open(
        session: &mut LibSeatSession,
        udev: &UdevBackend,
        device: Option<&Path>,
        connector: Option<&str>,
        mode_request: Option<super::modes::RequestedMode>,
        vrr: bool,
    ) -> Result<(Self, DrmDeviceNotifier), Box<dyn std::error::Error>> {
        let mut paths: Vec<_> = udev
            .device_list()
            .map(|(_, path)| path.to_owned())
            .collect();
        paths.sort();
        if let Some(path) = device {
            if !paths.iter().any(|p| p == path) {
                return Err("requested DRM card is not on this seat".into());
            }
            paths.retain(|p| p == path);
        }
        let primary = smithay::backend::udev::primary_gpu(session.seat())?;
        paths.sort_by_key(|p| Some(p) != primary.as_ref());
        let path = paths
            .into_iter()
            .find(|p| card_has_output(Path::new("/sys/class/drm"), p, connector))
            .ok_or("No connected DRM output on this seat (check --device and --connector)")?;
        let fd = DrmDeviceFd::new(DeviceFd::from(
            session.open(&path, OFlags::RDWR | OFlags::CLOEXEC | OFlags::NONBLOCK)?,
        ));
        let (connector, crtc, mode, name) = find_output(&fd, connector, mode_request)?
            .ok_or(if mode_request.is_some() { "Requested --mode is not advertised by the selected connected output or has no usable CRTC" } else { "Selected card has no usable connector, mode and CRTC" })?;
        let size_mm = fd
            .get_connector(connector, false)?
            .size()
            .map(|(w, h)| (w as i32, h as i32))
            .unwrap_or_default();
        let gbm = GbmDevice::new(fd.clone())?;
        let (renderer, formats) = renderer(&gbm)?;
        let (drm, notifier) = DrmDevice::new(fd, true)?;
        let mut scanout = Self {
            drm,
            gbm,
            formats,
            renderer,
            mode,
            connector,
            crtc,
            name,
            size_mm,
            buffer: None,
            pending: false,
            vrr,
        };
        scanout.rebuild()?;
        eprintln!("Native output on {}: {}", path.display(), scanout.name);
        Ok((scanout, notifier))
    }

    pub fn rebuild(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        if !self.connected()? {
            return Err("Native output disconnected; exit and restart on another output".into());
        }
        let surface = self
            .drm
            .create_surface(self.crtc, self.mode, &[self.connector])?;
        let allocator = GbmAllocator::new(
            self.gbm.clone(),
            GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
        );
        let buffer = GbmBufferedSurface::new(
            surface,
            allocator,
            &[Fourcc::Argb8888, Fourcc::Xrgb8888],
            self.formats.iter().copied(),
        )?;
        if self.vrr {
            if matches!(
                buffer.vrr_supported(self.connector)?,
                VrrSupport::NotSupported
            ) {
                return Err(
                    "Requested --vrr on, but selected connector/CRTC does not support VRR".into(),
                );
            }
            buffer.use_vrr(true)?;
        }
        self.buffer = Some(buffer);
        self.pending = false;
        Ok(())
    }

    pub fn connected(&self) -> Result<bool, Box<dyn std::error::Error>> {
        let info = self.drm.device_fd().get_connector(self.connector, true)?;
        Ok(info.state() == connector::State::Connected && info.modes().contains(&self.mode))
    }

    pub fn pause(&mut self) {
        self.drm.pause();
        self.buffer = None;
        self.pending = false;
    }

    pub fn resume(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        self.drm.activate(true)?;
        self.rebuild()
    }

    pub fn presented(&mut self, crtc: crtc::Handle) -> Result<bool, Box<dyn std::error::Error>> {
        if crtc != self.crtc {
            return Ok(false);
        }
        let Some(buffer) = self.buffer.as_mut() else {
            return Ok(false);
        };
        let presented = buffer.frame_submitted()?.is_some();
        if presented {
            self.pending = false;
        }
        Ok(presented)
    }

    pub fn draw(&mut self, server: &Server) -> Result<(), Box<dyn std::error::Error>> {
        let Some(buffer) = self.buffer.as_mut() else {
            return Ok(());
        };
        let (mut dmabuf, _) = buffer.next_buffer()?;
        let (w, h) = self.mode.size();
        let cursor = match &server.cursor {
            _ if server.pointer_locked() => smithay::input::pointer::CursorImageStatus::Hidden,
            smithay::input::pointer::CursorImageStatus::Surface(surface) if !surface.alive() => {
                smithay::input::pointer::CursorImageStatus::default_named()
            }
            cursor => cursor.clone(),
        };
        let sync = {
            let mut target = self.renderer.bind(&mut dmabuf)?;
            crate::scene::render(
                server,
                &mut self.renderer,
                &mut target,
                (i32::from(w), i32::from(h)).into(),
                crate::scene::SceneOptions {
                    transform: Transform::Normal,
                    cursor: &cursor,
                    draw_named_cursor: true,
                    draw_drag_icon: true,
                },
            )?
        };
        // Complete GPU writes before handing the buffer to KMS.
        sync.wait()?;
        buffer.queue_buffer(None, None, ())?;
        self.pending = true;
        Ok(())
    }
}

// Smithay's EGL constructors require a single owning renderer/context thread.
// The GBM clone keeps the native device valid for EGL's entire lifetime. The
// context is newly constructed here, never shared with another thread or API.
#[allow(unsafe_code)]
fn renderer(
    gbm: &GbmDevice<DrmDeviceFd>,
) -> Result<(GlesRenderer, Vec<Format>), Box<dyn std::error::Error>> {
    let display = unsafe { EGLDisplay::new(gbm.clone())? };
    let formats = display.dmabuf_render_formats().iter().copied().collect();
    let context = EGLContext::new(&display)?;
    let renderer = unsafe { GlesRenderer::new(context)? };
    Ok((renderer, formats))
}

#[test]
fn discovers_only_matching_connected_display() {
    let sysfs = std::env::temp_dir().join(format!(
        "bd-card-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    for (name, status) in [
        ("card1-DP-2", "disconnected"),
        ("card1-DP-3", "connected"),
        ("card2-Writeback-1", "connected"),
    ] {
        let path = sysfs.join(name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("status"), status).unwrap();
    }
    assert!(card_has_output(&sysfs, Path::new("/dev/dri/card1"), None));
    assert!(card_has_output(
        &sysfs,
        Path::new("/dev/dri/card1"),
        Some("DP-3")
    ));
    assert!(!card_has_output(
        &sysfs,
        Path::new("/dev/dri/card1"),
        Some("DP-2")
    ));
    assert!(!card_has_output(&sysfs, Path::new("/dev/dri/card2"), None));
    std::fs::remove_dir_all(sysfs).unwrap();
}
