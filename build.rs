fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/windows/launcher.rc");
        println!("cargo:rerun-if-changed=assets/windows/app.manifest");
        println!("cargo:rerun-if-changed=assets/longshot.ico");
        println!("cargo:rerun-if-changed=assets/longshot-hero.ico");
        embed_resource::compile("assets/windows/launcher.rc", embed_resource::NONE)
            .manifest_required()
            .expect("embed the launcher icon and manifest");
    }
}
