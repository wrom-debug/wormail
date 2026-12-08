//! 通讯录：手工增删改查 + 写信自动补全 + 从历史邮件补收。

use axum::extract::{Path, Query, State};
use axum::Json;

use crate::db::queries;
use crate::models::{AssignGroupInput, Contact, ContactGroup, ContactGroupInput, ContactInput, ContactQuery, SuggestQuery};

use super::error::{ApiError, ApiResult};
use super::tasks::SharedState;

pub async fn list(
    State(state): State<SharedState>,
    Query(query): Query<ContactQuery>,
) -> ApiResult<Json<Vec<Contact>>> {
    let conn = state.db.lock().unwrap();
    Ok(Json(queries::list_contacts(&conn, query.search.as_deref())?))
}

pub async fn suggest(
    State(state): State<SharedState>,
    Query(query): Query<SuggestQuery>,
) -> ApiResult<Json<Vec<Contact>>> {
    let term = query.q.unwrap_or_default();
    let limit = query.limit.unwrap_or(8);
    let conn = state.db.lock().unwrap();
    Ok(Json(queries::suggest_contacts(&conn, &term, limit)?))
}

pub async fn create(
    State(state): State<SharedState>,
    Json(input): Json<ContactInput>,
) -> ApiResult<Json<Contact>> {
    let conn = state.db.lock().unwrap();
    let contact = queries::create_contact(&conn, &input)
        .map_err(|e| ApiError::bad_request(format!("{e}")))?;
    Ok(Json(contact))
}

pub async fn update(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
    Json(input): Json<ContactInput>,
) -> ApiResult<Json<Contact>> {
    let conn = state.db.lock().unwrap();
    queries::update_contact(&conn, id, &input)
        .map_err(|e| ApiError::bad_request(format!("{e}")))?
        .map(Json)
        .ok_or_else(|| ApiError::not_found(format!("联系人 {id} 不存在")))
}

pub async fn delete(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<serde_json::Value>> {
    let conn = state.db.lock().unwrap();
    if !queries::delete_contact(&conn, id)? {
        return Err(ApiError::not_found(format!("联系人 {id} 不存在")));
    }
    Ok(Json(serde_json::json!({ "deleted": true })))
}

/// 从已有邮件历史里补收联系人（用于老库升级后一次性回填）。
pub async fn backfill(
    State(state): State<SharedState>,
) -> ApiResult<Json<serde_json::Value>> {
    let conn = state.db.lock().unwrap();
    let collected = queries::collect_contacts_from_history(&conn)?;
    Ok(Json(serde_json::json!({ "collected": collected })))
}

// ------------------------------- 分组 -------------------------------

pub async fn list_groups(
    State(state): State<SharedState>,
) -> ApiResult<Json<Vec<ContactGroup>>> {
    let conn = state.db.lock().unwrap();
    Ok(Json(queries::list_contact_groups(&conn)?))
}

pub async fn create_group(
    State(state): State<SharedState>,
    Json(input): Json<ContactGroupInput>,
) -> ApiResult<Json<ContactGroup>> {
    let conn = state.db.lock().unwrap();
    let group = queries::create_contact_group(&conn, &input)
        .map_err(|e| ApiError::bad_request(format!("{e}")))?;
    Ok(Json(group))
}

pub async fn rename_group(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
    Json(input): Json<ContactGroupInput>,
) -> ApiResult<Json<ContactGroup>> {
    let conn = state.db.lock().unwrap();
    queries::rename_contact_group(&conn, id, &input)
        .map_err(|e| ApiError::bad_request(format!("{e}")))?
        .map(Json)
        .ok_or_else(|| ApiError::not_found(format!("分组 {id} 不存在")))
}

pub async fn delete_group(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<serde_json::Value>> {
    let conn = state.db.lock().unwrap();
    if !queries::delete_contact_group(&conn, id)? {
        return Err(ApiError::not_found(format!("分组 {id} 不存在")));
    }
    Ok(Json(serde_json::json!({ "deleted": true })))
}

/// 把联系人移动到某个分组，`group_id: null` 表示移到「未分组」。
pub async fn assign_group(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
    Json(input): Json<AssignGroupInput>,
) -> ApiResult<Json<Contact>> {
    let conn = state.db.lock().unwrap();
    queries::set_contact_group(&conn, id, input.group_id)
        .map_err(|e| ApiError::bad_request(format!("{e}")))?
        .map(Json)
        .ok_or_else(|| ApiError::not_found(format!("联系人 {id} 不存在")))
}
