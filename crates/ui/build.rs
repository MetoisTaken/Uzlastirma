use std::io::Write as _;

/// Kılavuzu ve lisans metinlerini sıkıştırıp programa gömülmek üzere hazırlar.
fn compress_text(name: &str, sources: &[&str]) {
    let mut text = String::new();
    for source in sources {
        println!("cargo:rerun-if-changed={source}");
        let part = std::fs::read_to_string(source).unwrap_or_else(|error| panic!("{source}: {error}"));
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(part.trim_start_matches('\u{feff}').trim_end());
    }
    let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(text.as_bytes()).expect("metin sıkıştırılamadı");
    let out = std::path::Path::new(&std::env::var_os("OUT_DIR").expect("OUT_DIR")).join(name);
    std::fs::write(out, encoder.finish().expect("metin sıkıştırılamadı")).expect("metin yazılamadı");
}

fn main() {
    println!("cargo:rerun-if-changed=ui");
    println!("cargo:rerun-if-changed=assets/app-icon.rgba.df");
    println!("cargo:rerun-if-changed=assets/app.ico");
    compress_text("kilavuz.df", &["../../KULLANIM.txt"]);
    compress_text(
        "lisanslar.df",
        &["../../LICENSE.TXT", "assets/third-party-licenses.txt", "assets/third-party-notices.txt"],
    );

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
