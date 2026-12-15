//! The program file's icon on Windows (what Explorer and a pinned taskbar button show): assets/app-icon/disccraft.ico
//! as the executable's icon resource, and the release in its properties (M6.1170). Elsewhere nothing is done: also
//! not for another system's program built on Windows (`cfg(windows)` here is the machine that builds, M6.1210).

/// What the window and the command line say too. (Cargo builds this again when the release set for it changes.)
#[cfg(windows)]
#[path = "../../crates/project/src/version.rs"]
#[allow(dead_code, reason = "the programs use the rest of it")]
mod version;

fn main() {
    println!("cargo:rerun-if-changed=../../assets/app-icon/disccraft.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        let _ = resource.set_icon("../../assets/app-icon/disccraft.ico");
        // Product version in Explorer. (The file version stays 0.1.0.0: the installer compares it, and 0.1.0 itself must
        // not be older than its alphas.)
        let _ = resource.set("ProductVersion", version::text());
        // A machine without the Windows SDK's resource compiler still builds, without the icon.
        if let Err(error) = resource.compile() {
            println!("cargo:warning=the program file gets no icon: {error}");
        }
    }
}
