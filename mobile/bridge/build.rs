fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/qr.m");
        cc::Build::new()
            .file("src/qr.m")
            .flag("-fobjc-arc")
            .compile("mobile_qr");
        for framework in ["Foundation", "CoreImage", "CoreGraphics"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}
