//! Puts the icon and name into the program file.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    let mut r = winresource::WindowsResource::new();
    // windres looks for its preprocessor, gcc, on the PATH.
    if let Some(bin) = std::env::var_os("WINDRES").as_ref().and_then(|w| std::path::Path::new(w).parent()) {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let all = std::env::join_paths(std::iter::once(bin.to_owned()).chain(std::env::split_paths(&path)));
        // SAFETY: nothing else runs in this small program.
        unsafe { std::env::set_var("PATH", all.unwrap_or(path)) };
    }
    r.set_icon("assets/icon.ico").set("FileDescription", "Tonearm").set("ProductName", "Tonearm");
    if let Err(e) = r.compile() {
        println!("cargo:warning=No icon in the program file: {e}");
    }
}
