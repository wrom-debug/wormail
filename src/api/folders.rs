use axum::extract::{Path, Query, State};
use axum::Json;

use crate::db::queries;
use crate::models::{Folder, FolderDeleteQuery, FolderInput, OrderInput};

use super::error::{ApiError, ApiResult};
use super::tasks::SharedState;

pub async fn list(
    State(state): State<SharedState>,
    Path(account_id): Path<i64>,
) -> ApiResult<Json<Vec<Folder>>> {
    let conn = state.db.lock().unwrap();
    if queries::get_account(&conn, account_id)?.is_none() {
        return Err(ApiError::not_found(format!("账户 {account_id} 不存在")));
    }
    Ok(Json(queries::list_folders(&conn, account_id)?))
}

/// 把文件夹及其子文件夹下的所有邮件标记为已读。
pub async fn mark_all_read(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<serde_json::Value>> {
    let conn = state.db.lock().unwrap();
    if queries::get_folder(&conn, id)?.is_none() {
        return Err(ApiError::not_found(format!("文件夹 {id} 不存在")));
    }
    let updated = queries::mark_folder_read(&conn, id)?;
    Ok(Json(serde_json::json!({ "updated": updated })))
}

/// 删除文件夹内所有邮件：
/// - 普通文件夹：移动到废件箱
/// - 废件箱：彻底删除（并清 UIDL，下次 POP3 收取会重新下载）
pub async fn clear_messages(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<serde_json::Value>> {
    let conn = state.db.lock().unwrap();
    let folder = queries::get_folder(&conn, id)?
        .ok_or_else(|| ApiError::not_found(format!("文件夹 {id} 不存在")))?;

    if folder.kind == "trash" {
        let deleted = queries::hard_delete_folder_messages(&conn, id)?;
        return Ok(Json(serde_json::json!({
            "deleted": deleted,
            "permanent": true,
        })));
    }

    let trash_id = find_or_create_trash(&conn, folder.account_id)?;
    if trash_id == id {
        return Err(ApiError::bad_request("不能把废件箱的邮件再移入废件箱"));
    }
    let moved = queries::move_folder_messages_to_trash(&conn, id, trash_id)?;
    Ok(Json(serde_json::json!({
        "deleted": moved,
        "moved_to_trash": true,
        "folder_id": trash_id,
    })))
}

pub async fn create(
    State(state): State<SharedState>,
    Json(input): Json<FolderInput>,
) -> ApiResult<Json<Folder>> {
    let account_id = input
        .account_id
        .ok_or_else(|| ApiError::bad_request("account_id 不能为空"))?;
    if input.name.trim().is_empty() {
        return Err(ApiError::bad_request("name 不能为空"));
    }
    let kind = input.kind.unwrap_or_else(|| "custom".to_string());
    if !matches!(
        kind.as_str(),
        "inbox" | "sent" | "drafts" | "trash" | "junk" | "custom" | "local_import"
    ) {
        return Err(ApiError::bad_request("非法的文件夹类型"));
    }
    let conn = state.db.lock().unwrap();
    if queries::get_account(&conn, account_id)?.is_none() {
        return Err(ApiError::not_found(format!("账户 {account_id} 不存在")));
    }
    if let Some(parent_id) = input.parent_id {
        let parent = queries::get_folder(&conn, parent_id)?
            .ok_or_else(|| ApiError::not_found(format!("父文件夹 {parent_id} 不存在")))?;
        if parent.account_id != account_id {
            return Err(ApiError::bad_request("父文件夹不属于该账户"));
        }
    }
    let id = queries::create_folder(
        &conn,
        account_id,
        input.name.trim(),
        &kind,
        input.remote_path.as_deref(),
        input.parent_id,
    )
    .map_err(|e| ApiError::bad_request(format!("创建文件夹失败: {e}")))?;
    let folder = queries::get_folder(&conn, id)?
        .ok_or_else(|| ApiError::internal("文件夹创建后读取失败"))?;
    Ok(Json(folder))
}

pub async fn rename(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
    Json(input): Json<FolderInput>,
) -> ApiResult<Json<Folder>> {
    if input.name.trim().is_empty() {
        return Err(ApiError::bad_request("name 不能为空"));
    }
    let conn = state.db.lock().unwrap();
    if !queries::rename_folder(&conn, id, input.name.trim())? {
        return Err(ApiError::not_found(format!("文件夹 {id} 不存在")));
    }
    let folder = queries::get_folder(&conn, id)?
        .ok_or_else(|| ApiError::internal("文件夹更新后读取失败"))?;
    Ok(Json(folder))
}

pub async fn delete(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
    Query(q): Query<FolderDeleteQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let conn = state.db.lock().unwrap();
    let folder = queries::get_folder(&conn, id)?
        .ok_or_else(|| ApiError::not_found(format!("文件夹 {id} 不存在")))?;
    // 系统文件夹（收件箱/草稿箱/发件箱/废件箱/垃圾箱）不允许删除
    if queries::is_system_folder_kind(&folder.kind) {
        return Err(ApiError::bad_request("系统文件夹不能删除"));
    }
    let mode = q.mode.unwrap_or_else(|| "cascade".to_string());
    match mode.as_str() {
        "cascade" => {
            queries::delete_folder_cascade(&conn, id)?;
        }
        "move_trash" => {
            let trash_id = find_or_create_trash(&conn, folder.account_id)?;
            if trash_id == id {
                return Err(ApiError::bad_request("不能把 trash 文件夹删除到自身"));
            }
            queries::delete_folder_move_trash(&conn, id, trash_id)?;
        }
        other => {
            return Err(ApiError::bad_request(format!(
                "mode 必须是 cascade 或 move_trash，收到 {other}"
            )));
        }
    }
    Ok(Json(serde_json::json!({ "deleted": true })))
}

fn find_or_create_trash(conn: &rusqlite::Connection, account_id: i64) -> ApiResult<i64> {
    let folders = queries::list_folders(conn, account_id)?;
    if let Some(folder) = folders.iter().find(|f| f.kind == "trash") {
        return Ok(folder.id);
    }
    Ok(queries::create_folder(conn, account_id, "废件箱", "trash", None, None)?)
}

pub async fn reorder(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
    Json(input): Json<OrderInput>,
) -> ApiResult<Json<Folder>> {
    let conn = state.db.lock().unwrap();
    if !queries::set_folder_order(&conn, id, input.sort_order)? {
        return Err(ApiError::not_found(format!("文件夹 {id} 不存在")));
    }
    let folder = queries::get_folder(&conn, id)?
        .ok_or_else(|| ApiError::internal("文件夹更新后读取失败"))?;
    Ok(Json(folder))
}
