fn main() {
    println!("cargo:rerun-if-changed=ui");
    println!("cargo:rerun-if-changed=assets/app-icon.rgba.df");
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=assets/third-party-licenses.txt");

    // Windows executable icon + version metadata (single self-contained exe).
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/app.ico");
        res.set("ProductName", "Uzlaştırma");
        res.set("FileDescription", "Uzlaştırma dosya ve belge yönetimi");
        res.set("OriginalFilename", "Uzlastirma.exe");
        res.set("CompanyName", "MetoisTaken");
        res.set("LegalCopyright", "Copyright (c) 2026 MetoisTaken (AGPL-3.0-only)");
        if let Err(error) = res.compile() {
            println!("cargo:warning=Windows kaynak dosyasi derlenemedi: {error}");
        }
    }

    slint_build::compile("ui/app.slint").expect("Slint UI derlenemedi");
}
