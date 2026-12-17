use anyhow::{anyhow, Result};
use rusqlite::{params, params_from_iter, types::Value, Connection};

use crate::models::{
    addrs_from_json, Account, AccountInput, Attachment, Contact, ContactGroup, ContactGroupInput,
    ContactInput, Folder, MessageDetail, MessagePage, MessageQuery, MessageSummary, NewMessage,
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
        last_ok_at: row.get(13)?,
        last_error: row.get(14)?,
        last_error_at: row.get(15)?,
        last_error_kind: row.get(16)?,
        created_at: row.get(17)?,
        updated_at: row.get(18)?,
    })
}

const ACCOUNT_COLS: &str = "id, email_address, display_name, protocol, incoming_host, incoming_port, \
     incoming_ssl, outgoing_host, outgoing_port, outgoing_ssl, username, password_enc, \
     is_active, last_ok_at, last_error, last_error_at, last_error_kind, created_at, updated_at";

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
    let id = conn.last_insert_rowid();
    // 自动收集通讯录：发件人 + 收件人（草稿不收集，设置里可关闭）
    if !m.is_draft {
        let mut recipients = addrs_from_json(Some(&m.to_addrs));
        recipients.extend(addrs_from_json(Some(&m.cc_addrs)));
        if let Err(err) = auto_collect_contacts(
            conn,
            m.from_addr.as_deref(),
            m.from_name.as_deref(),
            &recipients,
        ) {
            tracing::warn!("自动收集通讯录失败: {err}");
        }
    }
    Ok(id)
}

/// 原地更新一封草稿（保持同一条记录，不新增）。
pub fn update_draft_message(conn: &Connection, id: i64, m: &NewMessage) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE messages SET folder_id = ?2, message_id = ?3, subject = ?4, from_addr = ?5,
            from_name = ?6, to_addrs = ?7, cc_addrs = ?8, bcc_addrs = ?9, date_sent = ?10,
            date_received = ?11, body_text = ?12, body_html = ?13, raw_content = ?14,
            size_bytes = ?15, has_attachments = ?16, is_read = ?17, is_starred = ?18,
            is_draft = ?19
         WHERE id = ?1 AND account_id = ?20 AND is_draft = 1",
        params![
            id,
            m.folder_id,
            m.message_id,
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
            m.account_id,
        ],
    )?;
    Ok(changed > 0)
}

pub fn update_message_uid(conn: &Connection, id: i64, uid: Option<i64>) -> Result<()> {
    conn.execute("UPDATE messages SET uid = ?2 WHERE id = ?1", params![id, uid])?;
    Ok(())
}

pub fn delete_attachments_for_message(conn: &Connection, message_id: i64) -> Result<()> {
    conn.execute("DELETE FROM attachments WHERE message_id = ?1", [message_id])?;
    Ok(())
}

/// 邮件所属账户/文件夹/草稿标记/远端 UID/文件夹类型/远端路径。
pub fn message_mailbox_meta(
    conn: &Connection,
    id: i64,
) -> Result<Option<(i64, i64, bool, Option<i64>, String, Option<String>)>> {
    use rusqlite::OptionalExtension;
    Ok(conn
        .query_row(
            "SELECT m.account_id, m.folder_id, m.is_draft, m.uid, f.type, f.remote_path
             FROM messages m JOIN folders f ON f.id = m.folder_id WHERE m.id = ?1",
            [id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get::<_, i64>(2)? != 0,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()?)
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
        is_draft: row.get::<_, i64>(12)? != 0,
        account_id: None,
        account_email: None,
        folder_name: None,
    })
}

const SUMMARY_COLS: &str = "id, folder_id, message_id, subject, from_addr, from_name, to_addrs, \
     date_sent, size_bytes, has_attachments, is_read, is_starred, is_draft";

const SUMMARY_COLS_M: &str = "m.id, m.folder_id, m.message_id, m.subject, m.from_addr, m.from_name, m.to_addrs, \
     m.date_sent, m.size_bytes, m.has_attachments, m.is_read, m.is_starred, m.is_draft";

fn search_summary_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MessageSummary> {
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
        is_draft: row.get::<_, i64>(12)? != 0,
        account_id: row.get(13)?,
        account_email: row.get(14)?,
        folder_name: row.get(15)?,
    })
}

