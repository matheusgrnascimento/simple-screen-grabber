//! Embeds the manifest, the icon and the version in the executable (see
//! `build/resources.rs`).

#[path = "build/resources.rs"]
mod resources;

fn main() {
    let root = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
    resources::embed(&root, "Simple Screen Grabber", "Simple Screen Grabber");

    // Windows N comes without Media Foundation. Only a recording needs it,
    // so the app must start without these libraries.
    for library in ["mfplat.dll", "mfreadwrite.dll"] {
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{library}");
    }
    println!("cargo:rustc-link-arg-bins=delayimp.lib");
    // The unit tests leave out the code that calls them, which is fine.
    println!("cargo:rustc-link-arg-bins=/IGNORE:4199");
}
