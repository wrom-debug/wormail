use std::collections::HashMap;

use axum::extract::State;
use axum::Json;

use crate::db::queries;
use crate::models::SettingsPayload;

use super::error::ApiResult;
use super::tasks::SharedState;

pub async fn get_all(
    State(state): State<SharedState>,
) -> ApiResult<Json<HashMap<String, String>>> {
    let conn = state.db.lock().unwrap();
    Ok(Json(queries::get_settings(&conn)?))
}

pub async fn put_all(
    State(state): State<SharedState>,
    Json(SettingsPayload(payload)): Json<SettingsPayload>,
) -> ApiResult<Json<HashMap<String, String>>> {
    let conn = state.db.lock().unwrap();
    for (key, value) in &payload {
        queries::put_setting(&conn, key, value)?;
    }
    Ok(Json(queries::get_settings(&conn)?))
}
