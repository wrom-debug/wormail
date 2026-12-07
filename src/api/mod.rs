pub mod accounts;
pub mod error;
pub mod folders;
pub mod import_export;
pub mod messages;
pub mod settings;
pub mod static_assets;
pub mod tasks;

use std::sync::Arc;

use axum::routing::{delete, get, post, put};
use axum::Router;

use crate::AppState;

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        // 账户
        .route("/api/accounts", get(accounts::list).post(accounts::create))
        .route(
            "/api/accounts/{id}",
            get(accounts::get_one).put(accounts::update).delete(accounts::delete),
        )
        .route("/api/accounts/{id}/test", post(accounts::test))
        .route("/api/accounts/{id}/sync", post(accounts::sync))
        .route("/api/accounts/{id}/folders", get(folders::list))
        // 文件夹
        .route("/api/folders", post(folders::create))
        .route("/api/folders/{id}", put(folders::rename).delete(folders::delete))
        .route("/api/folders/{id}/order", put(folders::reorder))
        .route("/api/folders/{id}/read", put(folders::mark_all_read))
        .route("/api/folders/{id}/messages", delete(folders::clear_messages))
        // 邮件
        .route("/api/messages", get(messages::list))
        .route("/api/messages/draft", post(messages::save_draft))
        .route("/api/messages/send", post(messages::send))
        .route(
            "/api/messages/{id}",
            get(messages::detail).delete(messages::soft_delete),
        )
        .route("/api/messages/{id}/raw", get(messages::raw))
        .route("/api/messages/{id}/read", put(messages::mark_read))
        .route("/api/messages/{id}/star", put(messages::mark_star))
        .route("/api/messages/{id}/move", put(messages::move_message))
        .route("/api/messages/{id}/attachments", get(messages::attachments))
        .route(
            "/api/messages/{id}/attachments/{att_id}",
            get(messages::download_attachment),
        )
        // 导入 / 导出 / 任务
        .route("/api/import/files", post(import_export::import_files))
        .route("/api/import/folder", post(import_export::import_folder))
        .route("/api/import/upload", post(import_export::import_upload))
        .route("/api/import/backup", post(import_export::import_backup))
        .route("/api/export/full", post(import_export::export_full))
        .route("/api/export/selective", post(import_export::export_selective))
        .route("/api/export/snapshot", post(import_export::export_snapshot))
        .route("/api/import/backup/inspect", post(import_export::backup_inspect))
        .route("/api/import/backup/apply", post(import_export::backup_apply))
        .route("/api/tasks/{id}", get(import_export::task_status))
        // 设置
        .route("/api/settings", get(settings::get_all).put(settings::put_all))
        // 前端静态资源
        .fallback(static_assets::serve)
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024))
        .layer(tower_http::trace::TraceLayer::new_for_http())
        .with_state(state)
}
