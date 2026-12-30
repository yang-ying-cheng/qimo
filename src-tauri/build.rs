fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let bridge = "src/export/pdf/print.m";
        println!("cargo:rerun-if-changed={bridge}");
        cc::Build::new()
            .file(bridge)
            .flag("-fobjc-arc")
            .compile("qimo_print");
        println!("cargo:rustc-link-lib=framework=PDFKit");
    }

    tauri_build::build();
}
