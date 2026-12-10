//! 让 Cargo 在前端资源变化时重新编译（rust-embed 会把 frontend/ 嵌进二进制）。
fn main() {
    println!("cargo:rerun-if-changed=frontend");
    for file in ["index.html", "app.js", "style.css", "login.html"] {
        println!("cargo:rerun-if-changed=frontend/{file}");
    }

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
