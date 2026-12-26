fn main() {
    println!("cargo:rerun-if-changed=../../assets/uuei-pulse.ico");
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
            "UueiPulse Privileged Background Service (UueiPulseService)",
        );
        res.set("OriginalFilename", "UueiPulseService.exe");
        res.set("InternalName", "UueiPulseService");
        res.set("LegalCopyright", "Copyright (c) 2026 uuei");
        if let Err(err) = res.compile() {
            panic!("failed to compile Windows resources for UueiPulseService: {err}");
        }
    }
}
