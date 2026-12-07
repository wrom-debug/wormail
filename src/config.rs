use std::path::PathBuf;

/// 运行配置：监听地址与数据目录，均可用环境变量覆盖。
#[derive(Debug, Clone)]
pub struct Config {
    pub bind: String,
    pub data_dir: PathBuf,
    /// 启动后是否尝试自动打开浏览器
    pub open_browser: bool,
}

impl Config {
    pub fn from_env() -> Self {
        let bind = std::env::var("WORMAIL_BIND").unwrap_or_else(|_| "127.0.0.1:8765".to_string());
        let data_dir = std::env::var("WORMAIL_DATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("data"));
        let open_browser = std::env::var("WORMAIL_OPEN_BROWSER")
            .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
            .unwrap_or(true);
        Self {
            bind,
            data_dir,
            open_browser,
        }
    }
}
