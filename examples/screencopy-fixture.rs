//! Synthetic real-client screencopy smoke fixture. Only run inside the map's
//! temporary virtual KWin session, never on the user's existing display.
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    os::fd::AsFd,
    time::{SystemTime, UNIX_EPOCH},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    protocol::{
        wl_buffer, wl_compositor, wl_output, wl_region, wl_registry, wl_shm, wl_shm_pool,
        wl_surface,
    },
};
use wayland_protocols::{
    wp::{
        fractional_scale::v1::client::{
            wp_fractional_scale_manager_v1 as scale_manager, wp_fractional_scale_v1 as scale,
        },
        viewporter::client::{wp_viewport, wp_viewporter},
    },
    xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base},
};
use wayland_protocols_wlr::{
    layer_shell::v1::client::{
        zwlr_layer_shell_v1 as layer_shell, zwlr_layer_surface_v1 as layer_surface,
    },
    screencopy::v1::client::{
        zwlr_screencopy_frame_v1 as frame, zwlr_screencopy_manager_v1 as manager,
    },
};
#[derive(Default)]
struct State {
    globals: BTreeMap<String, (u32, u32)>,
    configured: bool,
    physical_output: Option<(u32, u32)>,
    preferred_scale: Option<u32>,
    buffer: Option<(u32, u32, u32)>,
    ready: bool,
    failed: bool,
    flags: Option<frame::Flags>,
}
impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            state.globals.insert(interface, (name, version));
        }
    }
}
delegate_noop!(State:ignore wl_compositor::WlCompositor);
delegate_noop!(State:ignore wl_region::WlRegion);
delegate_noop!(State:ignore layer_shell::ZwlrLayerShellV1);
impl Dispatch<layer_surface::ZwlrLayerSurfaceV1, ()> for State {
    fn event(
        _: &mut Self,
        role: &layer_surface::ZwlrLayerSurfaceV1,
        event: layer_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let layer_surface::Event::Configure { serial, .. } = event {
            role.ack_configure(serial);
        }
    }
}
delegate_noop!(State:ignore wl_surface::WlSurface);
impl Dispatch<wl_output::WlOutput, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Mode {
            flags: wayland_client::WEnum::Value(flags),
            width,
            height,
            ..
        } = event
            && flags.contains(wl_output::Mode::Current)
        {
            state.physical_output = Some((width as u32, height as u32));
        }
    }
}
delegate_noop!(State:ignore wl_shm::WlShm);
delegate_noop!(State:ignore wl_shm_pool::WlShmPool);
delegate_noop!(State:ignore wl_buffer::WlBuffer);
delegate_noop!(State:ignore xdg_toplevel::XdgToplevel);
delegate_noop!(State:ignore manager::ZwlrScreencopyManagerV1);
delegate_noop!(State:ignore scale_manager::WpFractionalScaleManagerV1);
delegate_noop!(State:ignore wp_viewporter::WpViewporter);
delegate_noop!(State:ignore wp_viewport::WpViewport);
impl Dispatch<scale::WpFractionalScaleV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &scale::WpFractionalScaleV1,
        event: scale::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let scale::Event::PreferredScale { scale } = event {
            state.preferred_scale = Some(scale);
        }
    }
}
impl Dispatch<xdg_wm_base::XdgWmBase, ()> for State {
    fn event(
        _: &mut Self,
        base: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            base.pong(serial);
        }
    }
}
impl Dispatch<xdg_surface::XdgSurface, ()> for State {
    fn event(
        state: &mut Self,
        surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
            state.configured = true;
        }
    }
}
impl Dispatch<frame::ZwlrScreencopyFrameV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &frame::ZwlrScreencopyFrameV1,
        event: frame::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            frame::Event::Buffer {
                format,
                width,
                height,
                stride,
            } => {
                assert_eq!(
                    format,
                    wayland_client::WEnum::Value(wl_shm::Format::Argb8888)
                );
                state.buffer = Some((width, height, stride));
            }
            frame::Event::Ready { .. } => state.ready = true,
            frame::Event::Failed => state.failed = true,
            frame::Event::Flags {
                flags: wayland_client::WEnum::Value(flags),
            } => state.flags = Some(flags),
            _ => {}
        }
    }
}
fn private_file(size: usize) -> File {
    let path = std::path::Path::new(&std::env::var("XDG_RUNTIME_DIR").unwrap()).join(format!(
        "capture-fixture-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let file = File::options()
        .create_new(true)
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    std::fs::remove_file(path).unwrap();
    file.set_len(size as u64).unwrap();
    file
}
fn main() {
    assert_eq!(
        std::env::var("BD_CAPTURE_FIXTURE").as_deref(),
        Ok("private")
    );
    assert_eq!(
        std::env::var("WAYLAND_DISPLAY").as_deref(),
        Ok("bd-dragon-1")
    );
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap();
    assert!(runtime.starts_with("/tmp/bd-capture-smoke."));
    let scale_120: u32 = std::env::var("BD_CAPTURE_SCALE_120")
        .ok()
        .map(|v| v.parse().unwrap())
        .unwrap_or(120);
    assert!(
        matches!(scale_120, 120 | 150),
        "explicit fixture scales only"
    );
    let scaled_pixel = |logical: u32| (logical * scale_120 + 60) / 120;
    let (crop_w, crop_h) = (scaled_pixel(80), scaled_pixel(60));
    let connection = Connection::connect_to_env().unwrap();
    let mut queue = connection.new_event_queue::<State>();
    let qh = queue.handle();
    let registry = connection.display().get_registry(&qh, ());
    let mut state = State::default();
    queue.roundtrip(&mut state).unwrap();
    macro_rules! bind {
        ($name:literal, $max:expr) => {{
            let (id, v) = state.globals[$name];
            registry.bind(id, v.min($max), &qh, ())
        }};
    }
    let compositor: wl_compositor::WlCompositor = bind!("wl_compositor", 4);
    let shm: wl_shm::WlShm = bind!("wl_shm", 1);
    let shell: xdg_wm_base::XdgWmBase = bind!("xdg_wm_base", 3);
    let output: wl_output::WlOutput = bind!("wl_output", 2);
    let manager: manager::ZwlrScreencopyManagerV1 = bind!("zwlr_screencopy_manager_v1", 1);
    let surface = compositor.create_surface(&qh, ());
    let scale_manager: scale_manager::WpFractionalScaleManagerV1 =
        bind!("wp_fractional_scale_manager_v1", 1);
    let viewporter: wp_viewporter::WpViewporter = bind!("wp_viewporter", 1);
    let _scale = scale_manager.get_fractional_scale(&surface, &qh, ());
    let viewport = viewporter.get_viewport(&surface, &qh, ());
    let xdg = shell.get_xdg_surface(&surface, &qh, ());
    let top = xdg.get_toplevel(&qh, ());
    surface.commit();
    queue.roundtrip(&mut state).unwrap();
    assert!(state.configured);
    assert_eq!(state.preferred_scale, Some(scale_120));
    let image_bytes = crop_w * crop_h * 4;
    let mut image = private_file(image_bytes as usize);
    // Top half red, bottom half blue, native-endian ARGB words.
    let mut pixels = Vec::new();
    for y in 0..crop_h {
        for _ in 0..crop_w {
            pixels.extend_from_slice(
                &(if y < scaled_pixel(30) {
                    0xffff0000u32
                } else {
                    0xff0000ffu32
                })
                .to_ne_bytes(),
            );
        }
    }
    image.write_all(&pixels).unwrap();
    let pool = shm.create_pool(image.as_fd(), image_bytes as i32, &qh, ());
    let window = pool.create_buffer(
        0,
        crop_w as i32,
        crop_h as i32,
        (crop_w * 4) as i32,
        wl_shm::Format::Argb8888,
        &qh,
        (),
    );
    viewport.set_destination(80, 60);
    surface.attach(Some(&window), 0, 0);
    surface.damage(0, 0, 80, 60);
    surface.commit();
    queue.roundtrip(&mut state).unwrap();
    let frame = manager.capture_output_region(0, &output, -5, -5, 85, 65, &qh, ());
    queue.roundtrip(&mut state).unwrap();
    assert_eq!(state.buffer, Some((crop_w, crop_h, crop_w * 4)));
    let crop_bytes = crop_w * crop_h * 4;
    let mut screenshot = private_file(crop_bytes as usize);
    let pool = shm.create_pool(screenshot.as_fd(), crop_bytes as i32, &qh, ());
    let target = pool.create_buffer(
        0,
        crop_w as i32,
        crop_h as i32,
        (crop_w * 4) as i32,
        wl_shm::Format::Argb8888,
        &qh,
        (),
    );
    frame.copy(&target);
    connection.flush().unwrap();
    while !state.ready && !state.failed {
        queue.blocking_dispatch(&mut state).unwrap();
    }
    assert!(state.ready, "capture failed");
    assert_eq!(state.flags, Some(frame::Flags::empty()));
    let mut read = Vec::new();
    screenshot.seek(SeekFrom::Start(0)).unwrap();
    screenshot.read_to_end(&mut read).unwrap();
    let pixel = |x: usize, y: usize| {
        u32::from_ne_bytes(
            read[(y * crop_w as usize + x) * 4..(y * crop_w as usize + x + 1) * 4]
                .try_into()
                .unwrap(),
        )
    };
    assert_eq!(
        pixel(scaled_pixel(40) as usize, scaled_pixel(10) as usize),
        0xffff0000,
        "top should be red"
    );
    assert_eq!(
        pixel(scaled_pixel(40) as usize, scaled_pixel(50) as usize),
        0xff0000ff,
        "bottom should be blue"
    );
    frame.destroy();
    // Full-output captures must differ only where the cursor is drawn.
    let mut results = Vec::new();
    for cursor in [0, 1] {
        std::thread::sleep(std::time::Duration::from_millis(120));
        state.buffer = None;
        state.ready = false;
        state.failed = false;
        state.flags = None;
        let next = manager.capture_output(cursor, &output, &qh, ());
        queue.roundtrip(&mut state).unwrap();
        let (w, h, stride) = state.buffer.unwrap();
        assert!(w >= crop_w && h >= crop_h);
        assert_eq!(
            Some((w, h)),
            state.physical_output,
            "full capture must match physical wl_output mode"
        );
        assert_eq!(stride, w * 4);
        let length = (stride * h) as usize;
        let mut file = private_file(length);
        let pool = shm.create_pool(file.as_fd(), length as i32, &qh, ());
        let buffer = pool.create_buffer(
            0,
            w as i32,
            h as i32,
            stride as i32,
            wl_shm::Format::Argb8888,
            &qh,
            (),
        );
        next.copy(&buffer);
        connection.flush().unwrap();
        while !state.ready && !state.failed {
            queue.blocking_dispatch(&mut state).unwrap();
        }
        assert!(state.ready);
        let mut pixels = Vec::new();
        file.seek(SeekFrom::Start(0)).unwrap();
        file.read_to_end(&mut pixels).unwrap();
        assert_eq!(pixels.len(), length);
        results.push(pixels);
        next.destroy();
    }
    let changed = results[0]
        .as_chunks::<4>()
        .0
        .iter()
        .zip(results[1].as_chunks::<4>().0.iter())
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        (1..=((200 * scale_120 * scale_120) / (120 * 120)) as usize).contains(&changed),
        "cursor overlay must affect only the cursor pixels; got {changed}"
    );
    println!(
        "PASS real nested screencopy; scale {scale_120}/120, physical full and cropped frames, exact colours, orientation and opt-in cursor"
    );
    if std::env::var("BD_CAPTURE_FULLSCREEN_OVERLAY").as_deref() == Ok("private") {
        let shell: layer_shell::ZwlrLayerShellV1 = bind!("zwlr_layer_shell_v1", 4);
        let mut layers = Vec::new();
        for (layer, anchor, colour) in [
            (
                layer_shell::Layer::Overlay,
                layer_surface::Anchor::Top | layer_surface::Anchor::Right,
                0xff00ff00u32,
            ),
            (
                layer_shell::Layer::Top,
                layer_surface::Anchor::Bottom | layer_surface::Anchor::Right,
                0xffffff00u32,
            ),
        ] {
            let root = compositor.create_surface(&qh, ());
            let role = shell.get_layer_surface(
                &root,
                Some(&output),
                layer,
                "synthetic-scene-test".into(),
                &qh,
                (),
            );
            role.set_anchor(anchor);
            role.set_size(40, 30);
            role.set_exclusive_zone(0);
            role.set_keyboard_interactivity(layer_surface::KeyboardInteractivity::None);
            let region = compositor.create_region(&qh, ());
            root.set_input_region(Some(&region));
            region.destroy();
            root.commit();
            queue.roundtrip(&mut state).unwrap();
            let mut file = private_file(40 * 30 * 4);
            for _ in 0..40 * 30 {
                file.write_all(&colour.to_ne_bytes()).unwrap();
            }
            let pool = shm.create_pool(file.as_fd(), 40 * 30 * 4, &qh, ());
            let buffer = pool.create_buffer(0, 40, 30, 40 * 4, wl_shm::Format::Argb8888, &qh, ());
            pool.destroy();
            root.attach(Some(&buffer), 0, 0);
            root.commit();
            queue.roundtrip(&mut state).unwrap();
            layers.push((root, role, buffer));
        }
        // Full capture helper with no cursor. The overlay must appear at its
        // actual arranged right edge; top layer is visible before fullscreen.
        let snap = |queue: &mut wayland_client::EventQueue<State>, state: &mut State| {
            std::thread::sleep(std::time::Duration::from_millis(125));
            state.buffer = None;
            state.ready = false;
            state.failed = false;
            let frame = manager.capture_output(0, &output, &qh, ());
            queue.roundtrip(state).unwrap();
            let (w, h, stride) = state.buffer.unwrap();
            let length = (stride * h) as usize;
            let mut file = private_file(length);
            let pool = shm.create_pool(file.as_fd(), length as i32, &qh, ());
            let buffer = pool.create_buffer(
                0,
                w as i32,
                h as i32,
                stride as i32,
                wl_shm::Format::Argb8888,
                &qh,
                (),
            );
            pool.destroy();
            frame.copy(&buffer);
            connection.flush().unwrap();
            while !state.ready && !state.failed {
                queue.blocking_dispatch(state).unwrap();
            }
            assert!(state.ready);
            let mut bytes = Vec::new();
            file.seek(SeekFrom::Start(0)).unwrap();
            file.read_to_end(&mut bytes).unwrap();
            let at = |x: u32, y: u32| {
                u32::from_ne_bytes(
                    bytes[((y * w + x) * 4) as usize..((y * w + x) * 4 + 4) as usize]
                        .try_into()
                        .unwrap(),
                )
            };
            frame.destroy();
            buffer.destroy();
            [
                at(w - scaled_pixel(20), scaled_pixel(15)),
                at(w - scaled_pixel(20), h - scaled_pixel(15)),
            ]
        };
        assert_eq!(snap(&mut queue, &mut state), [0xff00ff00, 0xffffff00]);
        top.set_fullscreen(None);
        queue.roundtrip(&mut state).unwrap();
        surface.commit();
        queue.roundtrip(&mut state).unwrap();
        let full = snap(&mut queue, &mut state);
        assert_eq!(
            full[0], 0xff00ff00,
            "overlay must remain visible over fullscreen"
        );
        assert_ne!(
            full[1], 0xffffff00,
            "top panel layer must be suppressed during fullscreen"
        );
        assert_eq!(full[1] & 0xff00_0000, 0xff00_0000);
        println!(
            "PASS actual arranged layers, passive fullscreen overlay visible and top layer hidden"
        );
        drop(layers);
    }
}