fn fts_disabled() -> bool {
    matches!(
        std::env::var("WORMAIL_DISABLE_FTS").ok().as_deref(),
        Some("1") | Some("true") | Some("TRUE")
    )
}

fn fts_table_exists(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='messages_fts'",
        [],
        |r| r.get::<_, i64>(0),
    )
    .map(|count| count > 0)
    .unwrap_or(false)
}

fn resolve_scope(q: &MessageQuery) -> &'static str {
    match q.scope.as_deref() {
        Some("folder") => "folder",
        Some("account") => "account",
        Some("all") => "all",
        _ => {
            if q.folder_id.is_some() {
                "folder"
            } else if q.account_id.is_some() {
                "account"
            } else {
                "all"
            }
        }
    }
}

fn push_scope_filter(
    clauses: &mut Vec<String>,
    bindings: &mut Vec<Value>,
    scope: &str,
    q: &MessageQuery,
) -> Result<()> {
    clauses.push("m.is_deleted = 0".to_string());
    match scope {
        "folder" => {
            let folder_id = q
                .folder_id
                .ok_or_else(|| anyhow!("当前文件夹范围需要 folder_id"))?;
            bindings.push(Value::Integer(folder_id));
            clauses.push(format!("m.folder_id = ?{}", bindings.len()));
        }
        "account" => {
            let account_id = q
                .account_id
                .ok_or_else(|| anyhow!("当前账户范围需要 account_id"))?;
            bindings.push(Value::Integer(account_id));
            clauses.push(format!("m.account_id = ?{}", bindings.len()));
        }
        _ => {}
    }
    Ok(())
}

enum SearchTerm {
    Include(String),
    Exclude(String),
}

fn parse_search_terms(search: &str) -> Vec<SearchTerm> {
    let mut terms = Vec::new();
    for raw in search.split_whitespace() {
        let (exclude, body) = match raw.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, raw),
        };
        let body = body.trim().trim_matches('"').trim_end_matches('*');
        if body.is_empty() {
            continue;
        }
        terms.push(if exclude {
            SearchTerm::Exclude(body.to_string())
        } else {
            SearchTerm::Include(body.to_string())
        });
    }
    terms
}

fn like_term_clause(term: &str, bindings: &mut Vec<Value>, negate: bool) -> String {
    let pattern = Value::Text(format!("%{}%", term));
    let start = bindings.len() + 1;
    bindings.push(pattern.clone());
    bindings.push(pattern.clone());
    bindings.push(pattern.clone());
    bindings.push(pattern);
    let clause = format!(
        "(m.subject LIKE ?{start} OR m.from_addr LIKE ?{} OR m.from_name LIKE ?{} OR m.body_text LIKE ?{})",
        start + 1,
        start + 2,
        start + 3
    );
    if negate {
        format!("NOT {clause}")
    } else {
        clause
    }
}

fn fts_match_expr(long_terms: &[String], long_excludes: &[String]) -> Option<String> {
    let quote = |term: &str| format!("\"{}\"", term.replace('"', "\"\""));
    if long_terms.is_empty() {
        return None;
    }
    let mut expr = long_terms
        .iter()
        .map(|term| quote(term))
        .collect::<Vec<_>>()
        .join(" AND ");
    for term in long_excludes {
        expr.push_str(" NOT ");
        expr.push_str(&quote(term));
    }
    Some(expr)
}

