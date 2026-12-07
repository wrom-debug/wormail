use axum::extract::{Path, State};
use axum::Json;

use crate::db::queries;
use crate::models::{Account, AccountInput};

use super::error::{ApiError, ApiResult};
use super::tasks::SharedState;

pub async fn list(State(state): State<SharedState>) -> ApiResult<Json<Vec<Account>>> {
    let conn = state.db.lock().unwrap();
    Ok(Json(queries::list_accounts(&conn)?))
}

pub async fn get_one(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Account>> {
    let conn = state.db.lock().unwrap();
    queries::get_account(&conn, id)?
        .map(Json)
        .ok_or_else(|| ApiError::not_found(format!("账户 {id} 不存在")))
}

pub async fn create(
    State(state): State<SharedState>,
    Json(input): Json<AccountInput>,
) -> ApiResult<Json<Account>> {
    validate(&input)?;
    let password_enc = match input.password.as_deref() {
        Some(p) if !p.is_empty() => Some(state.crypto.encrypt(p)?),
        _ => None,
    };
    let conn = state.db.lock().unwrap();
    let id = queries::create_account(&conn, &input, password_enc.as_deref())
        .map_err(|e| ApiError::bad_request(format!("创建账户失败（邮箱可能已存在）: {e}")))?;
    // 新账户自动带齐 4 个系统文件夹
    queries::ensure_default_folders(&conn)?;
    let account = queries::get_account(&conn, id)?
        .ok_or_else(|| ApiError::internal("账户创建后读取失败"))?;
    Ok(Json(account))
}

pub async fn update(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
    Json(input): Json<AccountInput>,
) -> ApiResult<Json<Account>> {
    validate(&input)?;
    let password_enc = match input.password.as_deref() {
        // 空字符串表示清空密码（SQL 中用 NULLIF 转成 NULL）
        Some(p) => Some(if p.is_empty() {
            String::new()
        } else {
            state.crypto.encrypt(p)?
        }),
        None => None,
    };
    let conn = state.db.lock().unwrap();
    if !queries::update_account(&conn, id, &input, password_enc.as_deref())? {
        return Err(ApiError::not_found(format!("账户 {id} 不存在")));
    }
    let account = queries::get_account(&conn, id)?
        .ok_or_else(|| ApiError::internal("账户更新后读取失败"))?;
    Ok(Json(account))
}

pub async fn delete(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<serde_json::Value>> {
    let conn = state.db.lock().unwrap();
    if !queries::delete_account(&conn, id)? {
        return Err(ApiError::not_found(format!("账户 {id} 不存在")));
    }
    Ok(Json(serde_json::json!({ "deleted": true })))
}

/// 测试收件/发件连接（真实网络请求）。
pub async fn test(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<serde_json::Value>> {
    let (account, password_enc) = {
        let conn = state.db.lock().unwrap();
        let account = queries::get_account(&conn, id)?
            .ok_or_else(|| ApiError::not_found(format!("账户 {id} 不存在")))?;
        let enc = queries::get_password_enc(&conn, id)?;
        (account, enc)
    };

    if account.protocol == "local" {
        return Ok(Json(serde_json::json!({
            "ok": true,
            "incoming": { "ok": true, "message": "本地账户无需连接" },
            "outgoing": { "ok": true, "message": "本地账户无需连接" }
        })));
    }

    let password = match password_enc {
        Some(enc) => Some(state.crypto.decrypt(&enc)?),
        None => None,
    };

    // 收件
    let mut incoming = serde_json::json!({ "ok": false, "message": "未知协议" });
    match account.protocol.as_str() {
        "pop3" => {
            let host = account.incoming_host.clone().unwrap_or_default();
            let port = account.incoming_port.unwrap_or(995) as u16;
            let ssl = account.incoming_ssl;
            let username = account
                .username
                .clone()
                .filter(|u| !u.trim().is_empty())
                .unwrap_or_else(|| account.email_address.clone());
            let pwd = password.clone().unwrap_or_default();
            let result = tokio::task::spawn_blocking(move || {
                crate::mail::pop3_sync::test_connection(&host, port, ssl, &username, &pwd)
            })
            .await
            .map_err(|e| ApiError::internal(format!("测试线程异常: {e}")))?;
            incoming = match result {
                Ok(message) => serde_json::json!({ "ok": true, "message": message }),
                Err(err) => serde_json::json!({ "ok": false, "message": format!("{err:#}") }),
            };
        }
        "imap" => {
            let host = account.incoming_host.clone().unwrap_or_default();
            let port = account.incoming_port.unwrap_or(993) as u16;
            let ssl = account.incoming_ssl;
            let username = account
                .username
                .clone()
                .filter(|u| !u.trim().is_empty())
                .unwrap_or_else(|| account.email_address.clone());
            let pwd = password.clone().unwrap_or_default();
            let result = tokio::task::spawn_blocking(move || {
                crate::mail::imap_sync::test_connection(&host, port, ssl, &username, &pwd)
            })
            .await
            .map_err(|e| ApiError::internal(format!("测试线程异常: {e}")))?;
            incoming = match result {
                Ok(message) => serde_json::json!({ "ok": true, "message": message }),
                Err(err) => serde_json::json!({ "ok": false, "message": format!("{err:#}") }),
            };
        }
        _ => {}
    }

    // 发件
    let has_smtp = account
        .outgoing_host
        .as_deref()
        .map(|h| !h.trim().is_empty())
        .unwrap_or(false);
    let mut outgoing = if has_smtp {
        serde_json::json!({ "ok": false, "message": "未测试" })
    } else {
        serde_json::json!({ "ok": false, "message": "未配置发件服务器" })
    };
    if has_smtp {
        match password.clone() {
            Some(pwd) => {
                let account_bg = account.clone();
                let result = tokio::task::spawn_blocking(move || {
                    crate::mail::smtp_send::test_connection(&account_bg, &pwd)
                })
                .await
                .map_err(|e| ApiError::internal(format!("测试线程异常: {e}")))?;
                outgoing = match result {
                    Ok(message) => serde_json::json!({ "ok": true, "message": message }),
                    Err(err) => serde_json::json!({ "ok": false, "message": format!("{err:#}") }),
                };
            }
            None => {
                outgoing = serde_json::json!({ "ok": false, "message": "未保存密码" });
            }
        }
    }

    let incoming_ok = incoming["ok"].as_bool().unwrap_or(false);
    let outgoing_ok = outgoing["ok"].as_bool().unwrap_or(false) || !has_smtp;
    Ok(Json(serde_json::json!({
        "ok": incoming_ok && outgoing_ok,
        "incoming": incoming,
        "outgoing": outgoing,
    })))
}

/// POP3 收取：立即返回任务 id，进度通过 /api/tasks/{id} 轮询。
pub async fn sync(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<serde_json::Value>> {
    // 先做本地校验，避免建了任务才发现不能收
    let protocol = {
        let conn = state.db.lock().unwrap();
        let account = queries::get_account(&conn, id)?
            .ok_or_else(|| ApiError::not_found(format!("账户 {id} 不存在")))?;
        if !matches!(account.protocol.as_str(), "pop3" | "imap") {
            return Err(ApiError::bad_request(format!(
                "该账户协议是 {}，仅 pop3 / imap 账户支持收取",
                account.protocol
            )));
        }
        if queries::get_password_enc(&conn, id)?.is_none() {
            return Err(ApiError::bad_request("该账户没有保存密码"));
        }
        account.protocol
    };

    let is_pop3 = protocol == "pop3";
    let task_id = super::tasks::create(&state, if is_pop3 { "pop3_sync" } else { "imap_sync" });
    let state_bg = state.clone();
    let task_bg = task_id.clone();

    tokio::task::spawn_blocking(move || {
        super::tasks::update(&state_bg, &task_bg, |task| {
            task.status = "running".to_string();
        });

        let state_for_panic = state_bg.clone();
        let task_for_panic = task_bg.clone();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let result = if is_pop3 {
            crate::mail::pop3_sync::sync_account_with_progress(&state_bg, id, |processed, total| {
                super::tasks::update(&state_bg, &task_bg, |task| {
                    task.processed = processed;
                    if total > 0 {
                        task.total = total;
                    }
                });
            })
            .map(|report| (report.inserted, report.skipped, report.failed, report.errors))
        } else {
            crate::mail::imap_sync::sync_account_with_progress(&state_bg, id, |processed, total| {
                super::tasks::update(&state_bg, &task_bg, |task| {
                    task.processed = processed;
                    if total > 0 {
                        task.total = total;
                    }
                });
            })
            .map(|report| (report.inserted, report.skipped, report.failed, report.errors))
        };
        result
        }));

        let result = match outcome {
            Ok(result) => result,
            Err(panic) => {
                let reason = panic
                    .downcast_ref::<&str>()
                    .map(|s| s.to_string())
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "未知 panic".to_string());
                super::tasks::update(&state_for_panic, &task_for_panic, |task| {
                    task.status = "failed".to_string();
                    task.errors.push(format!("同步线程崩溃: {reason}"));
                });
                return;
            }
        };

        super::tasks::update(&state_bg, &task_bg, |task| match result {
            Ok((inserted, skipped, failed, errors)) => {
                task.status = "done".to_string();
                task.processed = task.total;
                task.success = inserted;
                task.skipped = skipped;
                task.failed = failed;
                task.errors = errors;
            }
            Err(err) => {
                task.status = "failed".to_string();
                task.errors.push(format!("{err:#}"));
            }
        });
    });

    let task = super::tasks::get(&state, &task_id)
        .ok_or_else(|| ApiError::internal("任务创建失败"))?;
    Ok(Json(serde_json::to_value(task).unwrap_or_default()))
}

fn validate(input: &AccountInput) -> ApiResult<()> {
    if input.email_address.trim().is_empty() {
        return Err(ApiError::bad_request("email_address 不能为空"));
    }
    if !matches!(input.protocol.as_str(), "imap" | "pop3" | "local") {
        return Err(ApiError::bad_request("protocol 必须是 imap / pop3 / local"));
    }
    Ok(())
}
