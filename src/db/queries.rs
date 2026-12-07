use anyhow::{anyhow, Result};
use rusqlite::{params, params_from_iter, types::Value, Connection};

use crate::models::{
    addrs_from_json, Account, AccountInput, Attachment, Folder, MessageDetail, MessagePage,
    MessageQuery, MessageSummary, NewMessage,
};

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ------------------------------- 账户 -------------------------------

fn account_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Account> {
    Ok(Account {
        id: row.get(0)?,
        email_address: row.get(1)?,
        display_name: row.get(2)?,
        protocol: row.get(3)?,
        incoming_host: row.get(4)?,
        incoming_port: row.get(5)?,
        incoming_ssl: row.get::<_, i64>(6)? != 0,
        outgoing_host: row.get(7)?,
        outgoing_port: row.get(8)?,
        outgoing_ssl: row.get::<_, i64>(9)? != 0,
        username: row.get(10)?,
        has_password: row.get::<_, Option<String>>(11)?.is_some(),
        is_active: row.get::<_, i64>(12)? != 0,
        created_at: row.get(13)?,
        updated_at: row.get(14)?,
    })
}

const ACCOUNT_COLS: &str = "id, email_address, display_name, protocol, incoming_host, incoming_port, \
     incoming_ssl, outgoing_host, outgoing_port, outgoing_ssl, username, password_enc, \
     is_active, created_at, updated_at";

pub fn list_accounts(conn: &Connection) -> Result<Vec<Account>> {
    let sql = format!("SELECT {ACCOUNT_COLS} FROM accounts ORDER BY id");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], account_from_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn get_account(conn: &Connection, id: i64) -> Result<Option<Account>> {
    let sql = format!("SELECT {ACCOUNT_COLS} FROM accounts WHERE id = ?1");
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query_map([id], account_from_row)?;
    Ok(rows.next().transpose()?)
}

pub fn get_password_enc(conn: &Connection, id: i64) -> Result<Option<String>> {
    use rusqlite::OptionalExtension;
    // password_enc 可能为 NULL（未保存密码），必须按 Option<String> 读取
    let value: Option<Option<String>> = conn
        .query_row("SELECT password_enc FROM accounts WHERE id = ?1", [id], |r| {
            r.get::<_, Option<String>>(0)
        })
        .optional()?;
    Ok(value.flatten())
}