fn list_messages_fts(
    conn: &Connection,
    q: &MessageQuery,
    scope: &str,
    terms: &[SearchTerm],
    page: i64,
    page_size: i64,
    paginate: bool,
) -> Result<Option<MessagePage>> {
    if fts_disabled() || !fts_table_exists(conn) {
        return Ok(None);
    }

    let mut long_terms = Vec::new();
    let mut long_excludes = Vec::new();
    let mut short_terms = Vec::new();
    let mut short_excludes = Vec::new();
    for term in terms {
        match term {
            SearchTerm::Include(text) => {
                if text.chars().count() >= 3 {
                    long_terms.push(text.clone());
                } else {
                    short_terms.push(text.clone());
                }
            }
            SearchTerm::Exclude(text) => {
                if text.chars().count() >= 3 {
                    long_excludes.push(text.clone());
                } else {
                    short_excludes.push(text.clone());
                }
            }
        }
    }
    let Some(match_expr) = fts_match_expr(&long_terms, &long_excludes) else {
        return Ok(None);
    };

    let mut clauses: Vec<String> = Vec::new();
    // 第一个绑定留给 MATCH，后续索引从 ?2 开始
    let mut bindings: Vec<Value> = vec![Value::Text(match_expr)];
    push_scope_filter(&mut clauses, &mut bindings, scope, q)?;
    for term in &short_terms {
        clauses.push(like_term_clause(term, &mut bindings, false));
    }
    for term in &short_excludes {
        clauses.push(like_term_clause(term, &mut bindings, true));
    }
    let where_sql = clauses.join(" AND ");
    let from_sql = "FROM messages_fts JOIN messages m ON m.id = messages_fts.rowid \
                    LEFT JOIN accounts a ON a.id = m.account_id \
                    LEFT JOIN folders f ON f.id = m.folder_id";

    let count_sql = format!("SELECT COUNT(*) {from_sql} WHERE messages_fts MATCH ?1 AND {where_sql}");
    let total: i64 =
        conn.query_row(&count_sql, params_from_iter(bindings.iter()), |r| r.get(0))?;

    let mut list_bindings = bindings.clone();
    let base_sql = format!(
        "SELECT {SUMMARY_COLS_M}, m.account_id, a.email_address, f.name {from_sql} \
         WHERE messages_fts MATCH ?1 AND {where_sql} \
         ORDER BY m.account_id, m.folder_id, m.date_sent DESC, m.id DESC"
    );
    let list_sql = if paginate {
        list_bindings.push(Value::Integer(page_size));
        list_bindings.push(Value::Integer((page - 1) * page_size));
        format!(
            "{base_sql} LIMIT ?{} OFFSET ?{}",
            list_bindings.len() - 1,
            list_bindings.len()
        )
    } else {
        base_sql
    };
    let mut stmt = conn.prepare(&list_sql)?;
    let items = stmt
        .query_map(params_from_iter(list_bindings.iter()), search_summary_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    Ok(Some(MessagePage {
        page_size: if paginate { page_size } else { items.len() as i64 },
        items,
        total,
        page: if paginate { page } else { 1 },
    }))
}

fn list_messages_like(
    conn: &Connection,
    q: &MessageQuery,
    scope: &str,
    terms: &[SearchTerm],
    page: i64,
    page_size: i64,
    paginate: bool,
) -> Result<MessagePage> {
    let mut clauses: Vec<String> = Vec::new();
    let mut bindings: Vec<Value> = Vec::new();
    push_scope_filter(&mut clauses, &mut bindings, scope, q)?;
    for term in terms {
        match term {
            SearchTerm::Include(text) => clauses.push(like_term_clause(text, &mut bindings, false)),
            SearchTerm::Exclude(text) => clauses.push(like_term_clause(text, &mut bindings, true)),
        }
    }
    let where_sql = clauses.join(" AND ");
    let from_sql = "FROM messages m \
                    LEFT JOIN accounts a ON a.id = m.account_id \
                    LEFT JOIN folders f ON f.id = m.folder_id";

    let count_sql = format!("SELECT COUNT(*) FROM messages m WHERE {where_sql}");
    let total: i64 =
        conn.query_row(&count_sql, params_from_iter(bindings.iter()), |r| r.get(0))?;

    let mut list_bindings = bindings.clone();
    let base_sql = format!(
        "SELECT {SUMMARY_COLS_M}, m.account_id, a.email_address, f.name {from_sql} \
         WHERE {where_sql} \
         ORDER BY m.account_id, m.folder_id, m.date_sent DESC, m.id DESC"
    );
    let list_sql = if paginate {
        list_bindings.push(Value::Integer(page_size));
        list_bindings.push(Value::Integer((page - 1) * page_size));
        format!(
            "{base_sql} LIMIT ?{} OFFSET ?{}",
            list_bindings.len() - 1,
            list_bindings.len()
        )
    } else {
        base_sql
    };
    let mut stmt = conn.prepare(&list_sql)?;
    let items = stmt
        .query_map(params_from_iter(list_bindings.iter()), search_summary_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    Ok(MessagePage {
        page_size: if paginate { page_size } else { items.len() as i64 },
        items,
        total,
        page: if paginate { page } else { 1 },
    })
}

pub fn list_messages(conn: &Connection, q: &MessageQuery) -> Result<MessagePage> {
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(50).clamp(1, 500);

    // 有搜索词：先尝试 FTS，短词/不可用时回退 LIKE
    if let Some(search) = q.search.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        let terms = parse_search_terms(search);
        let scope = resolve_scope(q);
        if let Some(result) = list_messages_fts(conn, q, scope, &terms, page, page_size, false)? {
            return Ok(result);
        }
        return list_messages_like(conn, q, scope, &terms, page, page_size, false);
    }

    // 无搜索词：保持原有列表行为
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
    let where_sql = clauses.join(" AND ");

    let count_sql = format!("SELECT COUNT(*) FROM messages WHERE {where_sql}");
    let total: i64 =
        conn.query_row(&count_sql, params_from_iter(bindings.iter()), |r| r.get(0))?;

    let mut list_bindings = bindings.clone();
    list_bindings.push(Value::Integer(page_size));
    list_bindings.push(Value::Integer((page - 1) * page_size));
    let list_sql = format!(
        "SELECT {SUMMARY_COLS} FROM messages WHERE {where_sql} \
         ORDER BY date_sent DESC, id DESC LIMIT ?{} OFFSET ?{}",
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
        "SELECT {SUMMARY_COLS}, cc_addrs, bcc_addrs, date_received, body_text, body_html, source, account_id
         FROM messages WHERE id = ?1 AND is_deleted = 0"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query_map([id], |row| {
        let mut summary = summary_from_row(row)?;
        summary.account_id = Some(row.get(19)?);
        let cc: Option<String> = row.get(13)?;
        let bcc: Option<String> = row.get(14)?;
        Ok(MessageDetail {
            summary,
            cc_addrs: addrs_from_json(cc.as_deref()),
            bcc_addrs: addrs_from_json(bcc.as_deref()),
            date_received: row.get(15)?,
            body_text: row.get(16)?,
            body_html: row.get(17)?,
            source: row.get(18)?,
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

// ------------------------------- 通讯录 -------------------------------

fn contact_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Contact> {
    Ok(Contact {
        id: row.get(0)?,
        email: row.get(1)?,
        name: row.get(2)?,
        is_auto: row.get::<_, i64>(3)? != 0,
        group_id: row.get(4)?,
        group_name: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

/// 联系人查询公共片段（带分组名）。
const CONTACT_SELECT: &str = "SELECT c.id, c.email, c.name, c.is_auto, c.group_id, g.name, \
     c.created_at, c.updated_at FROM contacts c LEFT JOIN contact_groups g ON g.id = c.group_id";

/// 把用户输入的「张三 <a@b.com>」拆成 (邮箱, 显示名)。
pub fn split_contact_input(raw: &str) -> Option<(String, Option<String>)> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if let (Some(start), Some(end)) = (raw.find('<'), raw.rfind('>')) {
        if end > start {
            let email = raw[start + 1..end].trim().to_string();
            let name = raw[..start].trim().trim_matches('"').trim().to_string();
            if !email.is_empty() {
                return Some((
                    email,
                    if name.is_empty() { None } else { Some(name) },
                ));
            }
        }
    }
    let email = raw
        .split_whitespace()
        .find(|part| part.contains('@'))
        .unwrap_or(raw)
        .trim()
        .to_string();
    if email.is_empty() {
        None
    } else {
        Some((email, None))
    }
}

/// 没有显示名时，从邮箱本地部分猜一个名字：`zhang.san@x.com` → `zhang san`。
pub fn guess_contact_name(email: &str) -> String {
    let local = email.split('@').next().unwrap_or(email);
    let cleaned: String = local
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    let name = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        email.to_string()
    } else {
        name
    }
}

fn escape_like(text: &str) -> String {
    text.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

pub fn list_contacts(conn: &Connection, search: Option<&str>) -> Result<Vec<Contact>> {
    let mut stmt;
    let rows;
    match search.map(str::trim).filter(|s| !s.is_empty()) {
        Some(term) => {
            let pattern = format!("%{}%", escape_like(term));
            stmt = conn.prepare(&format!(
                "{CONTACT_SELECT} \
                 WHERE c.email LIKE ?1 ESCAPE '\\' OR COALESCE(c.name,'') LIKE ?1 ESCAPE '\\' \
                 ORDER BY COALESCE(NULLIF(TRIM(c.name),''), c.email) COLLATE NOCASE"
            ))?;
            rows = stmt.query_map(params![pattern], contact_from_row)?;
        }
        None => {
            stmt = conn.prepare(&format!(
                "{CONTACT_SELECT} \
                 ORDER BY COALESCE(NULLIF(TRIM(c.name),''), c.email) COLLATE NOCASE"
            ))?;
            rows = stmt.query_map([], contact_from_row)?;
        }
    }
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// 写信时的自动补全：名字前缀 > 邮箱前缀 > 名字包含 > 邮箱包含。
pub fn suggest_contacts(conn: &Connection, query: &str, limit: i64) -> Result<Vec<Contact>> {
    let term = query.trim();
    if term.is_empty() {
        return Ok(Vec::new());
    }
    let limit = limit.clamp(1, 50);
    let prefix = format!("{}%", escape_like(term));
    let contains = format!("%{}%", escape_like(term));
    let mut stmt = conn.prepare(&format!(
        "{CONTACT_SELECT} \
         WHERE c.email LIKE ?2 ESCAPE '\\' OR COALESCE(c.name,'') LIKE ?2 ESCAPE '\\' \
         ORDER BY CASE \
             WHEN COALESCE(c.name,'') LIKE ?1 ESCAPE '\\' THEN 0 \
             WHEN c.email LIKE ?1 ESCAPE '\\' THEN 1 \
             WHEN COALESCE(c.name,'') LIKE ?2 ESCAPE '\\' THEN 2 \
             ELSE 3 END, \
             COALESCE(NULLIF(TRIM(c.name),''), c.email) COLLATE NOCASE \
         LIMIT ?3"
    ))?;
    let rows = stmt.query_map(params![prefix, contains, limit], contact_from_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn get_contact(conn: &Connection, id: i64) -> Result<Option<Contact>> {
    let mut stmt = conn.prepare(&format!("{CONTACT_SELECT} WHERE c.id = ?1"))?;
    let mut rows = stmt.query_map([id], contact_from_row)?;
    match rows.next() {
        Some(row) => Ok(Some(row?)),
        None => Ok(None),
    }
}

fn contact_name_or_guess(email: &str, name: Option<&str>) -> String {
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) => name.to_string(),
        None => guess_contact_name(email),
    }
}

fn contact_unique_error(email: &str, err: rusqlite::Error) -> anyhow::Error {
    match err {
        rusqlite::Error::SqliteFailure(code, _)
            if code.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            anyhow!("通讯录里已经有 {email} 了")
        }
        other => anyhow!(other),
    }
}

pub fn create_contact(conn: &Connection, input: &ContactInput) -> Result<Contact> {
    let (email, name) = split_contact_input(&input.email)
        .ok_or_else(|| anyhow!("邮箱地址不能为空"))?;
    if !email.contains('@') {
        return Err(anyhow!("邮箱地址格式不正确：{email}"));
    }
    let name = contact_name_or_guess(&email, name.as_deref().or(input.name.as_deref()));
    let ts = now();
    conn.execute(
        "INSERT INTO contacts (email, name, is_auto, group_id, created_at, updated_at) \
         VALUES (?1,?2,0,?3,?4,?4)",
        params![email, name, input.group_id, ts],
    )
    .map_err(|e| contact_unique_error(&email, e))?;
    let id = conn.last_insert_rowid();
    get_contact(conn, id)?.ok_or_else(|| anyhow!("联系人创建后读取失败"))
}

pub fn update_contact(conn: &Connection, id: i64, input: &ContactInput) -> Result<Option<Contact>> {
    let (email, inline_name) = split_contact_input(&input.email)
        .ok_or_else(|| anyhow!("邮箱地址不能为空"))?;
    if !email.contains('@') {
        return Err(anyhow!("邮箱地址格式不正确：{email}"));
    }
    let name = contact_name_or_guess(&email, inline_name.as_deref().or(input.name.as_deref()));
    let changed = conn
        .execute(
            "UPDATE contacts SET email = ?2, name = ?3, is_auto = 0, updated_at = ?4 WHERE id = ?1",
            params![id, email, name, now()],
        )
        .map_err(|e| contact_unique_error(&email, e))?;
    if changed == 0 {
        return Ok(None);
    }
    get_contact(conn, id)
}

/// 移动联系人到分组（`None` = 未分组）。
pub fn set_contact_group(
    conn: &Connection,
    id: i64,
    group_id: Option<i64>,
) -> Result<Option<Contact>> {
    let changed = conn.execute(
        "UPDATE contacts SET group_id = ?2, updated_at = ?3 WHERE id = ?1",
        params![id, group_id, now()],
    )?;
    if changed == 0 {
        return Ok(None);
    }
    get_contact(conn, id)
}

pub fn delete_contact(conn: &Connection, id: i64) -> Result<bool> {
    Ok(conn.execute("DELETE FROM contacts WHERE id = ?1", [id])? > 0)
}

// ------------------------------- 通讯录分组 -------------------------------

fn contact_group_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ContactGroup> {
    Ok(ContactGroup {
        id: row.get(0)?,
        name: row.get(1)?,
        sort_order: row.get(2)?,
        contact_count: row.get(3)?,
        created_at: row.get(4)?,
    })
}

pub fn list_contact_groups(conn: &Connection) -> Result<Vec<ContactGroup>> {
    let mut stmt = conn.prepare(
        "SELECT g.id, g.name, g.sort_order, COUNT(c.id) AS contact_count, g.created_at \
         FROM contact_groups g LEFT JOIN contacts c ON c.group_id = g.id \
         GROUP BY g.id, g.name, g.sort_order, g.created_at \
         ORDER BY g.sort_order, g.name COLLATE NOCASE",
    )?;
    let rows = stmt.query_map([], contact_group_from_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn get_contact_group(conn: &Connection, id: i64) -> Result<Option<ContactGroup>> {
    let mut stmt = conn.prepare(
        "SELECT g.id, g.name, g.sort_order, COUNT(c.id), g.created_at \
         FROM contact_groups g LEFT JOIN contacts c ON c.group_id = g.id \
         WHERE g.id = ?1 GROUP BY g.id, g.name, g.sort_order, g.created_at",
    )?;
    let mut rows = stmt.query_map([id], contact_group_from_row)?;
    match rows.next() {
        Some(row) => Ok(Some(row?)),
        None => Ok(None),
    }
}

pub fn create_contact_group(conn: &Connection, input: &ContactGroupInput) -> Result<ContactGroup> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(anyhow!("分组名称不能为空"));
    }
    let sort_order = match input.sort_order {
        Some(order) => order,
        None => conn.query_row(
            "SELECT COALESCE(MAX(sort_order), 0) + 1 FROM contact_groups",
            [],
            |r| r.get(0),
        )?,
    };
    conn.execute(
        "INSERT INTO contact_groups (name, sort_order, created_at) VALUES (?1,?2,?3)",
        params![name, sort_order, now()],
    )
    .map_err(|e| match e {
        rusqlite::Error::SqliteFailure(code, _)
            if code.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            anyhow!("已经有同名分组「{name}」了")
        }
        other => anyhow!(other),
    })?;
    let id = conn.last_insert_rowid();
    get_contact_group(conn, id)?.ok_or_else(|| anyhow!("分组创建后读取失败"))
}

pub fn rename_contact_group(
    conn: &Connection,
    id: i64,
    input: &ContactGroupInput,
) -> Result<Option<ContactGroup>> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(anyhow!("分组名称不能为空"));
    }
    let changed = conn
        .execute(
            "UPDATE contact_groups SET name = ?2 WHERE id = ?1",
            params![id, name],
        )
        .map_err(|e| match e {
            rusqlite::Error::SqliteFailure(code, _)
                if code.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                anyhow!("已经有同名分组「{name}」了")
            }
            other => anyhow!(other),
        })?;
    if changed == 0 {
        return Ok(None);
    }
    get_contact_group(conn, id)
}

/// 删除分组；组内联系人变成「未分组」（不会删除联系人）。
pub fn delete_contact_group(conn: &Connection, id: i64) -> Result<bool> {
    Ok(conn.execute("DELETE FROM contact_groups WHERE id = ?1", [id])? > 0)
}

// ------------------------------- 自动收集 -------------------------------

/// 设置开关：缺省开启（老库、新库行为一致）。
pub fn contacts_auto_collect_enabled(conn: &Connection) -> Result<bool> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'contacts_auto_collect'",
            [],
            |r| r.get(0),
        )
        .ok();
    Ok(match value.as_deref() {
        Some(v) => !matches!(v.trim(), "0" | "false" | "off" | "no"),
        None => true,
    })
}

fn upsert_auto_contact(conn: &Connection, email: &str, name: Option<&str>) -> Result<bool> {
    // name 来自邮件头 = 可信，可覆盖之前从邮箱猜出来的名字；
    // 用户手工改过的名字（is_auto = 0）永远不覆盖。
    let trusted = name.map(str::trim).filter(|n| !n.is_empty()).is_some();
    let name = contact_name_or_guess(email, name);
    let ts = now();
    let changed = conn.execute(
        "INSERT INTO contacts (email, name, is_auto, created_at, updated_at) VALUES (?1,?2,1,?3,?3) \
         ON CONFLICT(email) DO UPDATE SET \
             name = CASE \
                 WHEN contacts.is_auto = 0 THEN contacts.name \
                 WHEN ?4 = 1 THEN excluded.name \
                 ELSE COALESCE(NULLIF(TRIM(contacts.name),''), excluded.name) \
             END, \
             updated_at = excluded.updated_at",
        params![email, name, ts, trusted as i64],
    )?;
    Ok(changed > 0)
}

/// 把一封邮件的发件人与收件人收进通讯录（可在设置里关闭）。
///
/// 规则：
/// - 跳过本机账户自己的地址；
/// - 已有联系人只补空名字，绝不覆盖用户改过的名字；
/// - 草稿不收集。
pub fn auto_collect_contacts(
    conn: &Connection,
    from_addr: Option<&str>,
    from_name: Option<&str>,
    recipients: &[String],
) -> Result<usize> {
    if !contacts_auto_collect_enabled(conn)? {
        return Ok(0);
    }
    auto_collect_contacts_inner(conn, from_addr, from_name, recipients)
}

fn auto_collect_contacts_inner(
    conn: &Connection,
    from_addr: Option<&str>,
    from_name: Option<&str>,
    recipients: &[String],
) -> Result<usize> {
    let own: Vec<String> = list_accounts(conn)?
        .into_iter()
        .map(|a| a.email_address.to_lowercase())
        .collect();

    let mut candidates: Vec<(String, Option<String>)> = Vec::new();
    if let Some(addr) = from_addr {
        if let Some((email, inline_name)) = split_contact_input(addr) {
            candidates.push((email, from_name.map(str::to_string).or(inline_name)));
        }
    }
    for raw in recipients {
        if let Some((email, inline_name)) = split_contact_input(raw) {
            candidates.push((email, inline_name));
        }
    }

    let mut count = 0;
    let mut seen: Vec<String> = Vec::new();
    for (email, name) in candidates {
        let key = email.to_lowercase();
        if !email.contains('@') || own.contains(&key) || seen.contains(&key) {
            continue;
        }
        seen.push(key);
        if upsert_auto_contact(conn, &email, name.as_deref())? {
            count += 1;
        }
    }
    Ok(count)
}

/// 从 messages 表补收一次历史联系人（设置里打开自动收集后可选执行）。
pub fn collect_contacts_from_history(conn: &Connection) -> Result<usize> {
    let mut stmt = conn.prepare(
        "SELECT from_addr, from_name, to_addrs, cc_addrs FROM messages \
         WHERE is_draft = 0 AND is_deleted = 0 AND from_addr IS NOT NULL",
    )?;
    let rows = stmt.query_map([], |row| {
        let from: Option<String> = row.get(0)?;
        let from_name: Option<String> = row.get(1)?;
        let to: Option<String> = row.get(2)?;
        let cc: Option<String> = row.get(3)?;
        Ok((from, from_name, to, cc))
    })?;
    let mut total = 0;
    for row in rows {
        let (from, from_name, to, cc) = row?;
        let mut recipients = addrs_from_json(to.as_deref());
        recipients.extend(addrs_from_json(cc.as_deref()));
        total += auto_collect_contacts_inner(conn, from.as_deref(), from_name.as_deref(), &recipients)?;
    }
    Ok(total)
}

// ------------------------------- 账户连接健康状态 -------------------------------

/// 把错误粗分为几类，前端据此给不同建议。
pub fn classify_account_error(message: &str) -> &'static str {
    let lower = message.to_lowercase();
    if message.contains("解密失败") || message.contains("密钥") {
        return "key";
    }
    if [
        "authentication", "authenticate", "auth", "login", "credential", "password",
        "unsafe login", "认证", "登录失败", "授权码",
    ]
    .iter()
    .any(|key| lower.contains(key))
    {
        return "auth";
    }
    if [
        "timeout", "timed out", "connection refused", "connect", "dns", "resolve",
        "unreachable", "handshake", "tls", "ssl", "超时", "连接", "网络",
    ]
    .iter()
    .any(|key| lower.contains(key))
    {
        return "network";
    }
    "other"
}

