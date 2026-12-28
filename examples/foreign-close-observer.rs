//! Independent foreign task observer for the private XWayland smoke only.
use std::io::{self, Write};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, protocol::wl_registry};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1 as handle, ext_foreign_toplevel_list_v1 as list,
};
#[derive(Default)]
struct State {
    bound: bool,
    target: Option<wayland_client::backend::ObjectId>,
    closed: usize,
}
impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        s: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
            && interface == "ext_foreign_toplevel_list_v1"
        {
            let _: list::ExtForeignToplevelListV1 = registry.bind(name, version.min(1), q, ());
            s.bound = true;
        }
    }
}
impl Dispatch<list::ExtForeignToplevelListV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &list::ExtForeignToplevelListV1,
        _: list::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
    wayland_client::event_created_child!(State,list::ExtForeignToplevelListV1,[0 => (handle::ExtForeignToplevelHandleV1, ())]);
}
impl Dispatch<handle::ExtForeignToplevelHandleV1, ()> for State {
    fn event(
        s: &mut Self,
        proxy: &handle::ExtForeignToplevelHandleV1,
        event: handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            handle::Event::Title { title } if title == "BD-X11-Smoke" => {
                if let Some(previous) = &s.target {
                    assert_eq!(*previous, proxy.id());
                } else {
                    s.target = Some(proxy.id());
                    println!("MAPPED");
                    io::stdout().flush().unwrap();
                }
            }
            handle::Event::Closed => {
                if s.target.as_ref() == Some(&proxy.id()) {
                    s.closed += 1;
                }
                proxy.destroy();
            }
            _ => {}
        }
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(
        std::env::var("WAYLAND_DISPLAY").as_deref(),
        Ok("bd-dragon-1")
    );
    assert!(std::env::var_os("WAYLAND_SOCKET").is_none());
    assert!(std::env::var("XDG_RUNTIME_DIR")?.starts_with("/tmp/bd-xwayland-smoke."));
    let c = Connection::connect_to_env()?;
    let mut q = c.new_event_queue::<State>();
    c.display().get_registry(&q.handle(), ());
    let mut state = State::default();
    q.roundtrip(&mut state)?;
    assert!(state.bound);
    q.roundtrip(&mut state)?;
    println!("READY");
    io::stdout().flush()?;
    while state.closed == 0 {
        q.blocking_dispatch(&mut state)?;
    }
    q.roundtrip(&mut state)?;
    assert_eq!(state.closed, 1);
    println!("PASS independent XWayland task observer received Closed once");
    Ok(())
}
