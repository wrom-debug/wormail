//! 新邮件事件广播：定时/手动收取完成后推给浏览器（SSE）。

use serde::Serialize;

/// 一次收取的结果，前端据此提示、刷新计数、弹桌面通知。
#[derive(Debug, Clone, Serialize)]
pub struct MailEvent {
    pub kind: &'static str,
    pub account_id: i64,
    pub inserted: i64,
    pub skipped: i64,
    pub failed: i64,
    pub at: i64,
}

impl MailEvent {
    pub fn synced(account_id: i64, inserted: i64, skipped: i64, failed: i64) -> Self {
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        Self {
            kind: "sync",
            account_id,
            inserted,
            skipped,
            failed,
            at,
        }
    }
}
