//! Starting the desktop program.

use super::open_requests::{self, Args};
use super::single_instance::{self, Claim};
use crate::platform::PlatformCaps;
use std::ffi::OsString;
use std::io::Write;

pub(crate) fn main() -> eframe::Result {
    // `args_os`: a file name need not be valid Unicode.
    let args = std::env::args_os().collect::<Vec<_>>();
    if let Some(code) = run_onnx_runtime_probe_cli(&args) {
        std::process::exit(code);
    }
    end_process(run_desktop(open_requests::paths_from_args(&args)))
}

/// The application id: the Wayland app id, the D-Bus name and the desktop
/// file's name.
fn app_id() -> &'static str {
    if super::portal::is_flatpak() {
        "io.github.Duecki1.CalibRaw"
    } else {
        "de.duecki.calibraw"
    }
}

/// Ends the program once the window has closed and the app has saved what it
/// keeps (`on_exit`). Worker threads are detached and may still be inside the
/// GPU driver or a native library, so the process ends without running exit
/// handlers, which would tear those libraries down under the threads: the
/// NVIDIA driver and Lensfun crashed so at quit.
pub(super) fn end_process(result: eframe::Result) -> ! {
    let code = match result {
        Ok(()) => 0,
        Err(error) => {
            log::error!("CalibRaw terminated: {error:?}");
            eprintln!("Error: {error:?}");
            1
        }
    };
    log::logger().flush();
    let _ = std::io::stdout().flush();
    #[cfg(unix)]
    // SAFETY: `_exit` ends the process at once; nothing runs after it.
    unsafe {
        libc::_exit(code)
    }
    // `ExitProcess` ends the other threads before any library tears down.
    #[cfg(not(unix))]
    std::process::exit(code)
}

fn run_onnx_runtime_probe_cli(args: &[OsString]) -> Option<i32> {
    let [_, flag, path, sha256] = args else {
        return None;
    };
    if flag != "--calibraw-onnx-runtime-probe" {
        return None;
    }
    let path = std::path::Path::new(path);
    let probe = calibraw_ai::Sha256::parse(&sha256.to_string_lossy())
        .and_then(|sha256| calibraw_ai::runtime::run_runtime_probe_process(path, &sha256));
    match probe {
        Ok(offers_gpu) => {
            // `packaging/flatpak/smoke-test.py` reads this line. CalibRaw's own
            // probe has no use for it, nor always an output to write it to.
            let _ = writeln!(
                std::io::stdout(),
                "GPU provider: {}",
                if offers_gpu { "WebGPU" } else { "none" }
            );
            Some(0)
        }
        Err(error) => {
            eprintln!("CalibRaw ONNX Runtime probe failed: {error:#}");
            Some(2)
        }
    }
}

/// An empty icon, the only way to keep the bundle's own: eframe skips
/// `setApplicationIconImage` for it, whereas no icon at all sets egui's default.
/// That call would replace the adaptive icon in the Dock with a flat square.
#[cfg(target_os = "macos")]
fn desktop_icon() -> std::sync::Arc<eframe::egui::IconData> {
    std::sync::Arc::default()
}

#[cfg(not(target_os = "macos"))]
fn desktop_icon() -> std::sync::Arc<eframe::egui::IconData> {
    static ICON: std::sync::OnceLock<std::sync::Arc<eframe::egui::IconData>> =
        std::sync::OnceLock::new();
    ICON.get_or_init(|| {
        let image = image::load_from_memory(include_bytes!(
            "../../../../../packaging/icons/calibraw-256.png"
        ))
        .expect("embedded desktop icon must be a valid PNG")
        .into_rgba8();
        let (width, height) = image.dimensions();
        std::sync::Arc::new(eframe::egui::IconData {
            rgba: image.into_raw(),
            width,
            height,
        })
    })
    .clone()
}

fn run_desktop(args: Args) -> eframe::Result {
    let logger = env_logger::Builder::from_default_env().build();
    let level = logger.filter();
    let _ = calibraw_core::diagnostics::install_logger(logger, level);
    // Queued before `claim` serves the name, so files a later launch hands
    // over arrive after these and replace them (the newest request wins). A
    // launch that hands its files over ends without reading its queue.
    if !args.paths.is_empty() {
        open_requests::push_paths(&args.paths);
    }
    // Before the diagnostics session starts: a launch that hands its files to
    // the running window ends here, and must not archive that window's log.
    let _server = match single_instance::claim(app_id(), &args.paths, args.new_window) {
        Claim::Primary(server) => server,
        Claim::HandedOff => return Ok(()),
    };
    if let Some(directory) = super::performance_settings_path()
        .as_deref()
        .and_then(std::path::Path::parent)
    {
        calibraw_core::diagnostics::persist_to(&directory.join("diagnostics"), None);
    }
    #[cfg(target_os = "windows")]
    super::nvidia_vrr::keep_gsync_off_for_window();

    if std::env::var_os("CALIBRAW_GPU_STAGE_TIMING").is_some_and(|value| value == "1") {
        calibraw_gpu::stage_timing::request();
    }
    let graphics_backend = crate::performance_settings::load_graphics_backend(
        super::performance_settings_path().as_deref(),
    );
    let mut options = crate::native_options(PlatformCaps::DESKTOP, graphics_backend);
    // eframe saves the window's size, position, maximized and fullscreen state here
    // on exit and restores it on the next launch; the viewport below applies only
    // when nothing is saved yet. Without a settings directory eframe falls back to
    // its own per-app-id data directory.
    options.persistence_path = super::performance_settings_path()
        .as_deref()
        .and_then(std::path::Path::parent)
        .map(|directory| directory.join("window.ron"));
    // wgpu initializes every enabled backend before any adapter is chosen, and
    // WGL initialization ends the process without an error on some drivers (seen
    // on a Radeon 780M + RTX 4060 laptop). Windows needs no GL adapter to show the
    // unsupported-driver notice: DX12 always offers WARP for processing.
    #[cfg(target_os = "windows")]
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        setup.instance_descriptor.backends =
            eframe::wgpu::Backends::from_env().unwrap_or(eframe::wgpu::Backends::PRIMARY);
    }
    options.viewport = eframe::egui::ViewportBuilder::default()
        .with_app_id(app_id())
        .with_inner_size([1280.0, 720.0])
        .with_maximized(true)
        .with_min_inner_size([480.0, 480.0])
        .with_icon(desktop_icon());

    // macOS sends documents from the Finder or the Dock to the app delegate,
    // on a cold start before the window exists.
    #[cfg(target_os = "macos")]
    winit::platform::macos::set_open_files_handler(|paths| {
        open_requests::push_paths(&paths);
    });
    eframe::run_native(
        "CalibRaw",
        options,
        Box::new(|cc| {
            // winit installed its default menu bar when the event loop launched.
            #[cfg(target_os = "macos")]
            super::macos_menu::install();
            Ok(crate::app::create_app(
                cc,
                super::DesktopPlatform::new(cc),
                |app| Box::new(app),
            ))
        }),
    )
}
