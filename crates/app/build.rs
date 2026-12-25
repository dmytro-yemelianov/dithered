//! Embeds the app icon and version information into `dithergl.exe` (Explorer, the taskbar
//! and shortcuts read the icon from there). Nothing happens for other targets (macOS, Linux,
//! wasm): their icons come from packaging/ and from the window at run time.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let ico = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/windows/dithergl.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    let mut res = winresource::WindowsResource::new();
    res.set_icon(&ico.to_string_lossy()).set("ProductName", "ditherGL").set("FileDescription", "ditherGL");
    // Only the executable: the library (cdylib) and test binaries need no resources.
    if let Err(e) = res.compile_for("dithergl") {
        // On Windows the resource compiler comes with the toolchain, so a failure is a real
        // problem. Cross builds may lack one (rc.exe, llvm-rc or mingw windres): build the
        // executable without the icon rather than fail.
        if cfg!(windows) {
            panic!("embedding the icon in dithergl.exe failed: {e}");
        }
        println!("cargo:warning=dithergl.exe is built without its icon: {e}");
    }
}
