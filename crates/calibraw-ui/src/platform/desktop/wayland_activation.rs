//! Brings the window forward on Wayland when a later launch hands it files.
//! winit 0.30's Wayland `focus_window` does nothing and it ignores
//! un-minimizing, so this asks the compositor directly with
//! `xdg_activation_v1.activate`, passing the activation token the launcher
//! gave the launch that handed over (a compositor may refuse to raise a
//! window without one). Protocol: wayland-protocols,
//! `staging/xdg-activation/xdg-activation-v1.xml`.
//!
//! It binds the global on the window's own connection, as `wayland_pinch`
//! does, with a queue of its own; the protocol object sends no events.

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use std::sync::{Mutex, PoisonError};
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::{self, XdgActivationV1};

/// The window's activation, reached from the thread that receives launches.
static ACTIVATION: Mutex<Option<WaylandActivation>> = Mutex::new(None);

struct WaylandActivation {
    connection: Connection,
    queue: EventQueue<ActivationState>,
    activation: XdgActivationV1,
    surface: WlSurface,
}

impl Drop for WaylandActivation {
    fn drop(&mut self) {
        self.activation.destroy();
        let _ = self.connection.flush();
    }
}

struct ActivationState;

/// Prepares raising the window, off Wayland or without `xdg_activation_v1`
/// does nothing.
pub(super) fn start(cc: &eframe::CreationContext<'_>) {
    let Some(activation) = WaylandActivation::new(cc) else {
        return;
    };
    *ACTIVATION.lock().unwrap_or_else(PoisonError::into_inner) = Some(activation);
}

/// Stops using the window; call before it goes away.
pub(super) fn stop() {
    drop(
        ACTIVATION
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take(),
    );
}

/// Asks the compositor to bring the window forward with another client's
/// activation `token`.
pub(super) fn activate(token: &str) {
    let mut activation = ACTIVATION.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(activation) = activation.as_mut() else {
        return;
    };
    // Registry events (globals coming and going) collect on this queue.
    if let Err(error) = activation.queue.dispatch_pending(&mut ActivationState) {
        log::warn!("Wayland activation queue: {error}");
    }
    activation
        .activation
        .activate(token.to_owned(), &activation.surface);
    if let Err(error) = activation.connection.flush() {
        log::warn!("Could not ask Wayland to raise the window: {error}");
    }
}

impl WaylandActivation {
    fn new(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        let RawDisplayHandle::Wayland(display) = cc.display_handle().ok()?.as_raw() else {
            return None;
        };
        let RawWindowHandle::Wayland(window) = cc.window_handle().ok()?.as_raw() else {
            return None;
        };
        // SAFETY: the pointer is the live `wl_display` of winit's connection.
        // The connection outlives this object: eframe keeps the event loop
        // that owns it in a thread-local until the main thread ends, while
        // `detach_ui` drops this first. A foreign backend never closes the
        // display itself.
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let connection = Connection::from_backend(backend);
        // SAFETY: the pointer is the live `wl_surface` proxy of winit's window,
        // which lives as long as the connection above (same argument), and
        // `from_ptr` checks that it is a `wl_surface`.
        let surface_id =
            unsafe { ObjectId::from_ptr(WlSurface::interface(), window.surface.as_ptr().cast()) };
        let surface = match surface_id.and_then(|id| WlSurface::from_id(&connection, id)) {
            Ok(surface) => surface,
            Err(error) => {
                log::warn!("Raising the window is unavailable: {error}");
                return None;
            }
        };
        let (globals, queue) = match registry_queue_init::<ActivationState>(&connection) {
            Ok(init) => init,
            Err(error) => {
                log::warn!("Raising the window is unavailable: {error}");
                return None;
            }
        };
        let Ok(activation) = globals.bind::<XdgActivationV1, _, _>(&queue.handle(), 1..=1, ())
        else {
            log::info!(
                "Raising the window is unavailable: the compositor has no xdg_activation_v1"
            );
            return None;
        };
        Some(Self {
            connection,
            queue,
            activation,
            surface,
        })
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for ActivationState {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgActivationV1, ()> for ActivationState {
    fn event(
        _: &mut Self,
        _: &XdgActivationV1,
        _: xdg_activation_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
