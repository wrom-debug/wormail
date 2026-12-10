//! 导出与恢复：全量快照、安全副本、撤销恢复、按文件夹导出 zip。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use rusqlite::{params, Connection};

use crate::crypto::Crypto;
use crate::db;
use crate::db::queries;
use crate::AppState;

/// 安全副本固定占一个槽位：`data/backups/pre-restore.db`。
pub const RESTORE_SNAPSHOT: &str = "pre-restore.db";

pub fn backups_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("backups")
}

pub fn snapshot_path(data_dir: &Path) -> PathBuf {
    backups_dir(data_dir).join(RESTORE_SNAPSHOT)
}

fn ensure_parent(out: &Path) -> Result<()> {
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .with_context(|| format!("无法创建导出目录 {}", parent.display()))?;
        }
    }
    Ok(())
}

fn remove_if_exists(path: &Path) -> Result<()> {
    if path.exists() {
        fs::remove_file(path).with_context(|| format!("无法覆盖已存在文件 {}", path.display()))?;
    }
    Ok(())
}

/// 全量快照：VACUUM INTO（合并 WAL，生成可直接恢复的独立库文件）。
/// 导出前先清掉历史软删除邮件，避免备份包里带着界面上已不可见的数据。
pub fn export_full(conn: &Connection, out: &Path) -> Result<()> {
    let purged = db::purge_soft_deleted(conn)?;
    if purged > 0 {
        tracing::info!("导出前清理了 {purged} 封历史软删除邮件");
    }
    ensure_parent(out)?;
    remove_if_exists(out)?;
    conn.execute("VACUUM INTO ?1", [out.to_string_lossy().to_string()])
        .with_context(|| format!("全量导出到 {} 失败", out.display()))?;
    Ok(())
}

