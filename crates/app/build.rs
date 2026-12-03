//! Windows: the app icon and version info go into openremote.exe. GPUI
//! takes the window's icon (title bar, taskbar, Alt+Tab) from icon
//! resource 1, and Explorer shows the same one for the file.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/appicon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("../../assets/appicon.ico")
        // Task Manager and the taskbar name the app by its description.
        .set("FileDescription", "OpenRemote")
        .set("ProductName", "OpenRemote")
        .set("OriginalFilename", "openremote.exe")
        .set("InternalName", "openremote");
    if let Err(e) = res.compile() {
        panic!("Windows resources (icon, version): {e}");
    }
}
