fn main() {
    // Imported DLLs are taken from System32 only; returns are checked by the CPU where it can.
    println!("cargo:rustc-link-arg-cdylib=/DEPENDENTLOADFLAG:0x800");
    println!("cargo:rustc-link-arg-cdylib=/CETCOMPAT");
    // COM looks these two up by name; no import library is meant to use them.
    println!("cargo:rustc-link-arg-cdylib=/IGNORE:4104");
    let mut r = winresource::WindowsResource::new();
    r.set("FileDescription", "Negah video previews");
    r.set("ProductName", "Negah");
    r.set("CompanyName", "The Evilenor");
    r.set("LegalCopyright", "The Evilenor");
    r.compile().expect("resource compiler");
}
