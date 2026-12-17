use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::db::queries;
use crate::mail::parser::extract_attachment;
use crate::models::{
    addrs_to_json, Attachment, AttachmentQuery, FlagRequest, MessageDetail, MessagePage,
    MessageQuery, MoveRequest, NewMessage,
};

use super::error::{ApiError, ApiResult};
use super::tasks::SharedState;

#[derive(Debug, Clone, serde::Deserialize)]
pub struct DraftAttachment {
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub content_type: Option<String>,
    /// base64 编码的文件内容
    pub data: String,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct DraftRequest {
    pub account_id: i64,
    /// 已有草稿 id；传入时原地更新同一封草稿，不再新建。
    #[serde(default)]
    pub draft_id: Option<i64>,
    #[serde(default)]
    pub attachments: Vec<DraftAttachment>,
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub cc: String,
    #[serde(default)]
    pub bcc: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub body: String,
}

fn split_addrs(text: &str) -> Vec<String> {
    text.split([';', ','])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(ToString::to_string)
        .collect()
}

pub(crate) fn pct_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

pub(crate) fn attachment_disposition(filename: &str) -> String {
    let ascii: String = filename
        .chars()
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() && c != '"' && c != '\\' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if filename.is_ascii() {
        format!("attachment; filename=\"{ascii}\"")
    } else {
        format!(
            "attachment; filename=\"{ascii}\"; filename*=UTF-8''{}",
            pct_encode(filename)
        )
    }
}

/// base64 折行（MIME 习惯 76 列）
fn wrap_base64(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 76);
    for (idx, chunk) in text.as_bytes().chunks(76).enumerate() {
        if idx > 0 {
            out.push_str("\r\n");
        }
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
    }
    out
}

struct PreparedAttachment {
    filename: String,
    content_type: String,
    base64: String,
    size_bytes: i64,
}

fn prepare_attachments(
    attachments: &[DraftAttachment],
) -> Result<Vec<PreparedAttachment>, base64::DecodeError> {
    use base64::Engine as _;
    let mut out = Vec::with_capacity(attachments.len());
    for attachment in attachments {
        let bytes = base64::engine::general_purpose::STANDARD.decode(&attachment.data)?;
        out.push(PreparedAttachment {
            filename: attachment
                .filename
                .clone()
                .unwrap_or_else(|| "attachment.bin".to_string()),
            content_type: attachment
                .content_type
                .clone()
                .unwrap_or_else(|| "application/octet-stream".to_string()),
            base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
            size_bytes: bytes.len() as i64,
        });
    }
    Ok(out)
}

fn build_draft_raw(
    from: &str,
    to: &str,
    cc: &str,
    bcc: &str,
    subject: &str,
    body: &str,
    message_id: &str,
    attachments: &[PreparedAttachment],
) -> Vec<u8> {
    let mut raw = String::new();
    raw.push_str(&format!("From: {from}\r\n"));
    if !to.is_empty() {
        raw.push_str(&format!("To: {to}\r\n"));
    }
    if !cc.is_empty() {
        raw.push_str(&format!("Cc: {cc}\r\n"));
    }
    if !bcc.is_empty() {
        raw.push_str(&format!("Bcc: {bcc}\r\n"));
    }
    raw.push_str(&format!("Subject: {subject}\r\n"));
    raw.push_str(&format!("Message-ID: <{message_id}>\r\n"));
    raw.push_str("MIME-Version: 1.0\r\n");

    if attachments.is_empty() {
        raw.push_str("Content-Type: text/plain; charset=utf-8\r\n");
        raw.push_str("Content-Transfer-Encoding: 8bit\r\n\r\n");
        raw.push_str(body);
        raw.push_str("\r\n");
        return raw.into_bytes();
    }

    let boundary = format!("----wormail-{message_id}");
    raw.push_str(&format!(
        "Content-Type: multipart/mixed; boundary=\"{boundary}\"\r\n\r\n"
    ));
    raw.push_str(&format!("--{boundary}\r\n"));
    raw.push_str("Content-Type: text/plain; charset=utf-8\r\n");
    raw.push_str("Content-Transfer-Encoding: 8bit\r\n\r\n");
    raw.push_str(body);
    raw.push_str("\r\n");
    for attachment in attachments {
        raw.push_str(&format!("--{boundary}\r\n"));
        raw.push_str(&format!(
            "Content-Type: {}; name=\"{}\"\r\n",
            attachment.content_type, attachment.filename
        ));
        raw.push_str(&format!(
            "Content-Disposition: {}\r\n",
            attachment_disposition(&attachment.filename)
        ));
        raw.push_str("Content-Transfer-Encoding: base64\r\n\r\n");
        raw.push_str(&wrap_base64(&attachment.base64));
        raw.push_str("\r\n");
    }
    raw.push_str(&format!("--{boundary}--\r\n"));
    raw.into_bytes()
}

