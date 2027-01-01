//! Protocol state and single-output desktop scene. A backend owns
//! presentation; no DRM, seat takeover or environment mutation occurs here.
use smithay::{
    backend::{allocator::dmabuf::Dmabuf, renderer::ImportDma},
    desktop::{PopupManager, Space, Window, layer_map_for_output},
    input::{Seat, SeatState},
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::wayland_server::{
        Display, DisplayHandle,
        backend::{ClientData, ClientId, DisconnectReason},
        protocol::wl_surface::WlSurface,
    },
    utils::{Logical, Rectangle, Size, Transform},
    wayland::{
        compositor::{CompositorClientState, CompositorState},
        dmabuf::{DmabufState, ImportNotifier},
        output::OutputManagerState,
        selection::{data_device::DataDeviceState, primary_selection::PrimarySelectionState},
        shell::{wlr_layer::WlrLayerShellState, xdg::XdgShellState},
        shm::ShmState,
    },
};
use std::sync::Arc;

/// Complete Wayland protocol state for one output.
pub struct Server {
    pub(crate) dh: DisplayHandle,
    pub(crate) pointer_extensions: crate::pointer_extensions::PointerExtensions,
    pub(crate) activation: smithay::wayland::xdg_activation::XdgActivationState,
    pub(crate) activation_serial: Option<smithay::utils::Serial>,
    pub(crate) logout_pending: bool,
    pub(crate) locker_available: bool,
    pub(crate) lock_requested: bool,
    pub(crate) lock_starting: bool,
    pub(crate) lock_notice: Option<&'static str>,
    pub(crate) launch_focus: Option<crate::activation::LaunchFocus>,
    pub(crate) pending_activation: Option<crate::activation::PendingActivation>,
    pub(crate) compositor: CompositorState,
    pub(crate) xdg: XdgShellState,
    pub(crate) layers: WlrLayerShellState,
    pub(crate) shm: ShmState,
    pub(crate) seats: SeatState<Self>,
    pub(crate) data: DataDeviceState,
    pub(crate) primary: PrimarySelectionState,
    pub(crate) selection_gate: crate::selection::SelectionGate,
    pub(crate) data_drag: Option<crate::selection::DataDrag>,
    pub(crate) idle: crate::idle::IdleState,
    pub(crate) lock: crate::session_lock::LockState,
    pub(crate) capture: crate::screencopy::CaptureState,
    pub(crate) media_keys: crate::media_keys::MediaKeys,
    pub(crate) x11: crate::xwayland::XRuntime,
    pub(crate) seat: Seat<Self>,
    pub(crate) output: Output,
    pub(crate) space: Space<Window>,
    pub(crate) popups: PopupManager,
    pub(crate) sequence: i32,
    pub(crate) dmabuf: DmabufState,
    pub(crate) imports: Vec<(Dmabuf, ImportNotifier)>,
    pub(crate) drag: Option<crate::input::Drag>,
    pub(crate) frame_press: Option<(Window, crate::x11_frame::FrameAction)>,
    pub(crate) frame_buttons: std::collections::BTreeSet<u32>,
    pub(crate) shell_edges: crate::fullscreen::RevealedEdges,
    pub(crate) snap_preview: Option<crate::window_state::Placement>,
    pub(crate) windows: Vec<crate::window_state::ManagedWindow>,
    pub(crate) intercepted: std::collections::BTreeSet<u32>,
    pub(crate) input_authority: Option<crate::popup::InputAuthority>,
    pub(crate) popup_grab: Option<smithay::desktop::PopupGrab<Self>>,
    pub(crate) toplevels: smithay::wayland::foreign_toplevel_list::ForeignToplevelListState,
    pub(crate) cursor: smithay::input::pointer::CursorImageStatus,
    pub(crate) launch_config: crate::launch::LaunchConfig,
    pub(crate) lock_buttons: std::collections::BTreeSet<u32>,
    pub(crate) pending_launch: Option<crate::launch::LaunchKind>,
    pub(crate) workspace: usize,
    pub(crate) workspace_layout: [crate::tiling::LayoutPolicy; 4],
    pub(crate) overview_requested: bool,
    pub(crate) launcher_requested: bool,
    pub(crate) exclusive_layer_focus: Option<WlSurface>,
    /// Popovers asked to leave, and since when.
    pub(crate) leaving: Vec<(WlSurface, std::time::Instant)>,
    pub(crate) workspace_focus: [Option<Window>; 4],
    pub(crate) show_desktop_saved: [Vec<String>; 4],
    #[cfg(feature = "drm")]
    pub(crate) native: bool,
    #[cfg(feature = "drm")]
    pub(crate) native_exit: bool,
    #[cfg(feature = "drm")]
    pub(crate) native_vt: Option<i32>,
}

