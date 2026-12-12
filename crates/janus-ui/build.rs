fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=janus.rc");
        println!("cargo:rerun-if-changed=../../assets/icons/janus-app-icon.ico");
        embed_resource::compile("janus.rc", embed_resource::NONE)
            .manifest_required()
            .expect("failed to compile and embed the Janus Windows application icon");
    }
}
