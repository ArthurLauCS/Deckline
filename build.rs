// 共用应用图标，两个桌面程序都启用段堆。
// 清单用链接器自己的 /MANIFESTINPUT 嵌，图标用预先编好的 .res，编译时都不需要 Windows SDK
fn main() {
    let dir = env!("CARGO_MANIFEST_DIR");
    println!("cargo:rerun-if-changed=assets/app.res");
    println!("cargo:rerun-if-changed=assets/deckline.manifest");
    println!("cargo:rustc-link-arg-bins={dir}/assets/app.res");
    for bin in ["deckline", "deckline-workbench"] {
        println!("cargo:rustc-link-arg-bin={bin}=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin={bin}=/MANIFESTINPUT:{dir}/assets/deckline.manifest");
    }
}
