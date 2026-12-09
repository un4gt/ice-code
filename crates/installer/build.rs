fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=ice-setup.rc");
        println!("cargo:rerun-if-changed=ice-setup.manifest");
        println!("cargo:rerun-if-changed=../../assets/brand/public/favicon.ico");
        embed_resource::compile_for("ice-setup.rc", ["ice-setup"], embed_resource::NONE)
            .manifest_optional()
            .expect("failed to embed icon and manifest in ice-setup.exe");
    }
}
