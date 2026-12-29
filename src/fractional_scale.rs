//! Advertise the actual logical-to-buffer scale of the single output.
//! Current backends use integer 1×; no fractional-mode configuration is
//! fabricated. Viewporter supplies truthful client-side destination geometry.
use crate::server::Server;
use smithay::{
    delegate_fractional_scale, delegate_viewporter,
    reexports::wayland_server::{DisplayHandle, protocol::wl_surface::WlSurface},
    wayland::{
        compositor::with_states,
        fractional_scale::{
            FractionalScaleHandler, FractionalScaleManagerState, with_fractional_scale,
        },
        viewporter::ViewporterState,
    },
};
pub(crate) fn register(dh: &DisplayHandle) {
    let _viewporter = ViewporterState::new::<Server>(dh);
    let _scale = FractionalScaleManagerState::new::<Server>(dh);
}
impl FractionalScaleHandler for Server {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        let output_scale = self.output.current_scale().fractional_scale();
        with_states(&surface, |states| {
            with_fractional_scale(states, |scale| scale.set_preferred_scale(output_scale));
        });
    }
}
delegate_viewporter!(Server);
delegate_fractional_scale!(Server);