fn saved_password(state: &SharedState, account_id: i64) -> Option<String> {
    let conn = state.db.lock().unwrap();
    let enc = queries::get_password_enc(&conn, account_id).ok().flatten()?;
    state.crypto.decrypt(&enc).ok()
}

async fn delete_remote_message_best_effort(
    state: &SharedState,
    account_id: i64,
    kind: &'static str,
    remote_path: Option<String>,
    uid: Option<i64>,
) {
    let Some(uid) = uid else { return };
    let (account, password) = {
        let conn = state.db.lock().unwrap();
        let Ok(Some(account)) = queries::get_account(&conn, account_id) else { return };
        let Some(enc) = queries::get_password_enc(&conn, account_id).ok().flatten() else { return };
        let Ok(password) = state.crypto.decrypt(&enc) else { return };
        (account, password)
    };
    if account.protocol != "imap" {
        return;
    }
    let result = tokio::task::spawn_blocking(move || {
        crate::mail::imap_sync::delete_from_kind(
            &account,
            &password,
            kind,
            remote_path.as_deref(),
            uid,
        )
    })
    .await;
    match result {
        Ok(Ok(_)) => {}
        Ok(Err(err)) => tracing::warn!("删除远端 {kind} 邮件失败（不影响本地）: {err:#}"),
        Err(err) => tracing::warn!("删除远端 {kind} 邮件线程异常: {err}"),
    }
}

