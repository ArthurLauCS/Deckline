// 共用应用图标，两个桌面程序都启用段堆。
// 清单用链接器自己的 /MANIFESTINPUT 嵌，图标用预先编好的 .res，编译时都不需要 Windows SDK
fn main() {
    // 工作台和后台共用同一次构建的毫秒编号。单独换掉一端时可据此识别。
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=Cargo.lock");
    let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
    println!("cargo:rustc-env=DECKLINE_BUILD_MS={stamp}");
    // 让 PowerShell 按控制台程序等待命令结束，保留 Git 的管道、退出码和控制台输入。
    let out=std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("deckline-git.exe");
    println!("cargo:rerun-if-changed=src/bin/deckline-workbench/style/palette.rs");
    println!("cargo:rerun-if-changed=src/bin/deckline-workbench/guard/command.rs");
    println!("cargo:rerun-if-changed=src/bin/deckline-workbench/guard/command");
    println!("cargo:rerun-if-changed=src/bin/deckline-workbench/guard/launcher.rs");
    let status=std::process::Command::new(std::env::var_os("RUSTC").unwrap())
        .args(["--edition=2024","-C","opt-level=s","-C","target-feature=+crt-static","-C","strip=symbols","-C","panic=abort"])
        .arg("src/bin/deckline-workbench/guard/launcher.rs").arg("-o").arg(out).status().unwrap();
    assert!(status.success(),"无法编译工作台 Git 命令守卫");
    let dir = env!("CARGO_MANIFEST_DIR");
    println!("cargo:rerun-if-changed=assets/app.res");
    println!("cargo:rerun-if-changed=assets/deckline.manifest");
    for bin in ["deckline", "deckline-workbench"] {
        println!("cargo:rustc-link-arg-bin={bin}={dir}/assets/app.res");
        println!("cargo:rustc-link-arg-bin={bin}=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin={bin}=/MANIFESTINPUT:{dir}/assets/deckline.manifest");
    }
}
