//! 导出与恢复：全量快照、选择性导出、replace / merge 恢复。

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use rusqlite::Connection;

use crate::db::{self, SCHEMA};
use crate::models::Selection;
use crate::AppState;

fn prepare_output(out: &Path) -> Result<()> {
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .with_context(|| format!("无法创建导出目录 {}", parent.display()))?;
        }
    }
    if out.exists() {
        fs::remove_file(out).with_context(|| format!("无法覆盖已存在文件 {}", out.display()))?;
    }
    Ok(())
}

/// 全量快照：VACUUM INTO（会合并 WAL）。
pub fn export_full(conn: &Connection, out: &Path) -> Result<()> {
    prepare_output(out)?;
    conn.execute("VACUUM INTO ?1", [out.to_string_lossy().to_string()])
        .with_context(|| format!("全量导出到 {} 失败", out.display()))?;
    Ok(())
}

fn placeholders(ids: &[i64]) -> String {
    ids.iter().map(|_| "?").collect::<Vec<_>>().join(",")
}

/// 选择性导出：新建临时库，复制勾选的账户/文件夹及其邮件与附件。
/// 选择为空时等价于导出全部账户。
///
/// 注意：所有拷贝都必须写显式列名。老库的 folders 表是用 ALTER TABLE 补的
/// parent_id（追加在最后一列），与本文件里 SCHEMA 建表的列顺序不同，
/// 用 `SELECT *` 会导致列错位。
pub fn export_selective(conn: &Connection, out: &Path, selection: &Selection) -> Result<()> {
    let src_path = conn
        .path()
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("主库不是文件数据库，无法选择性导出"))?;
    if src_path == out {
        bail!("导出路径不能与当前数据库相同");
    }
    prepare_output(out)?;

    let dest = Connection::open(out)
        .with_context(|| format!("无法创建导出库 {}", out.display()))?;
    dest.execute_batch(SCHEMA)?;
    dest.execute(
        "ATTACH DATABASE ?1 AS src",
        [src_path.to_string_lossy().to_string()],
    )?;

    if selection.account_ids.is_empty() && selection.folder_ids.is_empty() {
        bail!("请至少选择一个文件夹（选择性导出不接受空选择）");
    }

    // 1. 选出要导出的文件夹，并自动带上所有子孙文件夹
    let mut parts: Vec<String> = Vec::new();
    if !selection.account_ids.is_empty() {
        parts.push(format!(
            "account_id IN ({})",
            placeholders(&selection.account_ids)
        ));
    }
    if !selection.folder_ids.is_empty() {
        parts.push(format!("id IN ({})", placeholders(&selection.folder_ids)));
    }
    let base_ids: Vec<i64> = {
        let sql = format!("SELECT id FROM folders WHERE {}", parts.join(" OR "));
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(
            rusqlite::params_from_iter(
                selection
                    .account_ids
                    .iter()
                    .copied()
                    .chain(selection.folder_ids.iter().copied()),
            ),
            |r| r.get(0),
        )?;
        rows.collect::<rusqlite::Result<Vec<i64>>>()?
    };
    let mut expanded: std::collections::BTreeSet<i64> = std::collections::BTreeSet::new();
    for id in base_ids {
        // 父文件夹被勾选时，子文件夹及其邮件一并导出
        expanded.extend(crate::db::queries::folder_subtree_ids(conn, id)?);
    }
    let folder_ids: Vec<i64> = expanded.into_iter().collect();

    // 2. 账户：勾选账户 + 被勾选文件夹所属账户，避免导出库缺父记录
    const ACCOUNT_COLUMNS: &str = "id, email_address, display_name, protocol, incoming_host, \
         incoming_port, incoming_ssl, outgoing_host, outgoing_port, outgoing_ssl, username, \
         password_enc, is_active, created_at, updated_at";
    if !selection.account_ids.is_empty() {
        let sql = format!(
            "INSERT OR IGNORE INTO accounts ({ACCOUNT_COLUMNS})
             SELECT {ACCOUNT_COLUMNS} FROM src.accounts WHERE id IN ({})",
            placeholders(&selection.account_ids)
        );
        dest.execute(&sql, rusqlite::params_from_iter(selection.account_ids.iter()))?;
    }
    if !folder_ids.is_empty() {
        let sql = format!(
            "INSERT OR IGNORE INTO accounts ({ACCOUNT_COLUMNS})
             SELECT {ACCOUNT_COLUMNS} FROM src.accounts
             WHERE id IN (SELECT account_id FROM src.folders WHERE id IN ({}))",
            placeholders(&folder_ids)
        );
        dest.execute(&sql, rusqlite::params_from_iter(folder_ids.iter()))?;
    }

    // 3. 文件夹（显式列名，兼容老库的列顺序）
    const FOLDER_COLUMNS: &str = "id, account_id, parent_id, name, remote_path, type, \
         unread_count, total_count, sort_order";
    if !folder_ids.is_empty() {
        let sql = format!(
            "INSERT INTO folders ({FOLDER_COLUMNS})
             SELECT {FOLDER_COLUMNS} FROM src.folders WHERE id IN ({})",
            placeholders(&folder_ids)
        );
        dest.execute(&sql, rusqlite::params_from_iter(folder_ids.iter()))?;
    }

    // 4. 邮件
    const MESSAGE_COLUMNS: &str = "id, account_id, folder_id, message_id, uid, subject, from_addr, \
         from_name, to_addrs, cc_addrs, bcc_addrs, date_sent, date_received, body_text, body_html, \
         raw_content, size_bytes, has_attachments, is_read, is_starred, is_draft, is_deleted, source";

    let message_ids: Vec<i64> = if folder_ids.is_empty() {
        Vec::new()
    } else {
        let sql = format!(
            "SELECT id FROM src.messages WHERE folder_id IN ({})",
            placeholders(&folder_ids)
        );
        let mut stmt = dest.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(folder_ids.iter()), |r| r.get(0))?;
        rows.collect::<rusqlite::Result<Vec<i64>>>()?
    };

    if !message_ids.is_empty() {
        let sql = format!(
            "INSERT INTO messages ({MESSAGE_COLUMNS})
             SELECT {MESSAGE_COLUMNS} FROM src.messages WHERE id IN ({})",
            placeholders(&message_ids)
        );
        dest.execute(&sql, rusqlite::params_from_iter(message_ids.iter()))?;

        const ATTACHMENT_COLUMNS: &str =
            "id, message_id, filename, content_type, size_bytes, content_id, part_index";
        let sql = format!(
            "INSERT INTO attachments ({ATTACHMENT_COLUMNS})
             SELECT {ATTACHMENT_COLUMNS} FROM src.attachments WHERE message_id IN ({})",
            placeholders(&message_ids)
        );
        dest.execute(&sql, rusqlite::params_from_iter(message_ids.iter()))?;
    }

    // 5. 同步状态
    if !folder_ids.is_empty() {
        const SYNC_COLUMNS: &str =
            "id, account_id, folder_id, last_uid, last_sync_at, uid_validity";
        let sql = format!(
            "INSERT INTO sync_state ({SYNC_COLUMNS})
             SELECT {SYNC_COLUMNS} FROM src.sync_state WHERE folder_id IN ({})",
            placeholders(&folder_ids)
        );
        dest.execute(&sql, rusqlite::params_from_iter(folder_ids.iter()))?;
    }

    // 6. 设置
    dest.execute(
        "INSERT INTO settings (key, value) SELECT key, value FROM src.settings",
        [],
    )?;

    dest.execute("DETACH DATABASE src", [])?;
    dest.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    drop(dest);
    Ok(())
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
    let count = |sql: &str| -> Result<i64> {
        Ok(conn.query_row(sql, [], |r| r.get(0))?)
    };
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
    let size_bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);

    Ok(serde_json::json!({
        "accounts": accounts,
        "account_count": accounts.len(),
        "folders": folders,
        "folder_count": folder_count,
        "message_count": message_count,
        "attachment_count": attachment_count,
        "size_bytes": size_bytes,
    }))
}