/// 把撰写的内容保存为草稿（写入该账户的草稿箱）。
/// 传入 `draft_id` 时原地更新同一封草稿。
pub async fn save_draft(
    State(state): State<SharedState>,
    Json(req): Json<DraftRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let prepared = prepare_attachments(&req.attachments)
        .map_err(|e| ApiError::bad_request(format!("附件 base64 解析失败: {e}")))?;

    let (account, drafts_folder, drafts_remote, id, raw, old_uid, old_remote, created) = {
        let conn = state.db.lock().unwrap();
        let account = queries::get_account(&conn, req.account_id)?
            .ok_or_else(|| ApiError::not_found(format!("账户 {} 不存在", req.account_id)))?;

        let drafts = queries::list_folders(&conn, req.account_id)?
            .into_iter()
            .find(|folder| folder.kind == "drafts");
        let (drafts_folder, drafts_remote) = match drafts {
            Some(folder) => (folder.id, folder.remote_path.clone()),
            None => (
                queries::create_folder(&conn, req.account_id, "草稿箱", "drafts", None, None)?,
                None,
            ),
        };

        // 已有草稿：校验归属并沿用稳定 Message-ID
        let existing = if let Some(draft_id) = req.draft_id {
            let meta = queries::message_mailbox_meta(&conn, draft_id)?
                .ok_or_else(|| ApiError::not_found(format!("草稿 {draft_id} 不存在")))?;
            let (account_id, _folder_id, is_draft, uid, folder_kind, remote_path) = meta;
            if account_id != req.account_id || !is_draft || folder_kind != "drafts" {
                return Err(ApiError::bad_request("指定的邮件不是该账户的草稿"));
            }
            let existing_message_id: Option<String> = conn.query_row(
                "SELECT message_id FROM messages WHERE id = ?1",
                [draft_id],
                |r| r.get(0),
            )?;
            Some((draft_id, existing_message_id, uid, remote_path))
        } else {
            None
        };

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let message_id = existing
            .as_ref()
            .and_then(|(_, mid, _, _)| mid.as_deref())
            .map(|mid| mid.strip_prefix("msgid:").unwrap_or(mid).to_string())
            .unwrap_or_else(|| format!("draft-{nanos}@wormail"));
        let raw = build_draft_raw(
            &account.email_address,
            &req.to,
            &req.cc,
            &req.bcc,
            &req.subject,
            &req.body,
            &message_id,
            &prepared,
        );
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        let mut message = NewMessage {
            account_id: req.account_id,
            folder_id: drafts_folder,
            message_id: Some(format!("msgid:{message_id}")),
            uid: None,
            subject: Some(req.subject.clone()),
            from_addr: Some(account.email_address.clone()),
            from_name: account.display_name.clone(),
            to_addrs: addrs_to_json(&split_addrs(&req.to)),
            cc_addrs: addrs_to_json(&split_addrs(&req.cc)),
            bcc_addrs: addrs_to_json(&split_addrs(&req.bcc)),
            date_sent: Some(now),
            date_received: Some(now),
            body_text: Some(req.body.clone()),
            body_html: None,
            raw_content: raw.clone(),
            size_bytes: raw.len() as i64,
            has_attachments: !prepared.is_empty(),
            is_read: true,
            is_starred: false,
            is_draft: true,
            source: "local_import".to_string(),
        };

        let (id, old_uid, old_remote, created) = if let Some((draft_id, _, uid, remote)) = existing {
            message.uid = uid;
            if !queries::update_draft_message(&conn, draft_id, &message)? {
                return Err(ApiError::not_found(format!("草稿 {draft_id} 不存在")));
            }
            queries::delete_attachments_for_message(&conn, draft_id)?;
            for (index, attachment) in prepared.iter().enumerate() {
                queries::insert_attachment(
                    &conn,
                    draft_id,
                    Some(&attachment.filename),
                    Some(&attachment.content_type),
                    Some(attachment.size_bytes),
                    None,
                    index as i64,
                )?;
            }
            queries::recalc_folder_counts(&conn, drafts_folder)?;
            (draft_id, uid, remote, false)
        } else {
            let id = queries::insert_message(&conn, &message)?;
            for (index, attachment) in prepared.iter().enumerate() {
                queries::insert_attachment(
                    &conn,
                    id,
                    Some(&attachment.filename),
                    Some(&attachment.content_type),
                    Some(attachment.size_bytes),
                    None,
                    index as i64,
                )?;
            }
            queries::recalc_folder_counts(&conn, drafts_folder)?;
            (id, None, None, true)
        };
        (
            account,
            drafts_folder,
            drafts_remote,
            id,
            raw,
            old_uid,
            old_remote,
            created,
        )
    };

    // IMAP 草稿尽力同步：更新时先删旧远端副本再追加新副本，失败不影响本地保存
    if account.protocol == "imap" {
        if let Some(password) = saved_password(&state, account.id) {
            if old_uid.is_some() {
                delete_remote_message_best_effort(
                    &state,
                    account.id,
                    "drafts",
                    old_remote.clone().or_else(|| drafts_remote.clone()),
                    old_uid,
                )
                .await;
            }
            let account_bg = account.clone();
            let remote_bg = drafts_remote.clone();
            let raw_bg = raw.clone();
            let result = tokio::task::spawn_blocking(move || {
                crate::mail::imap_sync::append_to_kind(
                    &account_bg,
                    &password,
                    "drafts",
                    remote_bg.as_deref(),
                    &raw_bg,
                    Some("\\Draft"),
                )
            })
            .await;
            match result {
                Ok(Ok(uid)) => {
                    if let Some(uid) = uid {
                        let conn = state.db.lock().unwrap();
                        let _ = queries::update_message_uid(&conn, id, Some(uid));
                    }
                }
                Ok(Err(err)) => tracing::warn!("同步草稿到 IMAP 失败（已保留本地草稿）: {err:#}"),
                Err(err) => tracing::warn!("同步草稿到 IMAP 线程异常: {err}"),
            }
        }
    }

    Ok(Json(serde_json::json!({
        "id": id,
        "draft_id": id,
        "folder_id": drafts_folder,
        "created": created,
    })))
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct SendRequest {
    pub account_id: i64,
    /// 从草稿发送时的草稿 id；发送成功后删除该草稿。
    #[serde(default)]
    pub draft_id: Option<i64>,
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub cc: String,
    #[serde(default)]
    pub bcc: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub attachments: Vec<DraftAttachment>,
}

/// 通过 SMTP 真正发送邮件，成功后把发出的原文存入发件箱。
pub async fn send(
    State(state): State<SharedState>,
    Json(req): Json<SendRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let (account, password_enc) = {
        let conn = state.db.lock().unwrap();
        let account = queries::get_account(&conn, req.account_id)?
            .ok_or_else(|| ApiError::not_found(format!("账户 {} 不存在", req.account_id)))?;
        let enc = queries::get_password_enc(&conn, req.account_id)?;
        (account, enc)
    };
    if account.protocol == "local" {
        return Err(ApiError::bad_request("本地虚拟账户不能发送邮件"));
    }
    let password = match password_enc {
        Some(enc) => match state.crypto.decrypt(&enc) {
            Ok(password) => password,
            Err(err) => {
                let message = format!("{err:#}");
                {
                    let conn = state.db.lock().unwrap();
                    let _ = queries::record_account_error(&conn, req.account_id, &message);
                }
                return Err(ApiError::bad_request(message));
            }
        },
        None => {
            let message = "该账户没有保存密码，请先到「编辑用户」里填写";
            {
                let conn = state.db.lock().unwrap();
                let _ = queries::record_account_error(&conn, req.account_id, message);
            }
            return Err(ApiError::bad_request(message));
        }
    };

    use base64::Engine as _;
    let mut attachments = Vec::new();
    for attachment in &req.attachments {
        let data = base64::engine::general_purpose::STANDARD
            .decode(&attachment.data)
            .map_err(|e| ApiError::bad_request(format!("附件 base64 解析失败: {e}")))?;
        attachments.push(crate::mail::smtp_send::OutgoingAttachment {
            filename: attachment
                .filename
                .clone()
                .unwrap_or_else(|| "attachment.bin".to_string()),
            content_type: attachment
                .content_type
                .clone()
                .unwrap_or_else(|| "application/octet-stream".to_string()),
            data,
        });
    }

    let to = split_addrs(&req.to);
    let cc = split_addrs(&req.cc);
    let bcc = split_addrs(&req.bcc);
    let bcc_for_sent = bcc.clone();
    let subject = req.subject.clone();
    let body = req.body.clone();
    if to.is_empty() {
        return Err(ApiError::bad_request("请至少填写一个收件人"));
    }

    // 草稿发送：先确认草稿归属，同时记录远端 UID 以便发送成功后清理
    let draft_meta = if let Some(draft_id) = req.draft_id {
        let conn = state.db.lock().unwrap();
        let meta = queries::message_mailbox_meta(&conn, draft_id)?
            .ok_or_else(|| ApiError::not_found(format!("草稿 {draft_id} 不存在")))?;
        let (account_id, _folder_id, is_draft, uid, folder_kind, remote_path) = meta;
        if account_id != req.account_id || !is_draft || folder_kind != "drafts" {
            return Err(ApiError::bad_request("指定的邮件不是该账户的草稿"));
        }
        Some((uid, remote_path))
    } else {
        None
    };

    let account_bg = account.clone();
    let password_bg = password.clone();
    let send_result = tokio::task::spawn_blocking(move || {
        crate::mail::smtp_send::send_mail(
            &account_bg,
            &password_bg,
            &to,
            &cc,
            &bcc,
            &subject,
            &body,
            &attachments,
        )
    })
    .await
    .map_err(|e| ApiError::internal(format!("发送线程异常: {e}")))?;

    let raw = match send_result {
        Ok(raw) => {
            let conn = state.db.lock().unwrap();
            let _ = queries::record_account_ok(&conn, account.id);
            raw
        }
        Err(err) => {
            let message = format!("{err:#}");
            {
                let conn = state.db.lock().unwrap();
                let _ = queries::record_account_error(&conn, account.id, &message);
            }
            return Err(ApiError::bad_request(message));
        }
    };

    // 存进发件箱（解析真实发出的原文，保证附件 part_index 与下载接口一致）
    let parsed = crate::mail::parser::parse_eml(&raw)?;
    let (sent_folder, sent_remote) = {
        let conn = state.db.lock().unwrap();
        let folders = queries::list_folders(&conn, account.id)?;
        match folders.into_iter().find(|folder| folder.kind == "sent") {
            Some(folder) => (folder.id, folder.remote_path.clone()),
            None => (
                queries::create_folder(&conn, account.id, "发件箱", "sent", None, None)?,
                None,
            ),
        }
    };

    // IMAP 账户尽力把已发送副本 APPEND 到远端 Sent 文件夹
    let mut remote_uid = None;
    if account.protocol == "imap" {
        let account_bg = account.clone();
        let password_bg = password.clone();
        let raw_bg = raw.clone();
        let remote_bg = sent_remote.clone();
        let result = tokio::task::spawn_blocking(move || {
            crate::mail::imap_sync::append_to_kind(
                &account_bg,
                &password_bg,
                "sent",
                remote_bg.as_deref(),
                &raw_bg,
                Some("\\Seen"),
            )
        })
        .await;
        match result {
            Ok(Ok(uid)) => remote_uid = uid,
            Ok(Err(err)) => tracing::warn!("保存已发送邮件到 IMAP 失败（已保留本地副本）: {err:#}"),
            Err(err) => tracing::warn!("保存已发送邮件到 IMAP 线程异常: {err}"),
        }
    }

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let message = NewMessage {
        account_id: account.id,
        folder_id: sent_folder,
        message_id: Some(parsed.dedupe_key.clone()),
        uid: remote_uid,
        subject: parsed.subject.clone(),
        from_addr: parsed.from_addr.clone(),
        from_name: parsed.from_name.clone(),
        to_addrs: addrs_to_json(&parsed.to_addrs),
        cc_addrs: addrs_to_json(&parsed.cc_addrs),
        // lettre 会从原文头里移除 Bcc，这里使用发送请求中的密送地址
        bcc_addrs: addrs_to_json(&bcc_for_sent),
        date_sent: parsed.date_sent.or(Some(now)),
        date_received: Some(now),
        body_text: parsed.body_text.clone(),
        body_html: parsed.body_html.clone(),
        raw_content: parsed.raw.clone(),
        size_bytes: parsed.raw.len() as i64,
        has_attachments: parsed.has_attachments,
        is_read: true,
        is_starred: false,
        is_draft: false,
        source: "local_import".to_string(),
    };

    let id = {
        let conn = state.db.lock().unwrap();
        let id = queries::insert_message(&conn, &message)?;
        for att in &parsed.attachments {
            queries::insert_attachment(
                &conn,
                id,
                att.filename.as_deref(),
                att.content_type.as_deref(),
                Some(att.size_bytes),
                att.content_id.as_deref(),
                att.part_index,
            )?;
        }
        if let Some(draft_id) = req.draft_id {
            let _ = queries::hard_delete_message(&conn, draft_id)?;
        }
        queries::recalc_folder_counts(&conn, sent_folder)?;
        id
    };

    // 发送成功后尽力清理远端旧草稿
    if let Some((old_uid, old_remote)) = draft_meta {
        delete_remote_message_best_effort(
            &state,
            account.id,
            "drafts",
            old_remote,
            old_uid,
        )
        .await;
    }

    Ok(Json(serde_json::json!({
        "id": id,
        "folder_id": sent_folder,
        "size_bytes": raw.len(),
    })))
}

pub async fn list(
    State(state): State<SharedState>,
    Query(query): Query<MessageQuery>,
) -> ApiResult<Json<MessagePage>> {
    let conn = state.db.lock().unwrap();
    Ok(Json(queries::list_messages(&conn, &query)?))
}

pub async fn detail(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<MessageDetail>> {
    let conn = state.db.lock().unwrap();
    queries::get_message_detail(&conn, id)?
        .map(Json)
        .ok_or_else(|| ApiError::not_found(format!("邮件 {id} 不存在")))
}

/// 原始 .eml 字节
pub async fn raw(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let bytes = {
        let conn = state.db.lock().unwrap();
        queries::raw_content(&conn, id)?
    }
    .ok_or_else(|| ApiError::not_found(format!("邮件 {id} 不存在")))?;

    let disposition = format!("attachment; filename=\"message-{id}.eml\"");
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        bytes,
    )
        .into_response())
}

