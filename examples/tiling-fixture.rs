//! Independent SHM toplevel that honors compositor configure events. Only
//! runs under the private tiling smoke fixture; never a host application.
use smithay::reexports::rustix::fs::{MemfdFlags, memfd_create};
use std::{fs::File, io::Write, os::fd::AsFd};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    protocol::{wl_buffer, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_surface},
};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

#[derive(Default)]
struct State {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    wm: Option<xdg_wm_base::XdgWmBase>,
    pending: Option<(i32, i32)>,
    surface: Option<wl_surface::WlSurface>,
    buffer: Option<wl_buffer::WlBuffer>,
    color: u32,
}
impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        s: &mut Self,
        r: &wl_registry::WlRegistry,
        e: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = e
        {
            match interface.as_str() {
                "wl_compositor" => s.compositor = Some(r.bind(name, version.min(4), q, ())),
                "wl_shm" => s.shm = Some(r.bind(name, 1, q, ())),
                "xdg_wm_base" => s.wm = Some(r.bind(name, version.min(6), q, ())),
                _ => {}
            }
        }
    }
}
delegate_noop!(State:ignore wl_compositor::WlCompositor);
delegate_noop!(State:ignore wl_shm::WlShm);
delegate_noop!(State:ignore wl_shm_pool::WlShmPool);
delegate_noop!(State:ignore wl_buffer::WlBuffer);
delegate_noop!(State:ignore wl_surface::WlSurface);
impl Dispatch<xdg_wm_base::XdgWmBase, ()> for State {
    fn event(
        _: &mut Self,
        b: &xdg_wm_base::XdgWmBase,
        e: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = e {
            b.pong(serial);
        }
    }
}
impl Dispatch<xdg_toplevel::XdgToplevel, ()> for State {
    fn event(
        s: &mut Self,
        _: &xdg_toplevel::XdgToplevel,
        e: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_toplevel::Event::Configure { width, height, .. } = e {
            s.pending = Some((
                if width > 0 { width } else { 500 },
                if height > 0 { height } else { 420 },
            ));
        }
        if matches!(e, xdg_toplevel::Event::Close) {
            std::process::exit(0);
        }
    }
}
impl Dispatch<xdg_surface::XdgSurface, ()> for State {
    fn event(
        s: &mut Self,
        xdg: &xdg_surface::XdgSurface,
        e: xdg_surface::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = e {
            xdg.ack_configure(serial);
            let (w, h) = s.pending.take().unwrap_or((500, 420));
            assert!((1..=4096).contains(&w) && (1..=4096).contains(&h));
            let mut file =
                File::from(memfd_create("bd-tile-fixture", MemfdFlags::CLOEXEC).unwrap());
            let bytes = s.color.to_ne_bytes().repeat((w * h) as usize);
            file.write_all(&bytes).unwrap();
            let pool = s
                .shm
                .as_ref()
                .unwrap()
                .create_pool(file.as_fd(), w * h * 4, q, ());
            let buffer = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, q, ());
            pool.destroy();
            let surface = s.surface.as_ref().unwrap();
            xdg.set_window_geometry(0, 0, w, h);
            surface.attach(Some(&buffer), 0, 0);
            surface.damage_buffer(0, 0, w, h);
            surface.commit();
            if let Some(old) = s.buffer.replace(buffer) {
                old.destroy();
            }
            println!("COMMIT {w} {h}");
        }
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(std::env::var("BD_TILING_FIXTURE").as_deref(), Ok("private"));
    assert_eq!(
        std::env::var("WAYLAND_DISPLAY").as_deref(),
        Ok("bd-dragon-1")
    );
    assert!(std::env::var("XDG_RUNTIME_DIR")?.starts_with("/tmp/bd-tiling-smoke."));
    assert!(std::env::var_os("BD_CONTROL_TOKEN").is_none());
    let name = std::env::args().nth(1).unwrap();
    let connection = Connection::connect_to_env()?;
    let mut queue = connection.new_event_queue::<State>();
    let q = queue.handle();
    connection.display().get_registry(&q, ());
    let mut state = State {
        color: if name == "first" {
            0xffff0000
        } else {
            0xff0000ff
        },
        ..Default::default()
    };
    queue.roundtrip(&mut state)?;
    let surface = state.compositor.as_ref().unwrap().create_surface(&q, ());
    let role = state.wm.as_ref().unwrap().get_xdg_surface(&surface, &q, ());
    let top = role.get_toplevel(&q, ());
    top.set_title(name.clone());
    top.set_app_id(format!("bd.fixture.{name}"));
    top.set_min_size(480, 400);
    state.surface = Some(surface.clone());
    surface.commit();
    loop {
        queue.blocking_dispatch(&mut state)?;
    }
}
