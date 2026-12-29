//! Independent private nested protocol smoke: inspect the keymap and repeat
//! info actually delivered over wl_keyboard, then test XKB group switching.
use smithay::input::keyboard::xkb;
use std::{fs::File, io::Read};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    protocol::{wl_keyboard, wl_registry, wl_seat},
};

#[derive(Default)]
struct State {
    keymap: Option<String>,
    repeat: Option<(i32, i32)>,
}
impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        _: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
            && interface == "wl_seat"
        {
            let seat: wl_seat::WlSeat = registry.bind(name, version.min(8), queue, ());
            seat.get_keyboard(queue, ());
        }
    }
}
delegate_noop!(State:ignore wl_seat::WlSeat);
impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Keymap { format, fd, size } => {
                assert_eq!(
                    format,
                    wayland_client::WEnum::Value(wl_keyboard::KeymapFormat::XkbV1)
                );
                assert!(size > 0 && size <= 1024 * 1024);
                let mut bytes = Vec::new();
                File::from(fd)
                    .take(u64::from(size))
                    .read_to_end(&mut bytes)
                    .unwrap();
                assert_eq!(bytes.len(), size as usize);
                assert_eq!(bytes.pop(), Some(0));
                state.keymap = Some(String::from_utf8(bytes).unwrap());
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => state.repeat = Some((rate, delay)),
            _ => {}
        }
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(std::env::var("BD_INPUT_FIXTURE").as_deref(), Ok("private"));
    assert_eq!(
        std::env::var("WAYLAND_DISPLAY").as_deref(),
        Ok("bd-dragon-1")
    );
    assert!(std::env::var_os("WAYLAND_SOCKET").is_none());
    assert!(std::env::var("XDG_RUNTIME_DIR")?.starts_with("/tmp/bd-input-smoke."));
    let connection = Connection::connect_to_env()?;
    let mut queue = connection.new_event_queue::<State>();
    connection.display().get_registry(&queue.handle(), ());
    let mut state = State::default();
    queue.roundtrip(&mut state)?;
    queue.roundtrip(&mut state)?;
    assert_eq!(state.repeat, Some((37, 450)));
    let context = xkb::Context::new(xkb::CONTEXT_NO_ENVIRONMENT_NAMES);
    let keymap = xkb::Keymap::new_from_string(
        &context,
        state.keymap.take().expect("wl_keyboard.keymap"),
        xkb::KEYMAP_FORMAT_TEXT_V1,
        0,
    )
    .expect("valid keymap");
    assert_eq!(keymap.num_layouts(), 2);
    assert!(keymap.layout_get_name(0).contains("Dvorak"));
    assert!(keymap.layout_get_name(1).contains("German"));
    let mut xkb_state = xkb::State::new(&keymap);
    assert_eq!(xkb_state.serialize_layout(xkb::STATE_LAYOUT_EFFECTIVE), 0);
    for (key, direction) in [
        (64, xkb::KeyDirection::Down),
        (50, xkb::KeyDirection::Down),
        (50, xkb::KeyDirection::Up),
        (64, xkb::KeyDirection::Up),
    ] {
        xkb_state.update_key(xkb::Keycode::new(key), direction);
    }
    assert_eq!(xkb_state.serialize_layout(xkb::STATE_LAYOUT_EFFECTIVE), 1);
    assert_eq!(
        xkb_state.key_get_one_sym(xkb::Keycode::new(29)).raw(),
        xkb::keysyms::KEY_z
    );
    println!(
        "PASS actual wl_keyboard keymap, Dvorak/German groups, Alt+Shift group change and 37 Hz/450 ms repeat"
    );
    Ok(())
}