pub fn record_account_ok(conn: &Connection, account_id: i64) -> Result<()> {
    conn.execute(
        "UPDATE accounts SET last_ok_at = ?2, last_error = NULL, last_error_at = NULL, \
         last_error_kind = NULL WHERE id = ?1",
        params![account_id, now()],
    )?;
    Ok(())
}

pub fn record_account_error(conn: &Connection, account_id: i64, message: &str) -> Result<()> {
    let kind = classify_account_error(message);
    conn.execute(
        "UPDATE accounts SET last_error = ?2, last_error_at = ?3, last_error_kind = ?4 \
         WHERE id = ?1",
        params![account_id, message, now(), kind],
    )?;
    Ok(())
}

#[cfg(test)]
mod account_health_tests {
    use super::classify_account_error;

    #[test]
    fn classifies_auth_errors() {
        assert_eq!(classify_account_error("LOGIN failed: invalid credentials"), "auth");
        assert_eq!(classify_account_error("IMAP AUTHENTICATE 认证失败"), "auth");
        assert_eq!(classify_account_error("Unsafe Login. Please contact"), "auth");
    }

    #[test]
    fn classifies_key_and_network_errors() {
        assert_eq!(classify_account_error("解密失败（密钥不匹配或数据损坏）"), "key");
        assert_eq!(classify_account_error("Connection refused (os error 111)"), "network");
        assert_eq!(classify_account_error("operation timed out"), "network");
        assert_eq!(classify_account_error("something odd"), "other");
    }
}

