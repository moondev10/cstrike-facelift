//! The launcher's icon: the game's own (`../client/icon.ico`, through `icon.rc`), on Windows
//! targets.
fn main() -> Result<(), embed_resource::CompilationResult> {
    println!("cargo:rerun-if-changed=icon.rc");
    println!("cargo:rerun-if-changed=../client/icon.ico");
    if !std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        return Ok(());
    }
    embed_resource::compile("icon.rc", embed_resource::NONE).manifest_optional()
}
