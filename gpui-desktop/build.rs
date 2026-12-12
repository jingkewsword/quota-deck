fn main() {
    println!("cargo:rerun-if-changed=windows-icon.rc");
    println!("cargo:rerun-if-changed=../assets/icon.ico");
    println!("cargo:rerun-if-changed=../LICENSE");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile_for("windows-icon.rc", ["quota-deck-gpui"], embed_resource::NONE)
            .manifest_required()
            .expect("failed to embed the Quota Deck executable resources");
    }
}
