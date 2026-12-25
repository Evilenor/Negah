fn main() {
    // Imported DLLs are taken from System32 only; returns are checked by the CPU where it can.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    println!("cargo:rustc-link-arg-bins=/CETCOMPAT");
    println!("cargo:rerun-if-changed=assets/negah.ico");
    println!("cargo:rerun-if-changed=assets/negah.manifest");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/negah.ico");
    r.set_manifest_file("assets/negah.manifest");
    r.set("FileDescription", "Negah Photo and Video Viewer");
    r.set("ProductName", "Negah");
    r.set("CompanyName", "The Evilenor");
    r.set("LegalCopyright", "The Evilenor");
    r.compile().expect("resource compiler");
}
