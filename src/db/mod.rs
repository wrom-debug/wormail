pub mod queries;

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::Connection;

pub const SCHEMA: &str = include_str!("schema.sql");

/// 打开（必要时创建）数据库，启用 WAL、外键与忙等待。
pub fn open(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("无法创建数据库目录 {}", parent.display()))?;
    }
    let conn = Connection::open(path)
        .with_context(|| format!("无法打开数据库 {}", path.display()))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;
         PRAGMA secure_delete = ON;",
    )?;
    conn.execute_batch(SCHEMA)?;
    migrate(&conn)?;
    // 老版本用 is_deleted=1 做软删除，界面上看不见但数据仍在库里；启动时清掉
    let purged = purge_soft_deleted(&conn)?;
    if purged > 0 {
        tracing::info!("已清理 {purged} 封历史软删除邮件");
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }
    queries::ensure_default_folders(&conn)?;
    ensure_fts(&conn)?;
    Ok(conn)
}

/// 全文索引版本；改变索引结构/分词方式时递增，启动会自动重建。
const FTS_VERSION: &str = "trigram-1";

fn fts_disabled() -> bool {
    matches!(
        std::env::var("WORMAIL_DISABLE_FTS").ok().as_deref(),
        Some("1") | Some("true") | Some("TRUE")
    )
}

/// 确保 FTS 索引与当前数据一致：首次/版本变化时重建一次。
fn ensure_fts(conn: &Connection) -> Result<()> {
    if fts_disabled() {
        tracing::info!("WORMAIL_DISABLE_FTS 已设置：跳过全文索引重建");
        return Ok(());
    }
    let current: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'fts_version'",
            [],
            |r| r.get(0),
        )
        .ok();
    if current.as_deref() == Some(FTS_VERSION) {
        return Ok(());
    }
    let started = std::time::Instant::now();
    conn.execute("INSERT INTO messages_fts(messages_fts) VALUES('rebuild')", [])?;
    conn.execute(
        "INSERT INTO settings (key, value) VALUES ('fts_version', ?1) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [FTS_VERSION],
    )?;
    tracing::info!(
        "全文索引已重建（{} 封，{} ms）",
        conn.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get::<_, i64>(0))
            .unwrap_or(0),
        started.elapsed().as_millis()
    );
    Ok(())
}

/// 彻底删除所有被标记为 `is_deleted = 1` 的历史软删除邮件。
///
/// 附件元数据通过外键 `ON DELETE CASCADE` 一起删除；正文与附件内容都存在
/// `messages.raw_content` 里，所以删掉行就不会残留文件。
/// 返回清除的邮件条数。
pub fn purge_soft_deleted(conn: &Connection) -> Result<usize> {
    let removed = conn.execute("DELETE FROM messages WHERE is_deleted = 1", [])?;
    Ok(removed)
}

/// 轻量迁移：为老库补上 folders.parent_id、contacts.group_id。
fn migrate(conn: &Connection) -> Result<()> {
    let has_parent: i64 = conn.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('folders') WHERE name = 'parent_id'",
        [],
        |r| r.get(0),
    )?;
    if has_parent == 0 {
        conn.execute_batch(
            "ALTER TABLE folders ADD COLUMN parent_id INTEGER REFERENCES folders(id) ON DELETE CASCADE;",
        )?;
    }
    let has_group: i64 = conn.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('contacts') WHERE name = 'group_id'",
        [],
        |r| r.get(0),
    )?;
    if has_group == 0 {
        conn.execute_batch(
            "ALTER TABLE contacts ADD COLUMN group_id INTEGER REFERENCES contact_groups(id) ON DELETE SET NULL;",
        )?;
    }
    // 索引必须等列存在后再建（老库执行 SCHEMA 时还没有 group_id）
    conn.execute_batch("CREATE INDEX IF NOT EXISTS idx_contacts_group ON contacts(group_id);")?;

    // 账户连接健康状态（老库补列）
    for (column, decl) in [
        ("last_ok_at", "INTEGER"),
        ("last_error", "TEXT"),
        ("last_error_at", "INTEGER"),
        ("last_error_kind", "TEXT"),
    ] {
        let exists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('accounts') WHERE name = ?1",
            [column],
            |r| r.get(0),
        )?;
        if exists == 0 {
            conn.execute_batch(&format!("ALTER TABLE accounts ADD COLUMN {column} {decl};"))?;
        }
    }
    Ok(())
}

/// 以只读方式打开（导出/恢复时读取外部备份文件）。
pub fn open_readonly(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("无法只读打开 {}", path.display()))?;
    Ok(conn)
}

/// 在内存里建一份空 schema 库（选择性导出用）。
pub fn open_in_memory() -> Result<Connection> {
    let conn = Connection::open_in_memory()?;
    conn.execute_batch(SCHEMA)?;
    Ok(conn)
}