/// 覆盖数据库文件前的安全副本（替换前拍快照）。
pub fn create_safety_snapshot(conn: &Connection, data_dir: &Path) -> Result<PathBuf> {
    let path = snapshot_path(data_dir);
    export_full(conn, &path)?;
    Ok(path)
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn release_db_files(state: &AppState) -> Result<()> {
    // 把当前连接换成内存库，释放文件句柄
    {
        let mut guard = state.db.lock().unwrap();
        *guard = db::open_in_memory()?;
    }
    Ok(())
}

fn remove_db_files(state: &AppState) -> Result<()> {
    let db_path = state.data_dir.join("wormail.db");
    for suffix in ["", "-wal", "-shm"] {
        let p = PathBuf::from(format!("{}{}", db_path.display(), suffix));
        if p.exists() {
            fs::remove_file(&p).with_context(|| format!("删除 {} 失败", p.display()))?;
        }
    }
    Ok(())
}

/// 把当前库里所有「本机密钥解不开」的密码清空，返回需要重填的邮箱。
pub fn clear_undecryptable_passwords(conn: &Connection, crypto: &Crypto) -> Result<Vec<String>> {
    let rows: Vec<(i64, String, String)> = {
        let mut stmt = conn.prepare(
            "SELECT id, email_address, password_enc FROM accounts \
             WHERE password_enc IS NOT NULL AND password_enc <> ''",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut failed = Vec::new();
    for (id, email, enc) in rows {
        if crypto.decrypt(&enc).is_err() {
            conn.execute(
                "UPDATE accounts SET password_enc = NULL, updated_at = ?2 WHERE id = ?1",
                params![id, now_secs()],
            )?;
            failed.push(email);
        }
    }
    Ok(failed)
}

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct RestoreOutcome {
    /// 替换前生成的安全副本路径
    pub snapshot_path: Option<String>,
    /// 密码无法解密、需要重新填写的账户邮箱
    pub password_required: Vec<String>,
}

/// 全量替换恢复：先给当前数据拍安全副本，再整库换成备份。
pub fn restore_replace(state: &AppState, src: &Path) -> Result<RestoreOutcome> {
    validate_backup(src)?;
    // 连接异常（例如上次恢复中途失败留下内存库）时不要拍副本，否则会把空库当成“安全副本”
    {
        let conn = state.db.lock().unwrap();
        if conn.path().is_none() {
            bail!("当前数据库连接异常（不是文件数据库），请重启应用后再恢复");
        }
    }

    // 1) 替换前先留退路；失败就中止，绝不在没有副本的情况下覆盖
    let snapshot = {
        let conn = state.db.lock().unwrap();
        create_safety_snapshot(&conn, &state.data_dir)?
    };

    // 2) 先把备份复制到临时位置（失败的话旧库还没动）
    let db_path = state.data_dir.join("wormail.db");
    let staged = state.data_dir.join("wormail.db.incoming");
    remove_if_exists(&staged)?;
    fs::copy(src, &staged)
        .with_context(|| format!("复制备份到 {} 失败", staged.display()))?;

    // 3) 释放句柄 → 删除旧库文件 → 新库上位
    release_db_files(state)?;
    remove_db_files(state)?;
    fs::rename(&staged, &db_path)
        .with_context(|| format!("启用新数据库 {} 失败", db_path.display()))?;

    // 4) 重新打开（内部会跑 schema / 迁移）
    state.reopen_db()?;

    // 5) 换机后密码密文可能解不开：清空并提示，避免「显示已保存但收信失败」
    let failed = {
        let conn = state.db.lock().unwrap();
        clear_undecryptable_passwords(&conn, &state.crypto)?
    };

    Ok(RestoreOutcome {
        snapshot_path: Some(snapshot.to_string_lossy().to_string()),
        password_required: failed,
    })
}

/// 一键撤销：把安全副本换回主库，同时把撤销前的状态更新为新的安全副本。
pub fn undo_restore(state: &AppState) -> Result<RestoreOutcome> {
    let snap = snapshot_path(&state.data_dir);
    if !snap.exists() {
        bail!("没有可撤销的安全副本");
    }
    validate_backup(&snap)?;

    let db_path = state.data_dir.join("wormail.db");
    let swap = backups_dir(&state.data_dir).join(".pre-undo.swap");

    // 先把当前库写盘完整，再让出句柄
    {
        let conn = state.db.lock().unwrap();
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }
    release_db_files(state)?;

    // 当前库搬到中转位置；失败要能回滚
    if swap.exists() {
        let _ = fs::remove_file(&swap);
    }
    for suffix in ["-wal", "-shm"] {
        let p = PathBuf::from(format!("{}{}", db_path.display(), suffix));
        if p.exists() {
            fs::remove_file(&p).with_context(|| format!("删除 {} 失败", p.display()))?;
        }
    }
    fs::rename(&db_path, &swap)
        .with_context(|| format!("无法移走当前数据库 {}", db_path.display()))?;

    if let Err(err) = fs::copy(&snap, &db_path) {
        // 回滚：把原库移回去
        let _ = fs::rename(&swap, &db_path);
        let _ = state.reopen_db();
        return Err(anyhow!("撤销恢复失败：{err}"));
    }

    state.reopen_db()?;

    // 槽位更新为「撤销前」的状态，便于来回切换
    let _ = fs::remove_file(&snap);
    fs::rename(&swap, &snap).context("更新安全副本失败（原数据仍在 backups/.pre-undo.swap）")?;

    let failed = {
        let conn = state.db.lock().unwrap();
        clear_undecryptable_passwords(&conn, &state.crypto)?
    };

    Ok(RestoreOutcome {
        snapshot_path: Some(snap.to_string_lossy().to_string()),
        password_required: failed,
    })
}

/// 安全副本的元信息（没有则为 null）。
pub fn snapshot_info(data_dir: &Path) -> serde_json::Value {
    let path = snapshot_path(data_dir);
    let meta = match fs::metadata(&path) {
        Ok(meta) => meta,
        Err(_) => return serde_json::Value::Null,
    };
    let created_at = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let account_count = db::open_readonly(&path)
        .ok()
        .and_then(|conn| {
            conn.query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get::<_, i64>(0))
                .ok()
        })
        .unwrap_or(0);
    serde_json::json!({
        "exists": true,
        "path": path.to_string_lossy(),
        "size_bytes": meta.len(),
        "created_at": created_at,
        "account_count": account_count,
    })
}

/// 校验一个文件是否是结构完整的 wormail 备份库。
pub fn validate_backup(path: &Path) -> Result<()> {
    if !path.exists() {
        bail!("备份文件不存在：{}", path.display());
    }
    let conn = db::open_readonly(path)?;
    let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if integrity != "ok" {
        bail!("备份文件完整性检查失败：{integrity}");
    }
    for table in ["accounts", "folders", "messages", "attachments", "settings"] {
        let exists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
            [table],
            |r| r.get(0),
        )?;
        if exists == 0 {
            bail!("备份文件缺少表 {table}");
        }
    }
    Ok(())
}

/// 汇总一个备份库的内容，供前端在恢复前预览。
pub fn summarize_backup(path: &Path) -> Result<serde_json::Value> {
    validate_backup(path)?;
    let conn = db::open_readonly(path)?;

    let accounts: Vec<serde_json::Value> = {
        let mut stmt = conn.prepare(
            "SELECT id, email_address, display_name, protocol FROM accounts ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(serde_json::json!({
                "id": r.get::<_, i64>(0)?,
                "email_address": r.get::<_, String>(1)?,
                "display_name": r.get::<_, Option<String>>(2)?,
                "protocol": r.get::<_, String>(3)?,
            }))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let count = |sql: &str| -> Result<i64> { Ok(conn.query_row(sql, [], |r| r.get(0))?) };
    let folders: Vec<serde_json::Value> = {
        let mut stmt = conn.prepare(
            "SELECT f.id, f.account_id, f.parent_id, f.name, f.type,
                    (SELECT COUNT(*) FROM messages m WHERE m.folder_id = f.id AND m.is_deleted = 0)
             FROM folders f ORDER BY f.account_id, f.sort_order, f.id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(serde_json::json!({
                "id": r.get::<_, i64>(0)?,
                "account_id": r.get::<_, i64>(1)?,
                "parent_id": r.get::<_, Option<i64>>(2)?,
                "name": r.get::<_, String>(3)?,
                "type": r.get::<_, String>(4)?,
                "message_count": r.get::<_, i64>(5)?,
            }))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let folder_count = count("SELECT COUNT(*) FROM folders")?;
    let message_count = count("SELECT COUNT(*) FROM messages WHERE is_deleted = 0")?;
    let attachment_count = count("SELECT COUNT(*) FROM attachments")?;
    // 兼容 v1.0 老备份（没有通讯录表）
    let has_table = |name: &str| -> Result<bool> {
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
            [name],
            |r| r.get::<_, i64>(0),
        )? > 0)
    };
    let journal_mode: String = conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap_or_else(|_| "unknown".to_string());
    let has_contacts = has_table("contacts")?;
    let has_contact_groups = has_table("contact_groups")?;
    let contact_count = if has_table("contacts")? {
        count("SELECT COUNT(*) FROM contacts")?
    } else {
        0
    };
    let contact_group_count = if has_table("contact_groups")? {
        count("SELECT COUNT(*) FROM contact_groups")?
    } else {
        0
    };
    let size_bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);

    Ok(serde_json::json!({
        "journal_mode": journal_mode,
        "has_contacts": has_contacts,
        "has_contact_groups": has_contact_groups,
        "accounts": accounts,
        "account_count": accounts.len(),
        "folders": folders,
        "folder_count": folder_count,
        "message_count": message_count,
        "attachment_count": attachment_count,
        "contact_count": contact_count,
        "contact_group_count": contact_group_count,
        "size_bytes": size_bytes,
    }))
}