pub async fn mark_read(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
    Json(body): Json<Option<FlagRequest>>,
) -> ApiResult<Json<serde_json::Value>> {
    let value = body.and_then(|b| b.value).unwrap_or(true);
    let conn = state.db.lock().unwrap();
    if !queries::set_read(&conn, id, value)? {
        return Err(ApiError::not_found(format!("邮件 {id} 不存在")));
    }
    Ok(Json(serde_json::json!({ "is_read": value })))
}

pub async fn mark_star(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
    Json(body): Json<Option<FlagRequest>>,
) -> ApiResult<Json<serde_json::Value>> {
    let value = body.and_then(|b| b.value).unwrap_or(true);
    let conn = state.db.lock().unwrap();
    if !queries::set_starred(&conn, id, value)? {
        return Err(ApiError::not_found(format!("邮件 {id} 不存在")));
    }
    Ok(Json(serde_json::json!({ "is_starred": value })))
}

pub async fn move_message(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
    Json(body): Json<MoveRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let conn = state.db.lock().unwrap();
    if queries::get_folder(&conn, body.folder_id)?.is_none() {
        return Err(ApiError::not_found(format!("目标文件夹 {} 不存在", body.folder_id)));
    }
    if !queries::move_message(&conn, id, body.folder_id)? {
        return Err(ApiError::not_found(format!("邮件 {id} 不存在")));
    }
    Ok(Json(serde_json::json!({ "moved": true })))
}

