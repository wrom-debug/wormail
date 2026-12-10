//! 运行配置：监听地址、数据目录、是否自动开浏览器。
//!
//! 取值优先级：
//! **环境变量 > 配置文件 > 旧版 `./data` > 程序所在目录下的 `data` > 平台默认目录**。
//!
//! 也就是说：便携版会把数据放在安装目录旁边（`<安装目录>\data`）；
//! 如果安装目录不可写（例如装在 `C:\Program Files` 且不是管理员运行），
//! 自动退到 `%LOCALAPPDATA%\wormail`，并在日志里说明原因。

use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::path::{Path, PathBuf};

use serde_json::Value;

/// 默认监听地址：只对本机开放。
pub const DEFAULT_BIND: &str = "127.0.0.1:8765";
/// 配置文件名（放在平台配置目录里）。
pub const CONFIG_FILE: &str = "config.json";
/// 旧版本使用的工作目录数据目录名。
const LEGACY_DATA_DIR: &str = "data";

/// 数据目录最终来自哪一级配置（用来说明「为什么是这个目录」）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DataDirSource {
    /// 环境变量 WORMAIL_DATA
    Env,
    /// config.json 的 data_dir
    ConfigFile,
    /// 旧版工作目录下的 ./data
    Legacy,
    /// 用户目录里的旧库（1.2.0 及更早的位置，升级保留）
    UserLegacy,
    /// 程序所在目录下的 data（便携）
    Portable,
    /// 平台默认目录
    #[default]
    Platform,
}

impl DataDirSource {
    pub fn label(self) -> &'static str {
        match self {
            DataDirSource::Env => "环境变量 WORMAIL_DATA",
            DataDirSource::ConfigFile => "配置文件 data_dir",
            DataDirSource::Legacy => "旧版 ./data",
            DataDirSource::UserLegacy => "用户目录旧库（升级保留）",
            DataDirSource::Portable => "便携（程序所在目录）",
            DataDirSource::Platform => "平台默认目录",
        }
    }
}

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
    /// 数据目录是否放在程序所在目录旁边（便携模式）
    pub portable_data_dir: bool,
    /// 为什么没能把数据放在安装目录（不可写时给出原因）
    pub data_dir_fallback: Option<String>,
    /// 数据目录来源
    pub data_dir_source: DataDirSource,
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
        let mut portable_data_dir = false;
        let mut data_dir_fallback = None;
        let mut data_dir_source = DataDirSource::Platform;
        let (data_dir, legacy_data_dir) = if let Some(dir) = env_non_empty("WORMAIL_DATA") {
            data_dir_source = DataDirSource::Env;
            (PathBuf::from(dir), false)
        } else if let Some(dir) = file_str("data_dir") {
            data_dir_source = DataDirSource::ConfigFile;
            let path = PathBuf::from(dir);
            let path = if path.is_absolute() {
                path
            } else {
                config_path.parent().unwrap_or(Path::new(".")).join(path)
            };
            (path, false)
        } else if Path::new(LEGACY_DATA_DIR).is_dir() {
            data_dir_source = DataDirSource::Legacy;
            (PathBuf::from(LEGACY_DATA_DIR), true)
        } else {
            let platform = platform_data_dir();
            if platform.join("wormail.db").exists() {
                data_dir_source = DataDirSource::UserLegacy;
                // 老版本（1.2.0 及更早）把数据放在用户目录：继续用，避免升级后
                // 看起来「邮件全没了」。想搬去安装目录可以手动移动或改 data_dir。
                (platform, false)
            } else {
                // 优先把数据放在程序旁边（安装目录下的 data）；装在 Program Files
                // 这类不可写位置时自动退到用户目录
                match program_dir() {
                    Some(dir) => {
                        let candidate = dir.join(LEGACY_DATA_DIR);
                        if is_writable_dir(&candidate) {
                            portable_data_dir = true;
                            data_dir_source = DataDirSource::Portable;
                            (candidate, false)
                        } else {
                            data_dir_fallback = Some(format!(
                                "程序目录 {} 不可写（可能需要管理员权限），数据改放用户目录",
                                dir.display()
                            ));
                            (platform, false)
                        }
                    }
                    None => (platform, false),
                }
            }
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
            portable_data_dir,
            data_dir_fallback,
            data_dir_source,
        }
    }
}

