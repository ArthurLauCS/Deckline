// 应用图标（assets/app.res，由 scripts/icon.py 生成）链接进两个程序；清单（assets/deckline.manifest：段堆）只嵌进主程序 deckline.exe。
// 清单用链接器自己的 /MANIFESTINPUT 嵌，图标用预先编好的 .res，编译时都不需要 Windows SDK
fn main() {
    let dir = env!("CARGO_MANIFEST_DIR");
    println!("cargo:rerun-if-changed=assets/app.res");
    println!("cargo:rerun-if-changed=assets/deckline.manifest");
    println!("cargo:rustc-link-arg-bins={dir}/assets/app.res");
    println!("cargo:rustc-link-arg-bin=deckline=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bin=deckline=/MANIFESTINPUT:{dir}/assets/deckline.manifest");
}
