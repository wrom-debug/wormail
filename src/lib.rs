//! wormail —— 本地优先的多账户邮件客户端
//!
//! 库形态便于集成测试：二进制入口 `main.rs` 只负责启动，
//! 所有业务逻辑都在这里暴露。

pub mod api;
pub mod config;
pub mod crypto;
pub mod db;
pub mod export;
pub mod import;
pub mod instance;
pub mod mail;
pub mod models;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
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
    /// 实际监听地址（登录页文案与局域网提示用）
    pub bind: String,
    /// 监听地址是否只对本机开放
    pub loopback: bool,
}

impl AppState {
    pub fn new(data_dir: impl AsRef<Path>) -> Result<Arc<Self>> {
        Self::with_bind(data_dir, config::DEFAULT_BIND)
    }

    pub fn with_bind(data_dir: impl AsRef<Path>, bind: &str) -> Result<Arc<Self>> {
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
        Ok(Arc::new(Self {
            db: Mutex::new(conn),
            data_dir,
            crypto,
            tasks: Mutex::new(HashMap::new()),
            bind: bind.to_string(),
            loopback: config::bind_is_loopback(bind),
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
