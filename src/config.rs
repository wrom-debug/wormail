//! 运行配置：监听地址、数据目录、是否自动开浏览器。
//!
//! 两种运行形态：
//! - **便携版**：exe 同目录存在 `config.json` → 配置、数据（`<exe目录>\data`）都在 exe 旁边。
//! - **安装版**：配置固定在平台配置目录（Windows `%APPDATA%\wormail`），数据默认在平台数据目录
//!   （Windows `%LOCALAPPDATA%\wormail`），可被 config.json 的绝对 `data_dir` 覆盖。
//!
//! 优先级：**环境变量 `WORMAIL_DATA` > 便携标记 > config.json 的 `data_dir` > 平台默认目录**。
//! 不再按“当前工作目录”猜 `./data`；所有相对路径都相对 exe 目录解析。

use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::path::{Path, PathBuf};

use serde_json::Value;

/// 默认监听地址：只对本机开放。
pub const DEFAULT_BIND: &str = "127.0.0.1:8765";
/// 配置文件名（安装版在平台配置目录，便携版在 exe 同目录）。
pub const CONFIG_FILE: &str = "config.json";
/// 便携版默认的数据子目录名。
const DATA_DIR_NAME: &str = "data";

/// 数据目录最终来自哪一级配置（用来说明「为什么是这个目录」）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DataDirSource {
    /// 环境变量 WORMAIL_DATA
    Env,
    /// config.json 的 data_dir
    ConfigFile,
    /// 便携模式（exe 同目录的 data）
    Portable,
    /// 平台默认数据目录
    #[default]
    Platform,
}

impl DataDirSource {
    pub fn label(self) -> &'static str {
        match self {
            DataDirSource::Env => "环境变量 WORMAIL_DATA",
            DataDirSource::ConfigFile => "配置文件 data_dir",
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
    /// 便携模式：exe 同目录有 config.json，配置与数据都放在 exe 旁边
    pub portable_data_dir: bool,
    /// 数据目录来源
    pub data_dir_source: DataDirSource,
    /// 程序所在目录（安装器/提示信息用）
    pub install_dir: PathBuf,
}

impl Config {
    /// 兼容旧入口名。
    pub fn from_env() -> Self {
        Self::load()
    }

    pub fn load() -> Self {
        let install_dir = program_dir()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

        // 便携标记：exe 同目录存在 config.json
        let portable = install_dir.join(CONFIG_FILE).exists();
        let config_path = if portable {
            install_dir.join(CONFIG_FILE)
        } else {
            platform_config_dir().join(CONFIG_FILE)
        };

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

        // 环境变量的相对路径按 exe 目录解析，保证从快捷方式/自启动启动时也稳定。
        let base_dir = install_dir.clone();
        let resolve_env_path = move |value: String| -> PathBuf {
            let path = PathBuf::from(value);
            if path.is_absolute() {
                path
            } else {
                base_dir.join(path)
            }
        };
        // config.json 里的相对路径按 config 文件所在目录解析。
        let config_parent = config_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| install_dir.clone());
        let resolve_config_path = move |value: String| -> PathBuf {
            let path = PathBuf::from(value);
            if path.is_absolute() {
                path
            } else {
                config_parent.join(path)
            }
        };

        let data_dir_source;
        let data_dir = if let Some(dir) = env_non_empty("WORMAIL_DATA") {
            data_dir_source = DataDirSource::Env;
            resolve_env_path(dir)
        } else if let Some(dir) = file_str("data_dir") {
            data_dir_source = DataDirSource::ConfigFile;
            resolve_config_path(dir)
        } else if portable {
            data_dir_source = DataDirSource::Portable;
            install_dir.join(DATA_DIR_NAME)
        } else {
            data_dir_source = DataDirSource::Platform;
            platform_data_dir()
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
            portable_data_dir: portable,
            data_dir_source,
            install_dir,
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

/// 校验数据目录是否可用：绝对路径、非磁盘根/用户主目录、能创建且可写。
/// 安装器通过 `--check-data-dir` 调用它，运行时启动前也会再调一次（双保险）。
pub fn validate_data_dir(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        return Err("数据目录为空".to_string());
    }
    if !path.is_absolute() {
        return Err(format!("数据目录必须是绝对路径：{}", path.display()));
    }
    // 磁盘根目录（如 C:\ 或 /）没有父目录
    if path.parent().is_none() {
        return Err(format!("不能把数据目录设为磁盘根目录：{}", path.display()));
    }
    if let Some(home) = home_dir() {
        if path == home {
            return Err(format!("不能把数据目录设为用户主目录：{}", path.display()));
        }
    }
    if let Ok(meta) = std::fs::metadata(path) {
        if !meta.is_dir() {
            return Err(format!("数据目录路径已被文件占用：{}", path.display()));
        }
    }
    if !is_writable_dir(path) {
        return Err(format!(
            "数据目录不可写：{}（请换一个可写目录，或修改配置里的 data_dir）",
            path.display()
        ));
    }
    Ok(())
}

/// 配置目录是否可写（保存监听地址等设置时需要）。
pub fn config_dir_writable(config_path: &Path) -> bool {
    match config_path.parent() {
        Some(dir) => is_writable_dir(dir),
        None => false,
    }
}

/// 写一份初始 config.json：只在字段缺失时补写，保留已有的 bind / open_browser / data_dir。
/// 安装器（`--init-config`）和首次运行都会用到。
pub fn write_initial_config(
    config_path: &Path,
    data_dir: &Path,
    install_dir: &Path,
) -> anyhow::Result<()> {
    let mut value: Value = std::fs::read_to_string(config_path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(object) = value.as_object_mut() {
        object
            .entry("data_dir")
            .or_insert_with(|| Value::String(data_dir.to_string_lossy().to_string()));
        object
            .entry("install_dir")
            .or_insert_with(|| Value::String(install_dir.to_string_lossy().to_string()));
        object.insert(
            "version".to_string(),
            Value::String(env!("CARGO_PKG_VERSION").to_string()),
        );
    }
    if let Some(parent) = config_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(config_path, serde_json::to_vec_pretty(&value)?)?;
    Ok(())
}

/// 首次运行兜底：安装版 config 缺失/损坏时生成默认配置；便携版不改动用户文件。
pub fn ensure_initial_config(config: &Config) -> anyhow::Result<()> {
    if config.portable_data_dir {
        return Ok(());
    }
    if config.config_path.exists() {
        let healthy = std::fs::read_to_string(&config.config_path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .map(|value| value.is_object())
            .unwrap_or(false);
        if healthy {
            return Ok(());
        }
        let backup = config.config_path.with_extension("json.bad");
        let _ = std::fs::rename(&config.config_path, &backup);
        tracing::warn!(
            "配置文件损坏，已备份到 {}，将重新生成默认配置",
            backup.display()
        );
    }
    write_initial_config(&config.config_path, &config.data_dir, &config.install_dir)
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
            .map(|home| home.join("Library/Application Support/wormail/data"))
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

    #[test]
    fn validate_data_dir_accepts_writable_absolute_dir() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("nested/data");
        assert!(validate_data_dir(&target).is_ok());
        assert!(target.is_dir());
    }

    #[test]
    fn validate_data_dir_rejects_relative_and_file() {
        assert!(validate_data_dir(Path::new("relative/data")).is_err());

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not-a-dir");
        std::fs::write(&file, b"x").unwrap();
        assert!(validate_data_dir(&file).is_err());
    }
}