// ------------------------------- 文件夹导出 zip -------------------------------

/// 去掉文件名里的非法字符，并限制长度。
fn sanitize_name(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim().to_string();
    let limited: String = cleaned.chars().take(80).collect();
    if limited.is_empty() {
        "未命名".to_string()
    } else {
        limited
    }
}

/// 把某个文件夹「本级」的邮件（不含子文件夹）打包成 zip。
/// 返回 (zip 文件名, 邮件数量)。
pub fn export_folder_zip(conn: &Connection, folder_id: i64, out: &Path) -> Result<(String, usize)> {
    let folder = queries::get_folder(conn, folder_id)?
        .ok_or_else(|| anyhow!("文件夹 {folder_id} 不存在"))?;
    let account = queries::get_account(conn, folder.account_id)?
        .ok_or_else(|| anyhow!("账户 {} 不存在", folder.account_id))?;
    let parent_name = match folder.parent_id {
        Some(parent_id) => queries::get_folder(conn, parent_id)?.map(|f| f.name),
        None => None,
    };

    let mut parts = vec![account.email_address.clone()];
    if let Some(parent) = parent_name {
        parts.push(parent);
    }
    parts.push(folder.name.clone());
    let zip_name = format!("{}.zip", sanitize_name(&parts.join("-")));

    ensure_parent(out)?;
    remove_if_exists(out)?;

    let messages: Vec<(Option<String>, Vec<u8>)> = {
        let mut stmt = conn.prepare(
            "SELECT subject, raw_content FROM messages \
             WHERE folder_id = ?1 AND is_deleted = 0 \
             ORDER BY COALESCE(date_sent, 0) ASC, id ASC",
        )?;
        let rows = stmt.query_map([folder_id], |r| {
            Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    let file = fs::File::create(out)
        .with_context(|| format!("无法创建压缩包 {}", out.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    let mut count = 0usize;
    for (subject, raw) in &messages {
        let subject = subject.as_deref().unwrap_or("(无主题)");
        let name = format!("{:04}-{}.eml", count + 1, sanitize_name(subject));
        zip.start_file(name, options)?;
        zip.write_all(raw)?;
        count += 1;
    }
    zip.finish()?;
    Ok((zip_name, count))
}

/// 只数一下备份里的账户数量（用于拦截“恢复成空库”）。
pub fn backup_account_count(path: &Path) -> Result<i64> {
    let conn = db::open_readonly(path)?;
    Ok(conn.query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get(0))?)
}