/// 程序自己所在的目录（`wormail.exe` 的父目录）。
fn program_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
}

/// 目录能不能真正写进去（建目录 + 写探针文件）。
fn is_writable_dir(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".wormail-write-test");
    match std::fs::write(&probe, b"1") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// 把监听地址写回配置文件（保留其它字段）。
/// 环境变量 `WORMAIL_BIND` 优先级更高，写了也不会覆盖它。
pub fn save_bind(config_path: &Path, bind: &str) -> anyhow::Result<()> {
    let mut value: Value = std::fs::read_to_string(config_path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    if !value.is_object() {
        value = serde_json::json!({});
    }
    if let Some(object) = value.as_object_mut() {
        object.insert("bind".to_string(), Value::String(bind.to_string()));
    }
    if let Some(parent) = config_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(config_path, serde_json::to_vec_pretty(&value)?)?;
    Ok(())
}

/// 本机局域网 IPv4（UDP connect 只查路由表，不产生实际流量）。
pub fn lan_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(8, 8, 8, 8), 80)).ok()?;
    socket.local_addr().ok().map(|addr| addr.ip())
}

/// 本机所有可用的局域网 IPv4（多网卡时会有多个），附带网卡名。
///
/// 会尽量把「最可能是 Wi-Fi / 有线」的排前面：私有网段加分，docker / 虚拟网卡 /
/// 回环 / 链路本地减分（仍然保留，用户可以在设置里自己选）。
pub fn lan_addresses() -> Vec<(String, IpAddr)> {
    let mut scored: Vec<(i32, String, IpAddr)> = Vec::new();
    if let Ok(interfaces) = if_addrs::get_if_addrs() {
        for interface in interfaces {
            if interface.is_loopback() {
                continue;
            }
            let IpAddr::V4(ip) = interface.ip() else {
                continue;
            };
            if ip.is_loopback() || ip.is_link_local() {
                continue;
            }
            let name = interface.name.clone();
            let lowered = name.to_lowercase();
            let mut score = 0;
            let octets = ip.octets();
            match octets {
                [192, 168, _, _] => score += 30,
                [10, _, _, _] => score += 20,
                [172, b, _, _] if (16..=31).contains(&b) => score += 15,
                [100, b, _, _] if (64..=127).contains(&b) => score -= 20, // CGNAT / Tailscale
                _ => {}
            }
            for virtual_mark in [
                "docker", "br-", "veth", "virbr", "vmnet", "vbox", "tap", "tun", "lo", "veth",
                "vethernet", "npcap", "loopback",
            ] {
                if lowered.contains(virtual_mark) {
                    score -= 25;
                    break;
                }
            }
            if lowered.contains("wi-fi") || lowered.contains("wifi") || lowered.contains("wlan") {
                score += 10;
            }
            if lowered.contains("ethernet") || lowered.contains("以太网") {
                score += 8;
            }
            scored.push((score, name, IpAddr::V4(ip)));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.to_string().cmp(&b.2.to_string())));
    scored
        .into_iter()
        .map(|(_, name, ip)| (name, ip))
        .collect()
}

/// 手机扫码/访问用的地址：绑定局域网时用局域网 IP，仅本机时给 127.0.0.1。
pub fn share_url(bind: &str, port: u16) -> String {
    if bind_is_loopback(bind) {
        return format!("http://127.0.0.1:{port}");
    }
    match lan_addresses().into_iter().next() {
        Some((_, ip)) => format!("http://{ip}:{port}"),
        None => format!("http://<本机局域网IP>:{port}"),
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
    fn save_bind_writes_and_preserves_other_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/config.json");
        save_bind(&path, "0.0.0.0:9000").unwrap();
        let value: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(value["bind"], "0.0.0.0:9000");

        std::fs::write(&path, r#"{"data_dir":"/x","bind":"127.0.0.1:1"}"#).unwrap();
        save_bind(&path, "127.0.0.1:8765").unwrap();
        let value: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(value["bind"], "127.0.0.1:8765");
        assert_eq!(value["data_dir"], "/x", "其它字段不能被覆盖掉");
    }

    #[test]
    fn platform_dirs_are_absolute_or_fallback() {
        let data = platform_data_dir();
        let config = platform_config_dir();
        assert!(!data.as_os_str().is_empty());
        assert!(!config.as_os_str().is_empty());
    }
}
