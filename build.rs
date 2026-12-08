//! 让 Cargo 在前端资源变化时重新编译（rust-embed 会把 frontend/ 嵌进二进制）。
fn main() {
    println!("cargo:rerun-if-changed=frontend");
    for file in ["index.html", "app.js", "style.css", "login.html"] {
        println!("cargo:rerun-if-changed=frontend/{file}");
    }
}
