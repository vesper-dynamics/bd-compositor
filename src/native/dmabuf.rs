//! Native DMA-BUF feedback for clients choosing a GPU allocation device.
//! The compositor already owns the selected card through libseat. Do not
//! open another card or guess which GPU is primary just to advertise feedback.
use super::scanout::Scanout;
use crate::server::Server;
use smithay::{
    backend::{
        allocator::Format,
        drm::{DrmNode, NodeType},
        renderer::ImportDma,
    },
    wayland::dmabuf::{DmabufFeedback, DmabufFeedbackBuilder},
};

fn feedback(node: DrmNode, formats: impl IntoIterator<Item = Format>) -> Option<DmabufFeedback> {
    let formats: Vec<_> = formats.into_iter().collect();
    if node.ty() != NodeType::Render || formats.is_empty() {
        return None;
    }
    DmabufFeedbackBuilder::new(node.dev_id(), formats)
        .build()
        .ok()
}

pub(super) fn register(server: &mut Server, scanout: &Scanout) {
    // GBM/EGL render on the exact DRM card in Scanout. The corresponding
    // render node, not a possibly unrelated primary GPU, is what EGL clients
    // and modern XWayland use to allocate importable buffers.
    let node = DrmNode::from_file(scanout.drm.device_fd())
        .ok()
        .and_then(|card| card.node_with_type(NodeType::Render))
        .and_then(Result::ok);
    if let Some(node) = node {
        let formats = scanout.renderer.dmabuf_formats();
        if let Some(feedback) = feedback(node, formats.iter().copied()) {
            server
                .dmabuf
                .create_global_with_default_feedback::<Server>(&server.dh, &feedback);
            eprintln!(
                "Native DMA-BUF feedback: {:?} ({} importable formats)",
                node.dev_path(),
                formats.iter().count()
            );
            return;
        }
    }
    // If a render-node identity cannot be established, retain the bounded
    // v3 format-only fallback rather than publishing incorrect v4 feedback.
    eprintln!("Native DMA-BUF render-node feedback unavailable; format-only compatibility");
    server.enable_dmabuf(&scanout.renderer);
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::{
        backend::allocator::{Fourcc, Modifier},
        reexports::rustix::fs::makedev,
    };

    #[test]
    fn feedback_requires_known_render_node_and_renderer_formats() {
        // A synthetic device number suffices for feedback construction. No
        // device is opened or accessed by this test.
        let render = DrmNode::from_dev_id(makedev(226, 128)).unwrap();
        let primary = DrmNode::from_dev_id(makedev(226, 1)).unwrap();
        let format = Format {
            code: Fourcc::Argb8888,
            modifier: Modifier::Linear,
        };
        assert!(feedback(render, []).is_none());
        assert!(feedback(primary, [format]).is_none());
        assert!(feedback(render, [format]).is_some());
    }
    #[test]
    fn actual_client_receives_render_device_and_format_table() {
        use std::{
            os::unix::net::UnixStream,
            time::{Duration, Instant},
        };
        use wayland_client::{
            Connection, Dispatch, QueueHandle, delegate_noop, protocol::wl_registry,
        };
        use wayland_protocols::wp::linux_dmabuf::zv1::client::{
            zwp_linux_dmabuf_feedback_v1 as fb, zwp_linux_dmabuf_v1 as dmabuf,
        };
        #[derive(Default)]
        struct Client {
            global: Option<(u32, u32)>,
            main_device: Vec<u8>,
            format_table_size: u32,
            done: bool,
        }
        impl Dispatch<wl_registry::WlRegistry, ()> for Client {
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
                    && interface == "zwp_linux_dmabuf_v1"
                {
                    state.global = Some((name, version));
                }
            }
        }
        delegate_noop!(Client:ignore dmabuf::ZwpLinuxDmabufV1);
        impl Dispatch<fb::ZwpLinuxDmabufFeedbackV1, ()> for Client {
            fn event(
                state: &mut Self,
                _: &fb::ZwpLinuxDmabufFeedbackV1,
                event: fb::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match event {
                    fb::Event::MainDevice { device } => state.main_device = device,
                    fb::Event::FormatTable { size, .. } => state.format_table_size = size,
                    fb::Event::Done => state.done = true,
                    _ => {}
                }
            }
        }
        let render = DrmNode::from_dev_id(makedev(226, 128)).unwrap();
        let format = Format {
            code: Fourcc::Argb8888,
            modifier: Modifier::Linear,
        };
        let (mut display, mut server) = Server::new(1280, 800).unwrap();
        server.dmabuf.create_global_with_default_feedback::<Server>(
            &server.dh,
            &feedback(render, [format]).unwrap(),
        );
        let (a, b) = UnixStream::pair().unwrap();
        server.insert_client(a).unwrap();
        let child = std::thread::spawn(move || {
            let connection = Connection::from_socket(b).unwrap();
            let mut queue = connection.new_event_queue::<Client>();
            let qh = queue.handle();
            let registry = connection.display().get_registry(&qh, ());
            let mut state = Client::default();
            queue.roundtrip(&mut state).unwrap();
            let (name, version) = state.global.unwrap();
            assert!(version >= 4);
            let dmabuf: dmabuf::ZwpLinuxDmabufV1 = registry.bind(name, 4, &qh, ());
            let _feedback = dmabuf.get_default_feedback(&qh, ());
            queue.roundtrip(&mut state).unwrap();
            assert!(state.done);
            assert_eq!(state.main_device, render.dev_id().to_ne_bytes());
            assert_eq!(state.format_table_size, 16);
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        while !child.is_finished() && Instant::now() < deadline {
            display.dispatch_clients(&mut server).unwrap();
            display.flush_clients().unwrap();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(child.is_finished(), "private DMA-BUF roundtrip timed out");
        child.join().unwrap();
    }
}