pub fn create_account(
    conn: &Connection,
    input: &AccountInput,
    password_enc: Option<&str>,
) -> Result<i64> {
    let ts = now();
    conn.execute(
        "INSERT INTO accounts (email_address, display_name, protocol, incoming_host, incoming_port,
            incoming_ssl, outgoing_host, outgoing_port, outgoing_ssl, username, password_enc,
            is_active, created_at, updated_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,NULLIF(?11,''),?12,?13,?13)",
        params![
            input.email_address,
            input.display_name,
            input.protocol,
            input.incoming_host,
            input.incoming_port,
            input.incoming_ssl as i64,
            input.outgoing_host,
            input.outgoing_port,
            input.outgoing_ssl as i64,
            input.username,
            password_enc,
            input.is_active as i64,
            ts,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// 更新账户。`password_enc` 为 None 表示保留原密码；为 Some("") 表示清空。
pub fn update_account(
    conn: &Connection,
    id: i64,
    input: &AccountInput,
    password_enc: Option<&str>,
) -> Result<bool> {
    let changed = if let Some(enc) = password_enc {
        conn.execute(
            "UPDATE accounts SET email_address=?2, display_name=?3, protocol=?4, incoming_host=?5,
                incoming_port=?6, incoming_ssl=?7, outgoing_host=?8, outgoing_port=?9,
                outgoing_ssl=?10, username=?11, password_enc=NULLIF(?12,''), is_active=?13, updated_at=?14
             WHERE id=?1",
            params![
                id,
                input.email_address,
                input.display_name,
                input.protocol,
                input.incoming_host,
                input.incoming_port,
                input.incoming_ssl as i64,
                input.outgoing_host,
                input.outgoing_port,
                input.outgoing_ssl as i64,
                input.username,
                enc,
                input.is_active as i64,
                now(),
            ],
        )?
    } else {
        conn.execute(
            "UPDATE accounts SET email_address=?2, display_name=?3, protocol=?4, incoming_host=?5,
                incoming_port=?6, incoming_ssl=?7, outgoing_host=?8, outgoing_port=?9,
                outgoing_ssl=?10, username=?11, is_active=?12, updated_at=?13
             WHERE id=?1",
            params![
                id,
                input.email_address,
                input.display_name,
                input.protocol,
                input.incoming_host,
                input.incoming_port,
                input.incoming_ssl as i64,
                input.outgoing_host,
                input.outgoing_port,
                input.outgoing_ssl as i64,
                input.username,
                input.is_active as i64,
                now(),
            ],
        )?
    };
    Ok(changed > 0)
}

pub fn delete_account(conn: &Connection, id: i64) -> Result<bool> {
    Ok(conn.execute("DELETE FROM accounts WHERE id = ?1", [id])? > 0)
}

// ------------------------------ 文件夹 ------------------------------

fn folder_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Folder> {
    Ok(Folder {
        id: row.get(0)?,
        account_id: row.get(1)?,
        parent_id: row.get(2)?,
        name: row.get(3)?,
        remote_path: row.get(4)?,
        kind: row.get(5)?,
        unread_count: row.get(6)?,
        total_count: row.get(7)?,
        sort_order: row.get(8)?,
    })
}

const FOLDER_COLS: &str =
    "id, account_id, parent_id, name, remote_path, type, unread_count, total_count, sort_order";

pub fn list_folders(conn: &Connection, account_id: i64) -> Result<Vec<Folder>> {
    // 系统文件夹固定按 收件箱/草稿箱/发件箱/废件箱 排在最前
    let sql = format!(
        "SELECT {FOLDER_COLS} FROM folders WHERE account_id = ?1
         ORDER BY IFNULL(parent_id, 0),
                  CASE type WHEN 'inbox' THEN 0 WHEN 'drafts' THEN 1 WHEN 'sent' THEN 2
                            WHEN 'trash' THEN 3 WHEN 'junk' THEN 4 ELSE 5 END,
                  sort_order, id"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([account_id], folder_from_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn get_folder(conn: &Connection, id: i64) -> Result<Option<Folder>> {
    let sql = format!("SELECT {FOLDER_COLS} FROM folders WHERE id = ?1");
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query_map([id], folder_from_row)?;
    Ok(rows.next().transpose()?)
}

pub fn create_folder(
    conn: &Connection,
    account_id: i64,
    name: &str,
    kind: &str,
    remote_path: Option<&str>,
    parent_id: Option<i64>,
) -> Result<i64> {
    // 同一父目录下按 sort_order 递增
    let next_order: i64 = conn.query_row(
        "SELECT COALESCE(MAX(sort_order), 0) + 1 FROM folders
         WHERE account_id = ?1 AND IFNULL(parent_id, -1) = IFNULL(?2, -1)",
        params![account_id, parent_id],
        |r| r.get(0),
    )?;
    conn.execute(
        "INSERT INTO folders (account_id, parent_id, name, remote_path, type, sort_order)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![account_id, parent_id, name, remote_path, kind, next_order],
    )?;
    Ok(conn.last_insert_rowid())
}

/// 每个账户必有的系统文件夹（不可删除）。
pub const DEFAULT_FOLDER_SPECS: [(&str, &str); 4] = [
    ("收件箱", "inbox"),
    ("草稿箱", "drafts"),
    ("发件箱", "sent"),
    ("废件箱", "trash"),
];

pub fn is_system_folder_kind(kind: &str) -> bool {
    matches!(kind, "inbox" | "drafts" | "sent" | "trash" | "junk")
}

/// 为所有账户补齐缺失的默认文件夹（幂等）。
pub fn ensure_default_folders(conn: &Connection) -> Result<()> {
    let account_ids: Vec<i64> = {
        let mut stmt = conn.prepare("SELECT id FROM accounts ORDER BY id")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for account_id in account_ids {
        for (name, kind) in DEFAULT_FOLDER_SPECS {
            let exists: i64 = conn.query_row(
                "SELECT COUNT(*) FROM folders WHERE account_id = ?1 AND type = ?2",
                params![account_id, kind],
                |r| r.get(0),
            )?;
            if exists == 0 {
                create_folder(conn, account_id, name, kind, None, None)?;
            }
        }
    }
    Ok(())
}

/// 某文件夹自身 + 所有后代文件夹的 id（递归）。
pub fn folder_subtree_ids(conn: &Connection, folder_id: i64) -> Result<Vec<i64>> {
    let mut stmt = conn.prepare(
        "WITH RECURSIVE sub(id) AS (
            SELECT id FROM folders WHERE id = ?1
            UNION ALL
            SELECT f.id FROM folders f JOIN sub ON f.parent_id = sub.id
         )
         SELECT id FROM sub",
    )?;
    let rows = stmt.query_map([folder_id], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// 软删除文件夹（含子文件夹）内所有邮件，返回条数。
pub fn clear_folder_messages(conn: &Connection, folder_id: i64) -> Result<i64> {
    let ids = folder_subtree_ids(conn, folder_id)?;
    let tx = conn.unchecked_transaction()?;
    let mut total = 0i64;
    for id in ids {
        total += tx.execute(
            "UPDATE messages SET is_deleted = 1 WHERE folder_id = ?1 AND is_deleted = 0",
            [id],
        )? as i64;
        recalc_folder_counts(&tx, id)?;
    }
    tx.commit()?;
    Ok(total)
}

/// 把文件夹（含子文件夹）内所有邮件标记为已读，返回更新条数。
pub fn mark_folder_read(conn: &Connection, folder_id: i64) -> Result<i64> {
    let ids = folder_subtree_ids(conn, folder_id)?;
    let tx = conn.unchecked_transaction()?;
    let mut updated = 0i64;
    for id in ids {
        updated += tx.execute(
            "UPDATE messages SET is_read = 1 WHERE folder_id = ?1 AND is_read = 0 AND is_deleted = 0",
            [id],
        )? as i64;
        recalc_folder_counts(&tx, id)?;
    }
    tx.commit()?;
    Ok(updated)
}

pub fn rename_folder(conn: &Connection, id: i64, name: &str) -> Result<bool> {
    Ok(conn.execute("UPDATE folders SET name = ?2 WHERE id = ?1", params![id, name])? > 0)
}

pub fn set_folder_order(conn: &Connection, id: i64, order: i64) -> Result<bool> {
    Ok(conn.execute(
        "UPDATE folders SET sort_order = ?2 WHERE id = ?1",
        params![id, order],
    )? > 0)
}

pub fn delete_folder_cascade(conn: &Connection, id: i64) -> Result<bool> {
    Ok(conn.execute("DELETE FROM folders WHERE id = ?1", [id])? > 0)
}

/// 删除文件夹但把邮件转移到 trash 文件夹。
pub fn delete_folder_move_trash(conn: &Connection, id: i64, trash_id: i64) -> Result<bool> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE messages SET folder_id = ?2 WHERE folder_id = ?1",
        params![id, trash_id],
    )?;
    tx.execute("DELETE FROM folders WHERE id = ?1", [id])?;
    tx.commit()?;
    recalc_folder_counts(conn, trash_id)?;
    Ok(true)
}

pub fn recalc_folder_counts(conn: &Connection, folder_id: i64) -> Result<()> {
    conn.execute(
        "UPDATE folders SET
            total_count = (SELECT COUNT(*) FROM messages WHERE folder_id = ?1 AND is_deleted = 0),
            unread_count = (SELECT COUNT(*) FROM messages WHERE folder_id = ?1 AND is_deleted = 0 AND is_read = 0)
         WHERE id = ?1",
        [folder_id],
    )?;
    Ok(())
}

// ------------------------------- 邮件 -------------------------------

pub fn exists_message(conn: &Connection, account_id: i64, message_key: &str) -> Result<bool> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM messages WHERE account_id = ?1 AND message_id = ?2",
        params![account_id, message_key],
        |r| r.get(0),
    )?;
    Ok(count > 0)
}

pub fn insert_message(conn: &Connection, m: &NewMessage) -> Result<i64> {
    conn.execute(
        "INSERT INTO messages (account_id, folder_id, message_id, uid, subject, from_addr, from_name,
            to_addrs, cc_addrs, bcc_addrs, date_sent, date_received, body_text, body_html,
            raw_content, size_bytes, has_attachments, is_read, is_starred, is_draft, source)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21)",
        params![
            m.account_id,
            m.folder_id,
            m.message_id,
            m.uid,
            m.subject,
            m.from_addr,
            m.from_name,
            m.to_addrs,
            m.cc_addrs,
            m.bcc_addrs,
            m.date_sent,
            m.date_received,
            m.body_text,
            m.body_html,
            m.raw_content,
            m.size_bytes,
            m.has_attachments as i64,
            m.is_read as i64,
            m.is_starred as i64,
            m.is_draft as i64,
            m.source,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn insert_attachment(
    conn: &Connection,
    message_id: i64,
    filename: Option<&str>,
    content_type: Option<&str>,
    size_bytes: Option<i64>,
    content_id: Option<&str>,
    part_index: i64,
) -> Result<i64> {
    conn.execute(
        "INSERT INTO attachments (message_id, filename, content_type, size_bytes, content_id, part_index)
         VALUES (?1,?2,?3,?4,?5,?6)",
        params![message_id, filename, content_type, size_bytes, content_id, part_index],
    )?;
    Ok(conn.last_insert_rowid())
}

fn summary_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MessageSummary> {
    let to_addrs: Option<String> = row.get(6)?;
    Ok(MessageSummary {
        id: row.get(0)?,
        folder_id: row.get(1)?,
        message_id: row.get(2)?,
        subject: row.get(3)?,
        from_addr: row.get(4)?,
        from_name: row.get(5)?,
        to_addrs: addrs_from_json(to_addrs.as_deref()),
        date_sent: row.get(7)?,
        size_bytes: row.get(8)?,
        has_attachments: row.get::<_, i64>(9)? != 0,
        is_read: row.get::<_, i64>(10)? != 0,
        is_starred: row.get::<_, i64>(11)? != 0,
    })
}

const SUMMARY_COLS: &str = "id, folder_id, message_id, subject, from_addr, from_name, to_addrs, \
     date_sent, size_bytes, has_attachments, is_read, is_starred";

pub fn list_messages(conn: &Connection, q: &MessageQuery) -> Result<MessagePage> {
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(50).clamp(1, 500);

    let mut clauses: Vec<String> = vec!["is_deleted = 0".to_string()];
    let mut bindings: Vec<Value> = Vec::new();

    if let Some(account_id) = q.account_id {
        bindings.push(Value::Integer(account_id));
        clauses.push(format!("account_id = ?{}", bindings.len()));
    }
    if let Some(folder_id) = q.folder_id {
        bindings.push(Value::Integer(folder_id));
        clauses.push(format!("folder_id = ?{}", bindings.len()));
    }
    if let Some(search) = q.search.as_ref().filter(|s| !s.trim().is_empty()) {
        bindings.push(Value::Text(format!("%{}%", search.trim())));
        let idx = bindings.len();
        clauses.push(format!(
            "(COALESCE(subject,'') LIKE ?{idx} OR COALESCE(from_addr,'') LIKE ?{idx} \
              OR COALESCE(from_name,'') LIKE ?{idx} OR COALESCE(body_text,'') LIKE ?{idx})"
        ));
    }
    let where_sql = clauses.join(" AND ");

    let count_sql = format!("SELECT COUNT(*) FROM messages WHERE {where_sql}");
    let total: i64 =
        conn.query_row(&count_sql, params_from_iter(bindings.iter()), |r| r.get(0))?;

    let mut list_bindings = bindings.clone();
    list_bindings.push(Value::Integer(page_size));
    list_bindings.push(Value::Integer((page - 1) * page_size));
    let list_sql = format!(
        "SELECT {SUMMARY_COLS} FROM messages WHERE {where_sql} \
         ORDER BY COALESCE(date_sent, 0) DESC, id DESC LIMIT ?{} OFFSET ?{}",
        list_bindings.len() - 1,
        list_bindings.len()
    );
    let mut stmt = conn.prepare(&list_sql)?;
    let items = stmt
        .query_map(params_from_iter(list_bindings.iter()), summary_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    Ok(MessagePage {
        items,
        total,
        page,
        page_size,
    })
}

pub fn list_attachments(conn: &Connection, message_id: i64) -> Result<Vec<Attachment>> {
    let mut stmt = conn.prepare(
        "SELECT id, message_id, filename, content_type, size_bytes, content_id, part_index
         FROM attachments WHERE message_id = ?1 ORDER BY part_index",
    )?;
    let rows = stmt.query_map([message_id], |row| {
        Ok(Attachment {
            id: row.get(0)?,
            message_id: row.get(1)?,
            filename: row.get(2)?,
            content_type: row.get(3)?,
            size_bytes: row.get(4)?,
            content_id: row.get(5)?,
            part_index: row.get(6)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn get_message_detail(conn: &Connection, id: i64) -> Result<Option<MessageDetail>> {
    let sql = format!(
        "SELECT {SUMMARY_COLS}, cc_addrs, bcc_addrs, date_received, body_text, body_html, source
         FROM messages WHERE id = ?1 AND is_deleted = 0"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query_map([id], |row| {
        let summary = summary_from_row(row)?;
        let cc: Option<String> = row.get(12)?;
        let bcc: Option<String> = row.get(13)?;
        Ok(MessageDetail {
            summary,
            cc_addrs: addrs_from_json(cc.as_deref()),
            bcc_addrs: addrs_from_json(bcc.as_deref()),
            date_received: row.get(14)?,
            body_text: row.get(15)?,
            body_html: row.get(16)?,
            source: row.get(17)?,
            attachments: Vec::new(),
        })
    })?;
    let Some(mut detail) = rows.next().transpose()? else {
        return Ok(None);
    };
    detail.attachments = list_attachments(conn, id)?;
    Ok(Some(detail))
}

pub fn raw_content(conn: &Connection, id: i64) -> Result<Option<Vec<u8>>> {
    use rusqlite::OptionalExtension;
    Ok(conn
        .query_row("SELECT raw_content FROM messages WHERE id = ?1", [id], |r| r.get(0))
        .optional()?)
}

pub fn get_attachment(conn: &Connection, id: i64) -> Result<Option<Attachment>> {
    let mut stmt = conn.prepare(
        "SELECT id, message_id, filename, content_type, size_bytes, content_id, part_index
         FROM attachments WHERE id = ?1",
    )?;
    let mut rows = stmt.query_map([id], |row| {
        Ok(Attachment {
            id: row.get(0)?,
            message_id: row.get(1)?,
            filename: row.get(2)?,
            content_type: row.get(3)?,
            size_bytes: row.get(4)?,
            content_id: row.get(5)?,
            part_index: row.get(6)?,
        })
    })?;
    Ok(rows.next().transpose()?)
}

pub fn set_read(conn: &Connection, id: i64, read: bool) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE messages SET is_read = ?2 WHERE id = ?1",
        params![id, read as i64],
    )?;
    if changed > 0 {
        let folder_id: i64 =
            conn.query_row("SELECT folder_id FROM messages WHERE id = ?1", [id], |r| r.get(0))?;
        recalc_folder_counts(conn, folder_id)?;
    }
    Ok(changed > 0)
}

pub fn set_starred(conn: &Connection, id: i64, starred: bool) -> Result<bool> {
    Ok(conn.execute(
        "UPDATE messages SET is_starred = ?2 WHERE id = ?1",
        params![id, starred as i64],
    )? > 0)
}

pub fn move_message(conn: &Connection, id: i64, folder_id: i64) -> Result<bool> {
    let old_folder: Option<i64> = {
        use rusqlite::OptionalExtension;
        conn.query_row("SELECT folder_id FROM messages WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
    };
    let Some(old_folder) = old_folder else {
        return Ok(false);
    };
    conn.execute(
        "UPDATE messages SET folder_id = ?2 WHERE id = ?1",
        params![id, folder_id],
    )?;
    recalc_folder_counts(conn, old_folder)?;
    recalc_folder_counts(conn, folder_id)?;
    Ok(true)
}

pub fn soft_delete(conn: &Connection, id: i64) -> Result<bool> {
    let changed = conn.execute("UPDATE messages SET is_deleted = 1 WHERE id = ?1", [id])?;
    if changed > 0 {
        let folder_id: i64 =
            conn.query_row("SELECT folder_id FROM messages WHERE id = ?1", [id], |r| r.get(0))?;
        recalc_folder_counts(conn, folder_id)?;
    }
    Ok(changed > 0)
}

pub fn message_account(conn: &Connection, id: i64) -> Result<Option<(i64, i64)>> {
    use rusqlite::OptionalExtension;
    Ok(conn
        .query_row("SELECT account_id, folder_id FROM messages WHERE id = ?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?)
}

// ------------------------------ 设置 ------------------------------

pub fn get_settings(conn: &Connection) -> Result<std::collections::HashMap<String, String>> {
    let mut stmt = conn.prepare("SELECT key, value FROM settings")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut map = std::collections::HashMap::new();
    for row in rows {
        let (k, v) = row?;
        map.insert(k, v);
    }
    Ok(map)
}

pub fn put_setting(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

// ---------------------------- 同步状态 ----------------------------

pub fn get_sync_state(conn: &Connection, account_id: i64, folder_id: i64) -> Result<(Option<i64>, Option<i64>)> {
    use rusqlite::OptionalExtension;
    let row = conn
        .query_row(
            "SELECT last_uid, uid_validity FROM sync_state WHERE account_id = ?1 AND folder_id = ?2",
            params![account_id, folder_id],
            |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?)),
        )
        .optional()?;
    Ok(row.unwrap_or((None, None)))
}

pub fn upsert_sync_state(
    conn: &Connection,
    account_id: i64,
    folder_id: i64,
    last_uid: Option<i64>,
    uid_validity: Option<i64>,
) -> Result<()> {
    conn.execute(
        "INSERT INTO sync_state (account_id, folder_id, last_uid, last_sync_at, uid_validity)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(account_id, folder_id) DO UPDATE SET
            last_uid = excluded.last_uid,
            last_sync_at = excluded.last_sync_at,
            uid_validity = excluded.uid_validity",
        params![account_id, folder_id, last_uid, now(), uid_validity],
    )?;
    Ok(())
}

/// 记录 UIDL ↔ 邮件去重键的映射（用于删除后能重新收取）。
pub fn pop3_record_uid(
    conn: &Connection,
    account_id: i64,
    uid: &str,
    message_key: &str,
) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO pop3_uids (account_id, uid, message_id) VALUES (?1, ?2, ?3)",
        params![account_id, uid, message_key],
    )?;
    Ok(())
}

/// 忘记某封邮件对应的 UIDL（删除时调用，下次收取会重新下载）。
pub fn pop3_forget_message(
    conn: &Connection,
    account_id: i64,
    message_key: &str,
) -> Result<usize> {
    conn.execute(
        "DELETE FROM pop3_seen WHERE account_id = ?1 AND uid IN
            (SELECT uid FROM pop3_uids WHERE account_id = ?1 AND message_id = ?2)",
        params![account_id, message_key],
    )?;
    let removed = conn.execute(
        "DELETE FROM pop3_uids WHERE account_id = ?1 AND message_id = ?2",
        params![account_id, message_key],
    )?;
    Ok(removed)
}

/// 彻底删除一封邮件（含附件），并清理它的 POP3 UIDL 映射。
pub fn hard_delete_message(conn: &Connection, id: i64) -> Result<bool> {
    use rusqlite::OptionalExtension;
    let row: Option<(i64, Option<String>, i64)> = conn
        .query_row(
            "SELECT account_id, message_id, folder_id FROM messages WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((account_id, message_key, folder_id)) = row else {
        return Ok(false);
    };

    conn.execute("DELETE FROM messages WHERE id = ?1", [id])?;
    if let Some(key) = message_key {
        pop3_forget_message(conn, account_id, &key)?;
    }
    recalc_folder_counts(conn, folder_id)?;
    Ok(true)
}

/// 把文件夹（含子文件夹）内邮件移入废件箱。
pub fn move_folder_messages_to_trash(
    conn: &Connection,
    folder_id: i64,
    trash_id: i64,
) -> Result<i64> {
    let ids = folder_subtree_ids(conn, folder_id)?;
    let tx = conn.unchecked_transaction()?;
    let mut total = 0i64;
    for id in ids {
        if id == trash_id {
            continue;
        }
        total += tx.execute(
            "UPDATE messages SET folder_id = ?2 WHERE folder_id = ?1",
            params![id, trash_id],
        )? as i64;
        recalc_folder_counts(&tx, id)?;
    }
    tx.commit()?;
    recalc_folder_counts(conn, trash_id)?;
    Ok(total)
}

/// 彻底删除文件夹（含子文件夹）内全部邮件，并清理 POP3 UIDL 映射。
pub fn hard_delete_folder_messages(conn: &Connection, folder_id: i64) -> Result<i64> {
    let ids = folder_subtree_ids(conn, folder_id)?;
    let tx = conn.unchecked_transaction()?;
    let mut total = 0i64;
    for id in ids {
        let rows: Vec<(i64, Option<String>)> = {
            let mut stmt =
                tx.prepare("SELECT account_id, message_id FROM messages WHERE folder_id = ?1")?;
            let rows = stmt.query_map([id], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (account_id, key) in rows {
            if let Some(key) = key {
                pop3_forget_message(&tx, account_id, &key)?;
            }
        }
        total += tx.execute("DELETE FROM messages WHERE folder_id = ?1", [id])? as i64;
        recalc_folder_counts(&tx, id)?;
    }
    tx.commit()?;
    Ok(total)
}

/// 把本地文件夹绑定到服务器路径（复用默认文件夹时用）。
pub fn bind_folder_remote_path(conn: &Connection, folder_id: i64, remote: &str) -> Result<()> {
    conn.execute(
        "UPDATE folders SET remote_path = ?2 WHERE id = ?1",
        params![folder_id, remote],
    )?;
    Ok(())
}

/// 合并同类型的重复系统文件夹（例如本地「收件箱」与服务器映射出的「INBOX」）。
/// 保留没有 remote_path 的默认文件夹，把其它同类型文件夹的邮件挪过来后删除。
pub fn normalize_system_folders(conn: &Connection, account_id: i64) -> Result<usize> {
    let mut removed = 0usize;
    for kind in ["inbox", "drafts", "sent", "trash", "junk"] {
        let rows: Vec<(i64, Option<String>)> = {
            let mut stmt = conn.prepare(
                "SELECT id, remote_path FROM folders
                 WHERE account_id = ?1 AND type = ?2
                 ORDER BY (remote_path IS NULL) DESC, id",
            )?;
            let rows = stmt.query_map(params![account_id, kind], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let Some((canonical, canonical_remote)) = rows.first().cloned() else {
            continue;
        };
        let mut remote = canonical_remote.clone();
        for (duplicate, duplicate_remote) in rows.iter().skip(1) {
            conn.execute(
                "UPDATE messages SET folder_id = ?2 WHERE folder_id = ?1",
                params![duplicate, canonical],
            )?;
            conn.execute("DELETE FROM folders WHERE id = ?1", params![duplicate])?;
            if remote.is_none() {
                remote = duplicate_remote.clone();
            }
            removed += 1;
        }
        if let Some(remote_path) = remote {
            if canonical_remote.is_none() {
                bind_folder_remote_path(conn, canonical, &remote_path)?;
            }
        }
        recalc_folder_counts(conn, canonical)?;
    }
    Ok(removed)
}

/// 该账户已经收取过的 POP3 UIDL 集合。
pub fn pop3_seen_uids(
    conn: &Connection,
    account_id: i64,
) -> Result<std::collections::HashSet<String>> {
    let mut stmt = conn.prepare("SELECT uid FROM pop3_seen WHERE account_id = ?1")?;
    let rows = stmt.query_map([account_id], |r| r.get::<_, String>(0))?;
    let mut set = std::collections::HashSet::new();
    for row in rows {
        set.insert(row?);
    }
    Ok(set)
}

pub fn mark_pop3_seen(conn: &Connection, account_id: i64, uid: &str) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO pop3_seen (account_id, uid) VALUES (?1, ?2)",
        params![account_id, uid],
    )?;
    Ok(())
}

/// 已入库的 POP3 邮件编号（用于首次升级时判断邮箱是否未变，避免重复全量下载）。
pub fn pop3_existing_numbers(conn: &Connection, account_id: i64) -> Result<Vec<i64>> {
    let mut stmt = conn.prepare(
        "SELECT uid FROM messages WHERE account_id = ?1 AND source = 'pop3' AND uid IS NOT NULL",
    )?;
    let rows = stmt.query_map([account_id], |r| r.get::<_, i64>(0))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn require_folder(conn: &Connection, folder_id: i64) -> Result<Folder> {
    get_folder(conn, folder_id)?
        .ok_or_else(|| anyhow!("文件夹 {folder_id} 不存在"))
}
