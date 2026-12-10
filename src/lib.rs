//! wormail —— 本地优先的多账户邮件客户端
//!
//! 库形态便于集成测试：二进制入口 `main.rs` 只负责启动，
//! 所有业务逻辑都在这里暴露。

pub mod api;
#[cfg(windows)]
pub mod autostart;
pub mod config;
pub mod crypto;
pub mod db;
pub mod events;
pub mod export;
pub mod import;
pub mod instance;
#[cfg(windows)]
pub mod tray;
pub mod mail;
pub mod models;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use rusqlite::Connection;

use crate::models::TaskStatus;

/// 全局共享状态。桌面单用户场景，SQLite 用单连接 + 互斥锁即可。
pub struct AppState {
    pub db: Mutex<Connection>,
    pub data_dir: PathBuf,
    pub crypto: crypto::Crypto,
    pub tasks: Mutex<HashMap<String, TaskStatus>>,
    /// 当前监听地址（托盘切「仅本机 / 局域网」时会变）
    pub bind: Mutex<String>,
    /// 当前监听地址是否只对本机开放
    loopback: AtomicBool,
    /// 配置文件路径（托盘改绑定后写回这里）
    pub config_path: PathBuf,
    /// 绑定地址是否来自环境变量（环境变量优先，写回配置下次启动不生效）
    pub bind_from_env: bool,
    /// 数据目录来自哪一级配置（设置页展示用）
    pub data_dir_source: config::DataDirSource,
    /// 是否便携模式（数据在程序目录）
    pub portable_data_dir: bool,
    /// 没能放到安装目录时的原因
    pub data_dir_fallback: Option<String>,
    /// 新邮件事件广播（SSE）
    pub events: tokio::sync::broadcast::Sender<events::MailEvent>,
}

impl AppState {
    pub fn new(data_dir: impl AsRef<Path>) -> Result<Arc<Self>> {
        Self::build(data_dir, config::DEFAULT_BIND, PathBuf::new(), false)
    }

    pub fn with_bind(data_dir: impl AsRef<Path>, bind: &str) -> Result<Arc<Self>> {
        Self::build(data_dir, bind, PathBuf::new(), false)
    }

    pub fn from_config(config: &config::Config) -> Result<Arc<Self>> {
        let bind_from_env = std::env::var("WORMAIL_BIND")
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false);
        let mut state = Self::build(
            &config.data_dir,
            &config.bind,
            config.config_path.clone(),
            bind_from_env,
        )?;
        Self::apply_config(&mut state, config);
        Ok(state)
    }

    /// 把配置文件里的展示信息补进状态（`Arc` 内部字段，构造时才能改）。
    fn apply_config(state: &mut Arc<Self>, config: &config::Config) -> () {
        // SAFETY: 这里刚从 `build` 拿到唯一的 Arc，还没有克隆给别处，可以安全拿到 &mut
        if let Some(inner) = Arc::get_mut(state) {
            inner.data_dir_source = config.data_dir_source;
            inner.portable_data_dir = config.portable_data_dir;
            inner.data_dir_fallback = config.data_dir_fallback.clone();
        }
    }

    /// 当前监听地址。
    pub fn bind_string(&self) -> String {
        self.bind.lock().unwrap().clone()
    }

    /// 是否只监听本机。
    pub fn is_loopback(&self) -> bool {
        self.loopback.load(Ordering::Relaxed)
    }

    /// 广播一个事件（没有订阅者时忽略错误）。
    pub fn publish(&self, event: events::MailEvent) {
        let _ = self.events.send(event);
    }

    /// 运行时切换监听地址（真正重绑监听器在 main 里做）。
    pub fn set_bind(&self, bind: &str) {
        *self.bind.lock().unwrap() = bind.to_string();
        self.loopback
            .store(config::bind_is_loopback(bind), Ordering::Relaxed);
    }

    fn build(
        data_dir: impl AsRef<Path>,
        bind: &str,
        config_path: PathBuf,
        bind_from_env: bool,
    ) -> Result<Arc<Self>> {
        let data_dir = data_dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&data_dir)
            .with_context(|| format!("无法创建数据目录 {}", data_dir.display()))?;
        let conn = db::open(&data_dir.join("wormail.db"))?;
        // 修正历史 POP3 邮件里被写成"当前时间"的发送时间
        match mail::pop3_sync::repair_missing_dates(&conn) {
            Ok(0) => {}
            Ok(n) => tracing::info!("已修正 {n} 封 POP3 邮件的发送时间"),
            Err(err) => tracing::warn!("修复 POP3 邮件时间失败: {err}"),
        }
        // 合并重复的系统文件夹（IMAP 映射可能与默认文件夹重名同类型）
        if let Ok(accounts) = db::queries::list_accounts(&conn) {
            for account in accounts {
                match db::queries::normalize_system_folders(&conn, account.id) {
                    Ok(0) => {}
                    Ok(n) => tracing::info!("账户 {} 合并了 {n} 个重复系统文件夹", account.id),
                    Err(err) => tracing::warn!("合并系统文件夹失败: {err}"),
                }
            }
        }
        let crypto = crypto::Crypto::load_or_create(&data_dir)?;
        // 清理上次未完成的备份上传 / 流式导出临时文件
        let _ = std::fs::remove_dir_all(data_dir.join("backup-tmp"));
        let _ = std::fs::remove_dir_all(data_dir.join("tmp"));
        // 上次导入中断可能留下临时文件
        let _ = std::fs::remove_dir_all(data_dir.join("upload-tmp"));
        Ok(Arc::new(Self {
            db: Mutex::new(conn),
            data_dir,
            crypto,
            tasks: Mutex::new(HashMap::new()),
            bind: Mutex::new(bind.to_string()),
            loopback: AtomicBool::new(config::bind_is_loopback(bind)),
            config_path,
            bind_from_env,
            data_dir_source: config::DataDirSource::Platform,
            portable_data_dir: false,
            data_dir_fallback: None,
            events: tokio::sync::broadcast::channel(64).0,
        }))
    }

    /// 打开数据库（重连场景，如备份恢复后替换文件）。
    pub fn reopen_db(&self) -> Result<()> {
        let conn = db::open(&self.data_dir.join("wormail.db"))?;
        *self.db.lock().unwrap() = conn;
        Ok(())
    }
}

/// 构造完整的 HTTP 应用（供 main 与测试共用）。
pub fn build_app(state: Arc<AppState>) -> axum::Router {
    api::router(state)
}