impl Server {
    /// Create the registered single-output Wayland server without opening a socket or GPU.
    pub fn new(
        width: i32,
        height: i32,
    ) -> Result<(Display<Self>, Self), Box<dyn std::error::Error>> {
        Self::with_output(
            Mode {
                size: (width, height).into(),
                refresh: 60_000,
            },
            "BD-Nested-1",
            "Nested display",
            (0, 0),
            "Baby Dragon nested seat",
        )
    }

    pub(crate) fn with_output(
        mode: Mode,
        name: &str,
        model: &str,
        size_mm: (i32, i32),
        seat_name: &str,
    ) -> Result<(Display<Self>, Self), Box<dyn std::error::Error>> {
        if !(1..=32768).contains(&mode.size.w)
            || !(1..=32768).contains(&mode.size.h)
            || mode.refresh <= 0
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid output dimensions",
            )
            .into());
        }
        let display = Display::<Self>::new()?;
        let dh = display.handle();
        let compositor = CompositorState::new::<Self>(&dh);
        let xdg = XdgShellState::new::<Self>(&dh);
        let layers = WlrLayerShellState::new::<Self>(&dh);
        let shm = ShmState::new::<Self>(&dh, vec![]);
        let mut seats = SeatState::new();
        let mut seat = seats.new_wl_seat(&dh, seat_name);
        seat.add_keyboard(Default::default(), 200, 25)?;
        seat.add_pointer();
        let data = DataDeviceState::new::<Self>(&dh);
        let primary = PrimarySelectionState::new::<Self>(&dh);
        let _output_manager = OutputManagerState::new_with_xdg_output::<Self>(&dh);
        let output = Output::new(
            name.into(),
            PhysicalProperties {
                size: size_mm.into(),
                subpixel: Subpixel::Unknown,
                make: "Baby Dragon".into(),
                model: model.into(),
            },
        );
        let _global = output.create_global::<Self>(&dh);
        crate::idle::IdleState::register_globals(&dh);
        crate::fractional_scale::register(&dh);
        let mut space = Space::default();
        space.map_output(&output, (0, 0));
        let mut state = Self {
            activation: smithay::wayland::xdg_activation::XdgActivationState::new::<Self>(&dh),
            pointer_extensions: Default::default(),
            activation_serial: None,
            pending_activation: None,
            launch_focus: None,
            logout_pending: false,
            locker_available: false,
            lock_requested: false,
            lock_starting: false,
            lock_notice: None,
            dh,
            compositor,
            xdg,
            layers,
            shm,
            seats,
            data,
            primary,
            data_drag: None,
            selection_gate: Default::default(),
            capture: Default::default(),
            lock: Default::default(),
            idle: Default::default(),
            media_keys: Default::default(),
            x11: Default::default(),
            seat,
            output,
            space,
            popups: PopupManager::default(),
            sequence: 0,
            dmabuf: DmabufState::new(),
            imports: Vec::new(),
            drag: None,
            frame_press: None,
            frame_buttons: Default::default(),
            snap_preview: None,
            shell_edges: Default::default(),
            windows: Vec::new(),
            intercepted: Default::default(),
            input_authority: None,
            popup_grab: None,
            toplevels: smithay::wayland::foreign_toplevel_list::ForeignToplevelListState::new::<Self>(
                &display.handle(),
            ),
            cursor: smithay::input::pointer::CursorImageStatus::default_named(),
            launch_config: Default::default(),
            pending_launch: None,
            lock_buttons: Default::default(),
            workspace: 0,
            workspace_layout: Default::default(),
            overview_requested: false,
            launcher_requested: false,
            exclusive_layer_focus: None,
            leaving: Vec::new(),
            workspace_focus: Default::default(),
            show_desktop_saved: Default::default(),
            #[cfg(feature = "drm")]
            native: false,
            #[cfg(feature = "drm")]
            native_exit: false,
            #[cfg(feature = "drm")]
            native_vt: None,
        };
        state.configure_mode(mode);
        Ok((display, state))
    }

    /// Handle a client's connection using the compositor's client state.
    pub fn insert_client(&self, stream: std::os::unix::net::UnixStream) -> std::io::Result<()> {
        let _ = self
            .dh
            .clone()
            .insert_client(stream, Arc::new(ClientState::default()))?;
        Ok(())
    }

    // The mode size is always physical framebuffer pixels; scale is a
    // separate output property and survives host window resizes.
    pub(crate) fn set_nested_scale(&mut self, scale: crate::nested_scale::NestedScale) {
        self.fail_pending_capture();
        self.output
            .change_current_state(None, None, Some(scale.output_scale()), None);
        layer_map_for_output(&self.output).arrange();
        self.reflow_windows();
        if let Some(rect) = self.logical_output_geometry() {
            self.configure_lock(rect.size);
        }
    }

    pub(crate) fn resize(&mut self, size: Size<i32, smithay::utils::Physical>) {
        if size.w <= 0 || size.h <= 0 {
            return;
        }
        let mode = Mode {
            size: (size.w, size.h).into(),
            refresh: 60_000,
        };
        self.configure_mode(mode);
    }

    pub(crate) fn configure_mode(&mut self, mode: Mode) {
        self.fail_pending_capture();
        self.output.change_current_state(
            Some(mode),
            Some(Transform::Normal),
            Some(self.output.current_scale()),
            Some((0, 0).into()),
        );
        self.output.set_preferred(mode);
        layer_map_for_output(&self.output).arrange();
        self.reflow_windows();
        if let Some(rect) = self.logical_output_geometry() {
            self.configure_lock(rect.size);
        }
    }

    /// The logical extent as advertised by xdg-output and used by LayerMap.
    /// Space internally rounds up coverage for rendering, whereas the protocol
    /// and layer arrangement round to the nearest logical pixel.
    pub(crate) fn logical_output_geometry(&self) -> Option<Rectangle<i32, Logical>> {
        let placement = self.space.output_geometry(&self.output)?;
        let mode = self.output.current_mode()?;
        let size = mode
            .size
            .to_f64()
            .to_logical(self.output.current_scale().fractional_scale())
            .to_i32_round();
        Some(Rectangle::new(
            placement.loc,
            self.output.current_transform().transform_size(size),
        ))
    }

    // Advertise only formats supported by the actual nested renderer.
    pub(crate) fn enable_dmabuf(&mut self, renderer: &impl ImportDma) {
        let formats = renderer.dmabuf_formats();
        if formats.iter().next().is_some() {
            let _ = self.dmabuf.create_global::<Self>(&self.dh, formats);
        }
    }

    // Import the client buffer before notifying success. The asynchronous
    // notifier already accounts for create_immed and fallible creates.
    pub(crate) fn validate_imports(&mut self, renderer: &mut impl ImportDma) {
        for (buffer, notifier) in self.imports.drain(..) {
            if renderer.import_dmabuf(&buffer, None).is_ok() {
                let _ = notifier.successful::<Self>();
            } else {
                notifier.failed();
            }
        }
    }

    pub(crate) fn native_session(&self) -> bool {
        #[cfg(feature = "drm")]
        {
            self.native
        }
        #[cfg(not(feature = "drm"))]
        {
            false
        }
    }
    pub(crate) fn request_logout(&mut self) -> bool {
        if !self.native_session() || self.lock.active() {
            return false;
        }
        self.logout_pending = true;
        self.pending_launch = None;
        self.launch_focus = None;
        for entry in &self.windows {
            if entry.handle.is_some() {
                self.close_window(&entry.window);
            }
        }
        true
    }
    pub(crate) fn logout_ready(&self) -> bool {
        self.logout_pending
            && !self.lock.active()
            && !self.windows.iter().any(|entry| entry.handle.is_some())
    }
    pub(crate) fn refresh(&mut self) {
        self.refresh_data_drag();
        self.refresh_selections();
        self.space.refresh();
        // A disconnected client may never commit a null buffer or send a
        // graceful role destroy. Use the same terminal removal path.
        let dead: Vec<_> = self
            .windows
            .iter()
            .filter(|entry| !smithay::utils::IsAlive::alive(&entry.window))
            .map(|entry| entry.window.clone())
            .collect();
        for window in dead {
            self.remove_window(&window);
        }
        self.popups.cleanup();
        self.toplevels.cleanup_closed_handles();
        for focus in &mut self.workspace_focus {
            if focus
                .as_ref()
                .is_some_and(|window| !smithay::utils::IsAlive::alive(window))
            {
                *focus = None;
            }
        }
        self.refresh_popup_grab();
        self.refresh_layer_focus();
        self.refresh_lock_focus();
        self.refresh_pointer_extensions();
        self.refresh_activation();
        layer_map_for_output(&self.output).cleanup();
        self.refresh_idle(std::time::Instant::now());
    }

    pub(crate) fn window_for(&self, surface: &WlSurface) -> Option<Window> {
        self.windows
            .iter()
            .map(|entry| &entry.window)
            .find(|window| {
                use smithay::wayland::seat::WaylandFocus;
                window.wl_surface().as_deref() == Some(surface)
            })
            .cloned()
    }
}

#[derive(Default)]
pub(crate) struct ClientState {
    pub(crate) compositor_state: CompositorClientState,
    pub(crate) locker: bool,
}
impl ClientData for ClientState {
    fn initialized(&self, _: ClientId) {}
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {}
}
