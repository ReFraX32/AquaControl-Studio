fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=assets/aquacontrol.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resources = winres::WindowsResource::new();
        resources.set_manifest_file("app.manifest");
        resources.set_icon("assets/aquacontrol.ico");
        resources.set("FileDescription", "AquaControl Studio");
        resources.set("ProductName", "AquaControl Studio");
        resources.set("OriginalFilename", "AquaControlStudio.exe");
        resources
            .compile()
            .expect("failed to embed Windows resources");
    }
}
