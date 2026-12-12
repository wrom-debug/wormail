//! 当前运行配置：给「设置 → 当前配置」用的只读信息。
//!
//! 两种形态：
//! - 便携版：配置（config.json）与数据（data/）都在程序目录。
//! - 安装版：配置固定在平台配置目录；数据目录由 config.json 的 `data_dir` 指定。
//! 这里把运行形态、程序/配置/数据/日志路径、可写状态一次说清楚。

use axum::extract::State;
use axum::Json;

use super::error::ApiResult;
use super::tasks::SharedState;
use crate::config;

pub async fn get(State(state): State<SharedState>) -> ApiResult<Json<serde_json::Value>> {
    let bind = state.bind_string();
    let port = bind
        .rsplit_once(':')
        .and_then(|(_, port)| port.parse::<u16>().ok())
        .unwrap_or(8765);

    let exe_path_buf = std::env::current_exe().ok();
    let exe_path = exe_path_buf
        .as_ref()
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_default();
    let install_dir = exe_path_buf
        .as_ref()
        .and_then(|path| path.parent().map(|dir| dir.to_string_lossy().to_string()))
        .unwrap_or_default();
    let config_exists = state.config_path.exists();
    let data_dir_writable = config::validate_data_dir(&state.data_dir).is_ok();
    let config_writable = config::config_dir_writable(&state.config_path);
    let mode = if state.portable_data_dir {
        "portable"
    } else {
        "installed"
    };
    let lan_ips: Vec<serde_json::Value> = config::lan_addresses()
        .into_iter()
        .map(|(name, ip)| {
            serde_json::json!({
                "name": name,
                "ip": ip.to_string(),
                "url": format!("http://{ip}:{port}"),
            })
        })
        .collect();

    Ok(Json(serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "platform": format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        "mode": mode,
        "exe_path": exe_path,
        "install_dir": install_dir,
        "data_dir": state.data_dir.to_string_lossy(),
        "data_dir_source": state.data_dir_source.label(),
        "data_dir_writable": data_dir_writable,
        "portable": state.portable_data_dir,
        "config_path": state.config_path.to_string_lossy(),
        "config_exists": config_exists,
        "config_writable": config_writable,
        "log_path": config::log_path(&state.data_dir).to_string_lossy(),
        "bind": bind,
        "loopback": state.is_loopback(),
        "bind_from_env": state.bind_from_env,
        "share_url": config::share_url(&state.bind_string(), port),
        "lan_ips": lan_ips,
    })))
}
