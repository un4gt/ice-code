fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=ice-desktop.rc");
        println!("cargo:rerun-if-changed=../../assets/brand/public/favicon.ico");
        embed_resource::compile_for("ice-desktop.rc", ["ice-desktop"], embed_resource::NONE)
            .manifest_optional()
            .expect("failed to embed the ice code icon in ice-desktop.exe");
    }
}
