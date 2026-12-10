//! 运行配置：监听地址、数据目录、是否自动开浏览器。
//!
//! 取值优先级：**环境变量 > 配置文件 > 旧版 `./data` 目录 > 平台默认目录**。
//! 这样开发时行为不变（仍是 `./data`），打包给普通用户时也不会因为
//! 「当前工作目录不可写」而启动失败。

use std::path::{Path, PathBuf};

use serde_json::Value;

/// 默认监听地址：只对本机开放。
pub const DEFAULT_BIND: &str = "127.0.0.1:8765";
/// 配置文件名（放在平台配置目录里）。
pub const CONFIG_FILE: &str = "config.json";
/// 旧版本使用的工作目录数据目录名。
const LEGACY_DATA_DIR: &str = "data";

#[derive(Debug, Clone)]
pub struct Config {
    pub bind: String,
    pub data_dir: PathBuf,
    /// 启动后是否尝试自动打开浏览器
    pub open_browser: bool,
    /// 实际读取的配置文件路径（可能不存在）
    pub config_path: PathBuf,
    /// 数据目录是否来自旧版 `./data`（用于日志提示）
    pub legacy_data_dir: bool,
}

impl Config {
    /// 兼容旧入口名。
    pub fn from_env() -> Self {
        Self::load()
    }

    pub fn load() -> Self {
        let config_path = platform_config_dir().join(CONFIG_FILE);
        let file: Value = std::fs::read_to_string(&config_path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or(Value::Null);

        let file_str = |key: &str| -> Option<String> {
            file.get(key)
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string)
        };

        let bind = env_non_empty("WORMAIL_BIND")
            .or_else(|| file_str("bind"))
            .unwrap_or_else(|| DEFAULT_BIND.to_string());

        // 配置文件里的相对路径按「配置文件所在目录」解析，环境变量的相对路径按当前目录解析
        let (data_dir, legacy_data_dir) = if let Some(dir) = env_non_empty("WORMAIL_DATA") {
            (PathBuf::from(dir), false)
        } else if let Some(dir) = file_str("data_dir") {
            let path = PathBuf::from(dir);
            let path = if path.is_absolute() {
                path
            } else {
                config_path.parent().unwrap_or(Path::new(".")).join(path)
            };
            (path, false)
        } else if Path::new(LEGACY_DATA_DIR).is_dir() {
            (PathBuf::from(LEGACY_DATA_DIR), true)
        } else {
            (platform_data_dir(), false)
        };

        let open_browser = env_non_empty("WORMAIL_OPEN_BROWSER")
            .map(|value| value != "0" && !value.eq_ignore_ascii_case("false"))
            .or_else(|| file.get("open_browser").and_then(Value::as_bool))
            .unwrap_or(true);

        Self {
            bind,
            data_dir,
            open_browser,
            config_path,
            legacy_data_dir,
        }
    }
}

/// 数据目录里的日志文件。
pub fn log_path(data_dir: &Path) -> PathBuf {
    data_dir.join("server.log")
}

/// 监听地址是否只对本机开放（决定登录页文案与局域网提示）。
pub fn bind_is_loopback(bind: &str) -> bool {
    let host = bind
        .rsplit_once(':')
        .map(|(host, _)| host)
        .unwrap_or(bind)
        .trim_start_matches('[')
        .trim_end_matches(']');
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

fn home_dir() -> Option<PathBuf> {
    env_path("HOME").or_else(|| env_path("USERPROFILE"))
}

/// 平台默认数据目录（用户可写，与工作目录无关）。
pub fn platform_data_dir() -> PathBuf {
    if cfg!(windows) {
        env_path("LOCALAPPDATA")
            .or_else(|| env_path("APPDATA"))
            .map(|dir| dir.join("wormail"))
            .unwrap_or_else(|| PathBuf::from(".wormail-data"))
    } else if cfg!(target_os = "macos") {
        home_dir()
            .map(|home| home.join("Library/Application Support/wormail"))
            .unwrap_or_else(|| PathBuf::from(".wormail-data"))
    } else {
        env_path("XDG_DATA_HOME")
            .map(|dir| dir.join("wormail"))
            .or_else(|| home_dir().map(|home| home.join(".local/share/wormail")))
            .unwrap_or_else(|| PathBuf::from(".wormail-data"))
    }
}

/// 平台默认配置目录（存放 config.json）。
pub fn platform_config_dir() -> PathBuf {
    if cfg!(windows) {
        env_path("APPDATA")
            .map(|dir| dir.join("wormail"))
            .unwrap_or_else(|| PathBuf::from("."))
    } else if cfg!(target_os = "macos") {
        home_dir()
            .map(|home| home.join("Library/Application Support/wormail"))
            .unwrap_or_else(|| PathBuf::from("."))
    } else {
        env_path("XDG_CONFIG_HOME")
            .map(|dir| dir.join("wormail"))
            .or_else(|| home_dir().map(|home| home.join(".config/wormail")))
            .unwrap_or_else(|| PathBuf::from("."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_detection() {
        assert!(bind_is_loopback("127.0.0.1:8765"));
        assert!(bind_is_loopback("localhost:8765"));
        assert!(bind_is_loopback("[::1]:8765"));
        assert!(bind_is_loopback("::1:8765"));
        assert!(!bind_is_loopback("0.0.0.0:8765"));
        assert!(!bind_is_loopback("192.168.1.5:8765"));
    }

    #[test]
    fn platform_dirs_are_absolute_or_fallback() {
        let data = platform_data_dir();
        let config = platform_config_dir();
        assert!(!data.as_os_str().is_empty());
        assert!(!config.as_os_str().is_empty());
    }
}