// ------------------------------- 设置读取 & 登录会话 -------------------------------

pub fn get_setting(conn: &Connection, key: &str) -> Result<Option<String>> {
    use rusqlite::OptionalExtension;
    Ok(conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
}

pub fn delete_setting(conn: &Connection, key: &str) -> Result<()> {
    conn.execute("DELETE FROM settings WHERE key = ?1", [key])?;
    Ok(())
}

pub fn create_auth_session(
    conn: &Connection,
    token: &str,
    expires_at: i64,
    user_agent: Option<&str>,
) -> Result<()> {
    conn.execute(
        "INSERT INTO auth_sessions (token, created_at, expires_at, user_agent) VALUES (?1,?2,?3,?4)",
        params![token, now(), expires_at, user_agent],
    )?;
    Ok(())
}

pub fn auth_session_valid(conn: &Connection, token: &str) -> Result<bool> {
    let expires: Option<i64> = conn
        .query_row(
            "SELECT expires_at FROM auth_sessions WHERE token = ?1",
            [token],
            |r| r.get(0),
        )
        .ok();
    match expires {
        Some(expires_at) if expires_at > now() => Ok(true),
        Some(_) => {
            conn.execute("DELETE FROM auth_sessions WHERE token = ?1", [token])?;
            Ok(false)
        }
        None => Ok(false),
    }
}

pub fn delete_auth_session(conn: &Connection, token: &str) -> Result<()> {
    conn.execute("DELETE FROM auth_sessions WHERE token = ?1", [token])?;
    Ok(())
}

pub fn delete_all_auth_sessions(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM auth_sessions", [])?;
    Ok(())
}

/// 清理过期会话（登录时顺手调用）。
pub fn purge_expired_auth_sessions(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM auth_sessions WHERE expires_at <= ?1", [now()])?;
    Ok(())
}
