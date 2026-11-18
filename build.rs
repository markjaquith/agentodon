fn main() {
    println!("cargo:rerun-if-changed=src/graphics.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/graphics.m")
            .flag("-fobjc-arc")
            .compile("agentodon_graphics");
        for framework in [
            "AppKit",
            "CoreText",
            "CoreGraphics",
            "ImageIO",
            "CoreFoundation",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}
