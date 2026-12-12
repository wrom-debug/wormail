pub mod accounts;
pub mod auth;
pub mod config;
pub mod contacts;
pub mod error;
pub mod events;
pub mod folders;
pub mod import_export;
pub mod messages;
pub mod qr;
pub mod settings;
pub mod static_assets;
pub mod tasks;

use std::sync::Arc;

use axum::routing::{delete, get, post, put};
use axum::Router;

use crate::AppState;

/// 备份上传上限：16GiB；32 位平台自动封顶到 `usize::MAX`。
///
/// 备份是整库 SQLite，体积随邮件量增长（几百 MB 到几 GB 很常见）。
/// `backup_inspect` 是边收边写盘的，这里只用来挡异常/误操作，不作为内存缓冲依据。
fn backup_body_limit() -> usize {
    (16u64 * 1024 * 1024 * 1024).min(usize::MAX as u64) as usize
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        // 鉴权（登录页 / 登录 / 登出 / 设置密码）
        .route("/login", get(auth::login_page))
        .route("/api/auth/state", get(auth::state))
        .route("/api/auth/login", post(auth::login))
        .route("/api/auth/logout", post(auth::logout))
        .route("/api/auth/password", post(auth::set_password))
        .route("/api/auth/password/disable", post(auth::disable_password))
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
        .route(
            "/api/import/upload",
            // 上传是流式落盘，单请求上限放宽到 256MB；前端仍会分批（每批约 16MB）
            post(import_export::import_upload)
                .layer(axum::extract::DefaultBodyLimit::max(256 * 1024 * 1024)),
        )
        .route("/api/export/snapshot", post(import_export::export_snapshot))
        .route("/api/folders/{id}/export.zip", get(import_export::export_folder_zip))
        .route(
            "/api/import/backup/inspect",
            // 备份是整库文件（几十 MB 到几 GB），且处理器是流式落盘，不会把整库读进内存。
            // 必须单独放宽：否则会继承全局 64MB 上限，大备份上传直接被 413 拒绝，
            // 前端表现为「无法读取备份」。
            post(import_export::backup_inspect)
                .layer(axum::extract::DefaultBodyLimit::max(backup_body_limit())),
        )
        .route("/api/import/backup/apply", post(import_export::backup_apply))
        .route("/api/backups/restore-point", get(import_export::restore_point))
        .route("/api/backups/undo", post(import_export::restore_undo))
        .route("/api/tasks/{id}", get(import_export::task_status))
        // 设置
        .route("/api/settings", get(settings::get_all).put(settings::put_all))
        // 新邮件事件（SSE）
        .route("/api/events", get(events::stream))
        // 当前配置 / 手机访问二维码
        .route("/api/config", get(config::get))
        .route("/api/qr.svg", get(qr::svg))
        .route("/qr", get(qr::page))
        // 通讯录
        .route("/api/contacts", get(contacts::list).post(contacts::create))
        .route("/api/contacts/suggest", get(contacts::suggest))
        .route("/api/contacts/backfill", post(contacts::backfill))
        .route(
            "/api/contacts/{id}",
            put(contacts::update).delete(contacts::delete),
        )
        .route("/api/contacts/{id}/group", put(contacts::assign_group))
        // 通讯录分组
        .route(
            "/api/contact-groups",
            get(contacts::list_groups).post(contacts::create_group),
        )
        .route(
            "/api/contact-groups/{id}",
            put(contacts::rename_group).delete(contacts::delete_group),
        )
        // 前端静态资源
        .fallback(static_assets::serve)
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024))
        .layer(tower_http::trace::TraceLayer::new_for_http())
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth::require_auth,
        ))
        .with_state(state)
}
