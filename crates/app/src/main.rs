//! Native entry point: `dithergl [--assets DIR] [--api] [--port N] [--token T] [--image NAME]`,
//! or `dithergl mcp [--url URL] [--token T]` for the MCP stdio bridge.

// No console window on Windows; see `attach_parent_console` for how stdio still works.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result<()> {
    use std::sync::Arc;

    #[cfg(windows)]
    attach_parent_console();
    dithergl::START.get_or_init(std::time::Instant::now);
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("mcp") {
        std::process::exit(dithergl::api::mcp_main(&args[1..]));
    }
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,wgpu=warn,eframe=warn,egui_glow=warn"),
    )
    .init();

    let cfg = dithergl::config::Config::load(&args);
    let root = cfg.assets_root();
    log::info!("assets: {}", root.display());
    // Opened files (drag and drop, File > Open, `add_asset`) layer over the asset folder.
    let base: Arc<dyn dithergl::store::AssetStore> = Arc::new(dithergl::store::FsStore { root });
    let store: Arc<dyn dithergl::store::AssetStore> = Arc::new(dithergl::store::LayeredStore::new(base));
    let size = [(cfg.pixel_width * cfg.scale) as f32, (cfg.pixel_height * cfg.scale) as f32];
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("ditherGL")
            .with_inner_size(size)
            .with_min_inner_size([160.0, 120.0])
            .with_icon(window_icon()),
        renderer: eframe::Renderer::Glow,
        vsync: true,
        ..Default::default()
    };
    let result = eframe::run_native(
        "ditherGL",
        options,
        Box::new(move |cc| {
            let kernel = dithergl::build_kernel(&cfg, store.clone());
            let mut host = dithergl::host::Host::new(cc, kernel, store)?;
            match &cfg.api_refused {
                Some(reason) if cfg.api.enabled => {
                    log::error!(
                        "Control API not started: its token could not be read ({reason}); fix it or pass --token"
                    );
                }
                _ => host.start_api(&cfg.api),
            }
            Ok(Box::new(host))
        }),
    );
    if dithergl::script::failures() > 0 {
        log::error!("{} scripted expectation(s) failed", dithergl::script::failures());
        std::process::exit(1);
    }
    result
}

/// The window icon, which is also the Dock icon on macOS (packaging/make-icons.sh draws it).
/// macOS gets the variant on Apple's icon grid, with a margin and a shadow, so that it matches
/// the other icons in the Dock; without an icon eframe would show the egui logo.
#[cfg(not(target_arch = "wasm32"))]
fn window_icon() -> eframe::egui::IconData {
    #[cfg(target_os = "macos")]
    let png = include_bytes!("../../../packaging/icon/icon_macos_256.png");
    #[cfg(not(target_os = "macos"))]
    let png = include_bytes!("../../../packaging/icon/icon_256.png");
    eframe::icon_data::from_png_bytes(png).unwrap_or_else(|e| {
        log::warn!("window icon: {e}");
        Default::default()
    })
}

/// Windows: the binary uses the GUI subsystem (`windows_subsystem` above), so starting it from
/// Explorer or a shortcut opens no console window. Standard I/O still works in the two cases
/// that need it:
///
/// - An MCP client starts `dithergl mcp` with pipes for stdin and stdout. Handles that the
///   parent passes explicitly (`STARTF_USESTDHANDLES`, which is how Node, Python, Rust and
///   other process APIs connect pipes) are inherited whatever the child's subsystem, and
///   Rust's stdio uses whatever `GetStdHandle` returns, so the bridge reads and writes the
///   pipes as before. Those handles are left as they are.
/// - Started from a terminal without redirection, a GUI-subsystem process gets no standard
///   handles, so log lines and `mcp --help` would go nowhere. Attaching to the parent's
///   console fills in the missing handles and the output appears in that terminal. cmd and
///   PowerShell do not wait for GUI-subsystem programs, so the prompt comes back at once and
///   the output is printed under it (`start /wait dithergl ...` waits).
///
/// When the parent has no console (Explorer, a GUI MCP client), nothing changes, and writes to
/// the missing handles are dropped by Rust's stdio instead of failing.
#[cfg(windows)]
fn attach_parent_console() {
    use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Console::{
        AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
        STD_OUTPUT_HANDLE,
    };
    const IDS: [u32; 3] = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE];
    let usable = |h: HANDLE| !h.is_null() && h != INVALID_HANDLE_VALUE;
    // SAFETY: plain Win32 calls; the handles are only read and handed back to SetStdHandle.
    unsafe {
        let inherited = IDS.map(|id| GetStdHandle(id));
        if inherited.iter().all(|&h| usable(h)) {
            return; // all redirected (pipes or files): nothing to fill in
        }
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            return; // no parent console
        }
        // Attaching may point every standard handle at the console: keep the ones the
        // parent passed (say, stdout piped while stderr was not).
        for (id, h) in IDS.into_iter().zip(inherited) {
            if usable(h) {
                SetStdHandle(id, h);
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    #[test]
    fn window_icon_decodes() {
        let icon = super::window_icon();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
    }
}
