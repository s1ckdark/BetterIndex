fn main() {
    #[cfg(target_os = "macos")]
    {
        println!("cargo:rerun-if-changed=native/pdf_extract.m");
        cc::Build::new()
            .file("native/pdf_extract.m")
            .flag("-fobjc-arc")
            .flag("-Wno-deprecated-declarations")
            .compile("betterindex_native");

        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=PDFKit");
    }
}
