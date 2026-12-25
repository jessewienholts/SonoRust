fn main() -> shipfitter::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        shipfitter::windows::embed_manifest("SonoRust")?;
    }
    Ok(())
}
