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
    protocol::{wl_buffer, wl_compositor, wl_output, wl_registry, wl_shm, wl_shm_pool, wl_surface},
};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1 as frame, zwlr_screencopy_manager_v1 as manager,
};
#[derive(Default)]
struct State {
    globals: BTreeMap<String, (u32, u32)>,
    configured: bool,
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
delegate_noop!(State:ignore wl_surface::WlSurface);
delegate_noop!(State:ignore wl_output::WlOutput);
delegate_noop!(State:ignore wl_shm::WlShm);
delegate_noop!(State:ignore wl_shm_pool::WlShmPool);
delegate_noop!(State:ignore wl_buffer::WlBuffer);
delegate_noop!(State:ignore xdg_toplevel::XdgToplevel);
delegate_noop!(State:ignore manager::ZwlrScreencopyManagerV1);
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
    let xdg = shell.get_xdg_surface(&surface, &qh, ());
    let _top = xdg.get_toplevel(&qh, ());
    surface.commit();
    queue.roundtrip(&mut state).unwrap();
    assert!(state.configured);
    let mut image = private_file(80 * 60 * 4);
    // Top half red, bottom half blue, native-endian ARGB words.
    let mut pixels = Vec::new();
    for y in 0..60 {
        for _ in 0..80 {
            pixels.extend_from_slice(
                &(if y < 30 { 0xffff0000u32 } else { 0xff0000ffu32 }).to_ne_bytes(),
            );
        }
    }
    image.write_all(&pixels).unwrap();
    let pool = shm.create_pool(image.as_fd(), 80 * 60 * 4, &qh, ());
    let window = pool.create_buffer(0, 80, 60, 320, wl_shm::Format::Argb8888, &qh, ());
    surface.attach(Some(&window), 0, 0);
    surface.damage(0, 0, 80, 60);
    surface.commit();
    queue.roundtrip(&mut state).unwrap();
    let frame = manager.capture_output_region(0, &output, -5, -5, 85, 65, &qh, ());
    queue.roundtrip(&mut state).unwrap();
    assert_eq!(state.buffer, Some((80, 60, 320)));
    let mut screenshot = private_file(80 * 60 * 4);
    let pool = shm.create_pool(screenshot.as_fd(), 80 * 60 * 4, &qh, ());
    let target = pool.create_buffer(0, 80, 60, 320, wl_shm::Format::Argb8888, &qh, ());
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
            read[(y * 80 + x) * 4..(y * 80 + x + 1) * 4]
                .try_into()
                .unwrap(),
        )
    };
    assert_eq!(pixel(40, 10), 0xffff0000, "top should be red");
    assert_eq!(pixel(40, 50), 0xff0000ff, "bottom should be blue");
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
        assert!(w >= 80 && h >= 60);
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
        (1..=200).contains(&changed),
        "cursor overlay must affect only the cursor pixels; got {changed}"
    );
    println!(
        "PASS real nested screencopy; full and cropped frames, exact colours, orientation and opt-in cursor"
    );
}
