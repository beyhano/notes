fn main() {
    println!("cargo:rerun-if-changed=../../assets/notes.ico");

    #[cfg(windows)]
    {
        let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let icon_path = manifest_dir.join("../../assets/notes.ico");

        if !icon_path.is_file() {
            println!(
                "cargo:warning=Windows icon not found at {}; skipping resource embedding",
                icon_path.display()
            );
            return;
        }

        let icon = icon_path.to_string_lossy();
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon(icon.as_ref());
        resource.set("FileDescription", "Notes");
        resource.set("ProductName", "Notes");
        resource.set("ProductVersion", env!("CARGO_PKG_VERSION"));
        resource.set("FileVersion", env!("CARGO_PKG_VERSION"));

        if let Err(error) = resource.compile() {
            println!("cargo:warning=failed to embed Windows resources: {error}");
        }
    }
}
