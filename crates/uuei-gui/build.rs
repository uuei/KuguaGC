fn main() {
    println!("cargo:rerun-if-changed=../../assets/uuei-pulse.ico");
    println!("cargo:rerun-if-changed=../../ui/dist");
    println!("cargo:rerun-if-changed=../../ui/dist/index.html");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        if cfg!(not(target_os = "windows")) {
            res.set_windres_path("x86_64-w64-mingw32-windres");
            res.set_ar_path("x86_64-w64-mingw32-ar");
        }
        res.set_icon("../../assets/uuei-pulse.ico");
        res.set("ProductName", "UueiPulse");
        res.set("CompanyName", "uuei");
        res.set(
            "FileDescription",
            "UueiPulse — Windows Process Governor, Memory Slimmer & AI Cleaner",
        );
        res.set("OriginalFilename", "UueiPulse.exe");
        res.set("InternalName", "UueiPulse");
        res.set("LegalCopyright", "Copyright (c) 2026 uuei");
        if let Err(err) = res.compile() {
            panic!("failed to compile Windows resources for UueiPulse: {err}");
        }
    }
}
