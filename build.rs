// Vloží do Ferrox.exe ikonu a informace o aplikaci (vidět ve Vlastnostech souboru).
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico")
        .set("ProductName", "Ferrox")
        .set("FileDescription", "Ferrox – prohlížeč s vlastním enginem Servo")
        .set("CompanyName", "dudaondrej.eu")
        .set("LegalCopyright", "© 2026 Ondřej Duda")
        .set("OriginalFilename", "Ferrox.exe");

    // Při kompilaci pro Windows z Linuxu (mingw)
    if cfg!(unix) {
        res.set_toolkit_path("/usr/bin")
            .set_windres_path("x86_64-w64-mingw32-windres")
            .set_ar_path("x86_64-w64-mingw32-ar");
    }

    if let Err(e) = res.compile() {
        // Ikona není nutná – když chybí nástroj (rc.exe / windres), aplikace se i tak sestaví.
        println!("cargo:warning=Ikonu se nepodařilo vložit do exe: {e}");
    }
}
