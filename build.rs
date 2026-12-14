//! 让 Cargo 在前端资源变化时重新编译（rust-embed 会把 frontend/ 嵌进二进制）。
fn main() {
    println!("cargo:rerun-if-changed=frontend");
    for file in ["index.html", "app.js", "style.css", "login.html"] {
        println!("cargo:rerun-if-changed=frontend/{file}");
    }

    // 发版版本号统一读根目录 VERSION 文件（Cargo 只接受三段 semver，
    // 四位热修版本如 1.2.7.1 放在这里，打包/安装包/界面显示都用它）。
    println!("cargo:rerun-if-changed=VERSION");
    let version = std::fs::read_to_string("VERSION")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    println!("cargo:rustc-env=WORMAIL_VERSION={version}");

    // Windows 下把图标写进 exe（资源管理器 / 快捷方式 / 托盘都会用）。
    // 交叉编译时（宿主不是 Windows）跳过，托盘会退回用 include_bytes! 的图标。
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=packaging/windows/wormail.ico");
        let mut resource = winres::WindowsResource::new();
        resource.set_icon("packaging/windows/wormail.ico");
        if let Err(err) = resource.compile() {
            println!("cargo:warning=嵌入 exe 图标失败（托盘仍可用内嵌图标）: {err}");
        }
    }
}
