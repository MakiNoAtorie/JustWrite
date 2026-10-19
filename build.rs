fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=packaging/windows/justwrite.ico");
    // The icon of the Windows program file; the id is the one the window asks for. The target
    // decides, not the computer that builds.
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let result = winresource::WindowsResource::new().set_icon_with_id("packaging/windows/justwrite.ico", "1").compile();
        match result {
            Ok(()) => {}
            // Building on Windows the tools are there; elsewhere they may not be (MinGW windres).
            Err(error) if !cfg!(windows) => println!("cargo:warning=No icon in the program file: {error}"),
            Err(error) => panic!("Cannot put the icon in the program file: {error}"),
        }
    }
}
