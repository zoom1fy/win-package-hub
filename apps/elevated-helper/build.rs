//! Embeds `helper.manifest` (requireAdministrator) into `wingui-helper.exe`.
//!
//! `embed_resource::compile` links the compiled resource only into binary
//! targets (`cargo:rustc-link-arg-bins`), so library and integration-test
//! binaries stay executable without elevation. `compile` also finds `rc.exe`
//! from the Windows SDK on its own, no Developer Command Prompt is needed.

fn main() {
    println!("cargo:rerun-if-changed=helper.rc");
    println!("cargo:rerun-if-changed=helper.manifest");
    if let Err(err) = embed_resource::compile("helper.rc", embed_resource::NONE).manifest_required()
    {
        panic!("failed to embed helper.manifest into wingui-helper.exe: {err}");
    }
}