pub async fn soft_delete(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<serde_json::Value>> {
    enum Outcome {
        Permanent {
            deleted: bool,
            discarded_draft: bool,
            remote_cleanup: Option<(i64, Option<i64>, Option<String>)>,
        },
        Moved {
            folder_id: i64,
        },
    }

    let outcome = {
        let conn = state.db.lock().unwrap();
        let Some((account_id, folder_id)) = queries::message_account(&conn, id)? else {
            return Err(ApiError::not_found(format!("邮件 {id} 不存在")));
        };
        let folder = queries::get_folder(&conn, folder_id)?
            .ok_or_else(|| ApiError::internal("邮件所在文件夹不存在"))?;

        // 废件箱内删除 = 彻底删除（并清 UIDL，下次 POP3 收取会重新下载）
        // 草稿箱内删除草稿也直接彻底删除，不进入废件箱（与其他邮件客户端一致）
        if folder.kind == "trash" || folder.kind == "drafts" {
            let remote_cleanup = if folder.kind == "drafts" {
                queries::message_mailbox_meta(&conn, id).ok().flatten().and_then(
                    |(account_id, _folder_id, is_draft, uid, folder_kind, remote_path)| {
                        if is_draft && folder_kind == "drafts" {
                            Some((account_id, uid, remote_path))
                        } else {
                            None
                        }
                    },
                )
            } else {
                None
            };
            let deleted = queries::hard_delete_message(&conn, id)?;
            Outcome::Permanent {
                deleted,
                discarded_draft: folder.kind == "drafts",
                remote_cleanup,
            }
        } else {
            let trash_id = match queries::list_folders(&conn, account_id)?
                .into_iter()
                .find(|folder| folder.kind == "trash")
            {
                Some(folder) => folder.id,
                None => queries::create_folder(&conn, account_id, "废件箱", "trash", None, None)?,
            };
            queries::move_message(&conn, id, trash_id)?;
            Outcome::Moved { folder_id: trash_id }
        }
    };

    match outcome {
        Outcome::Permanent {
            deleted,
            discarded_draft,
            remote_cleanup,
        } => {
            if let Some((account_id, uid, remote_path)) = remote_cleanup {
                delete_remote_message_best_effort(&state, account_id, "drafts", remote_path, uid)
                    .await;
            }
            Ok(Json(serde_json::json!({
                "deleted": deleted,
                "permanent": true,
                "discarded_draft": discarded_draft,
            })))
        }
        Outcome::Moved { folder_id } => Ok(Json(serde_json::json!({
            "deleted": true,
            "moved_to_trash": true,
            "folder_id": folder_id,
        }))),
    }
}

pub async fn attachments(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<Attachment>>> {
    let conn = state.db.lock().unwrap();
    if queries::get_message_detail(&conn, id)?.is_none() {
        return Err(ApiError::not_found(format!("邮件 {id} 不存在")));
    }
    Ok(Json(queries::list_attachments(&conn, id)?))
}

pub async fn download_attachment(
    State(state): State<SharedState>,
    Path((id, att_id)): Path<(i64, i64)>,
    Query(query): Query<AttachmentQuery>,
) -> ApiResult<Response> {
    let (attachment, raw) = {
        let conn = state.db.lock().unwrap();
        let attachment = queries::get_attachment(&conn, att_id)?
            .ok_or_else(|| ApiError::not_found(format!("附件 {att_id} 不存在")))?;
        if attachment.message_id != id {
            return Err(ApiError::not_found(format!("附件 {att_id} 不属于邮件 {id}")));
        }
        let raw = queries::raw_content(&conn, id)?
            .ok_or_else(|| ApiError::not_found(format!("邮件 {id} 的原始内容缺失")))?;
        (attachment, raw)
    };

    let (_, content_type, bytes) = extract_attachment(&raw, attachment.part_index)
        .ok_or_else(|| ApiError::not_found("无法从原始邮件中提取该附件"))?;

    let filename = attachment
        .filename
        .clone()
        .or_else(|| extract_attachment(&raw, attachment.part_index).and_then(|(n, _, _)| n))
        .unwrap_or_else(|| format!("attachment-{att_id}.bin"));
    let content_type = attachment
        .content_type
        .clone()
        .or(content_type)
        .unwrap_or_else(|| "application/octet-stream".to_string());

    // 只有白名单类型 + 显式 inline=1 才内联预览，其余一律下载
    let inline = query.inline.unwrap_or(0) == 1 && is_previewable(&content_type);
    Ok((
        [
            (header::CONTENT_TYPE, content_type),
            (
                header::CONTENT_DISPOSITION,
                content_disposition(&filename, inline),
            ),
        ],
        bytes,
    )
        .into_response())
}

/// 浏览器可安全内联展示的类型（排除 HTML/SVG/XML 等可执行脚本的格式）。
fn is_previewable(content_type: &str) -> bool {
    let ct = content_type.to_ascii_lowercase();
    (ct.starts_with("image/") && !ct.contains("svg"))
        || ct == "application/pdf"
        || (ct.starts_with("text/") && !ct.contains("html") && !ct.contains("xml"))
        || ct.starts_with("audio/")
        || ct.starts_with("video/")
}

/// 生成同时兼容 ASCII 与非 ASCII 文件名的 Content-Disposition。
fn content_disposition(filename: &str, inline: bool) -> String {
    let ascii: String = filename
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || "-_. ()[]".contains(c) { c } else { '_' })
        .collect();
    let mut encoded = String::new();
    for byte in filename.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(*byte as char)
            }
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    let mode = if inline { "inline" } else { "attachment" };
    format!("{mode}; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
}