/// replace 恢复：关闭当前连接 → 替换数据库文件 → 重新打开。
pub fn restore_replace(state: &AppState, src: &Path) -> Result<()> {
    validate_backup(src)?;
    let db_path = state.data_dir.join("wormail.db");
    // 先把当前连接换成一个内存库以释放文件句柄
    {
        let mut guard = state.db.lock().unwrap();
        *guard = db::open_in_memory()?;
    }
    for suffix in ["", "-wal", "-shm"] {
        let p = PathBuf::from(format!("{}{}", db_path.display(), suffix));
        if p.exists() {
            fs::remove_file(&p).with_context(|| format!("删除 {} 失败", p.display()))?;
        }
    }
    fs::copy(src, &db_path)
        .with_context(|| format!("复制备份到 {} 失败", db_path.display()))?;
    state.reopen_db()?;
    Ok(())
}

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct MergeReport {
    pub accounts_added: i64,
    pub folders_added: i64,
    pub messages_added: i64,
    pub skipped_messages: i64,
}

/// merge 恢复：按 email_address 匹配账户、按 name 匹配文件夹、按 message_id 去重。
pub fn restore_merge(state: &AppState, src: &Path) -> Result<MergeReport> {
    validate_backup(src)?;
    let conn = state.db.lock().unwrap();
    conn.execute(
        "ATTACH DATABASE ?1 AS src",
        [src.to_string_lossy().to_string()],
    )?;

    let tx = conn.unchecked_transaction()?;
    let accounts_before: i64 = tx.query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get(0))?;

    // 1. 账户：缺失的补上（密码不迁移：跨机器密钥不同，无法解密）
    tx.execute(
        "INSERT INTO accounts (email_address, display_name, protocol, incoming_host, incoming_port,
            incoming_ssl, outgoing_host, outgoing_port, outgoing_ssl, username, password_enc,
            is_active, created_at, updated_at)
         SELECT sa.email_address, sa.display_name, sa.protocol, sa.incoming_host, sa.incoming_port,
            sa.incoming_ssl, sa.outgoing_host, sa.outgoing_port, sa.outgoing_ssl, sa.username, NULL,
            sa.is_active, sa.created_at, sa.updated_at
         FROM src.accounts sa
         WHERE sa.email_address NOT IN (SELECT email_address FROM accounts)",
        [],
    )?;

    // 2. 文件夹：按 (account, name) 匹配，缺失的补上
    tx.execute(
        "INSERT INTO folders (account_id, name, remote_path, type, unread_count, total_count, sort_order)
         SELECT a.id, sf.name, sf.remote_path, sf.type, 0, 0, sf.sort_order
         FROM src.folders sf
         JOIN src.accounts sa ON sa.id = sf.account_id
         JOIN accounts a ON a.email_address = sa.email_address
         WHERE NOT EXISTS (
            SELECT 1 FROM folders f WHERE f.account_id = a.id AND f.name = sf.name
         )",
        [],
    )?;

    let folders_before: i64 = tx.query_row("SELECT COUNT(*) FROM folders", [], |r| r.get(0))?;

    // 2.5 用源库的 parent 关系重建子文件夹层级
    let parent_links: Vec<(String, String, String)> = {
        let mut stmt = tx.prepare(
            "SELECT sa.email_address, sf.name, sp.name
             FROM src.folders sf
             JOIN src.folders sp ON sp.id = sf.parent_id
             JOIN src.accounts sa ON sa.id = sf.account_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (email, name, parent_name) in parent_links {
        tx.execute(
            "UPDATE folders SET parent_id = (
                SELECT p.id FROM folders p
                JOIN accounts a ON a.id = p.account_id
                WHERE a.email_address = ?1 AND p.name = ?3
             )
             WHERE name = ?2
               AND account_id = (SELECT id FROM accounts WHERE email_address = ?1)",
            rusqlite::params![email, name, parent_name],
        )?;
    }

    // 3. 邮件：按 (account, message_id) 去重；uid 置空避免唯一约束冲突
    tx.execute(
        "INSERT INTO messages (account_id, folder_id, message_id, uid, subject, from_addr, from_name,
            to_addrs, cc_addrs, bcc_addrs, date_sent, date_received, body_text, body_html,
            raw_content, size_bytes, has_attachments, is_read, is_starred, is_draft, is_deleted, source)
         SELECT a.id, mf.id, sm.message_id, NULL, sm.subject, sm.from_addr, sm.from_name,
            sm.to_addrs, sm.cc_addrs, sm.bcc_addrs, sm.date_sent, sm.date_received,
            sm.body_text, sm.body_html, sm.raw_content, sm.size_bytes, sm.has_attachments,
            sm.is_read, sm.is_starred, sm.is_draft, sm.is_deleted, sm.source
         FROM src.messages sm
         JOIN src.accounts sa ON sa.id = sm.account_id
         JOIN accounts a ON a.email_address = sa.email_address
         JOIN src.folders sf ON sf.id = sm.folder_id
         JOIN folders mf ON mf.account_id = a.id AND mf.name = sf.name
         WHERE sm.message_id IS NOT NULL
           AND NOT EXISTS (
              SELECT 1 FROM messages m WHERE m.account_id = a.id AND m.message_id = sm.message_id
           )",
        [],
    )?;

    let messages_added = tx.changes() as i64;

    // 4. 附件：跟随已存在的邮件（按 message_id + part_index 去重）
    tx.execute(
        "INSERT INTO attachments (message_id, filename, content_type, size_bytes, content_id, part_index)
         SELECT mm.id, satt.filename, satt.content_type, satt.size_bytes, satt.content_id, satt.part_index
         FROM src.attachments satt
         JOIN src.messages sm ON sm.id = satt.message_id
         JOIN src.accounts sa ON sa.id = sm.account_id
         JOIN accounts a ON a.email_address = sa.email_address
         JOIN messages mm ON mm.account_id = a.id AND mm.message_id = sm.message_id
         WHERE NOT EXISTS (
            SELECT 1 FROM attachments ma WHERE ma.message_id = mm.id AND ma.part_index = satt.part_index
         )",
        [],
    )?;

    let folders_after: i64 = tx.query_row("SELECT COUNT(*) FROM folders", [], |r| r.get(0))?;
    let accounts_after: i64 = tx.query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get(0))?;
    let accounts_added = accounts_after - accounts_before;
    let skipped_messages: i64 = tx.query_row(
        "SELECT COUNT(*) FROM src.messages sm
         JOIN src.accounts sa ON sa.id = sm.account_id
         JOIN accounts a ON a.email_address = sa.email_address
         WHERE sm.message_id IS NOT NULL
           AND EXISTS (SELECT 1 FROM messages m WHERE m.account_id = a.id AND m.message_id = sm.message_id)",
        [],
        |r| r.get(0),
    )?;

    tx.commit()?;
    conn.execute("DETACH DATABASE src", [])?;

    // 重算所有文件夹计数
    let folder_rows: Vec<i64> = {
        let mut stmt = conn.prepare("SELECT id FROM folders")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for id in folder_rows {
        crate::db::queries::recalc_folder_counts(&conn, id)?;
    }
    // 合并进来的账户同样补齐系统文件夹
    crate::db::queries::ensure_default_folders(&conn)?;

    Ok(MergeReport {
        accounts_added,
        folders_added: folders_after - folders_before,
        messages_added,
        skipped_messages,
    })
}
