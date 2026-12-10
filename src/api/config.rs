//! 当前运行配置：给「设置 → 当前配置」用的只读信息。
//!
//! 数据目录有多级来源（环境变量 / 配置文件 / 旧版 `./data` / 用户目录旧库 /
//! 便携 / 平台默认），这里把「实际用的目录 + 来源 + 回退原因」一次说清楚，
//! 顺便给出日志、配置文件、监听地址、本机所有局域网 IP。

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

    let exe_path = std::env::current_exe()
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_default();
    let config_exists = state.config_path.exists();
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
        "exe_path": exe_path,
        "data_dir": state.data_dir.to_string_lossy(),
        "data_dir_source": state.data_dir_source.label(),
        "portable": state.portable_data_dir,
        "data_dir_fallback": state.data_dir_fallback,
        "config_path": state.config_path.to_string_lossy(),
        "config_exists": config_exists,
        "log_path": config::log_path(&state.data_dir).to_string_lossy(),
        "bind": bind,
        "loopback": state.is_loopback(),
        "bind_from_env": state.bind_from_env,
        "share_url": config::share_url(&state.bind_string(), port),
        "lan_ips": lan_ips,
    })))
}
