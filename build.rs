fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Lemon Browser");
        res.set(
            "FileDescription",
            "Minimal Modular WebView2 Browser & Workstation",
        );
        if let Err(e) = res.compile() {
            eprintln!("cargo:warning=Failed to embed Windows icon resource: {e}");
        }
    }
}
