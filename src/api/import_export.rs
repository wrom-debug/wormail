use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Multipart, Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use crate::db::queries;
use crate::models::{
    BackupRequest, ExportRequest, ImportFilesRequest, ImportFolderRequest, TaskStatus,
};
use crate::AppState;

use super::error::{ApiError, ApiResult};
use super::tasks::{self, SharedState};

/// 导入本地文件：立即返回 task_id，后台执行，进度用 /api/tasks/{id} 轮询。
pub async fn import_files(
    State(state): State<SharedState>,
    Json(req): Json<ImportFilesRequest>,
) -> ApiResult<Json<TaskStatus>> {
    validate_target(&state, req.account_id, req.folder_id)?;
    if req.paths.is_empty() {
        return Err(ApiError::bad_request("paths 不能为空"));
    }

    let task_id = tasks::create(&state, "import");
    let state_bg = Arc::clone(&state);
    let task_bg = task_id.clone();
    let req_bg = req.clone();
    tokio::task::spawn_blocking(move || {
        let paths: Vec<PathBuf> = req_bg.paths.iter().map(PathBuf::from).collect();
        tasks::update(&state_bg, &task_bg, |t| {
            t.status = "running".to_string();
            t.total = paths.len() as i64;
        });
        let result = crate::import::import_paths(
            &state_bg,
            req_bg.account_id,
            req_bg.folder_id,
            &paths,
            |report| {
                tasks::update(&state_bg, &task_bg, |t| {
                    t.processed = report.success + report.skipped + report.failed;
                    t.success = report.success;
                    t.skipped = report.skipped;
                    t.failed = report.failed;
                    t.errors = report.errors.clone();
                });
            },
        );
        tasks::update(&state_bg, &task_bg, |t| match result {
            Ok(report) => {
                t.status = "done".to_string();
                t.success = report.success;
                t.skipped = report.skipped;
                t.failed = report.failed;
                t.errors = report.errors;
            }
            Err(err) => {
                t.status = "failed".to_string();
                t.errors.push(err.to_string());
            }
        });
    });

    let task = tasks::get(&state, &task_id)
        .ok_or_else(|| ApiError::internal("任务创建失败"))?;
    Ok(Json(task))
}

/// 浏览器文件选择器上传：multipart 里带 account_id、folder_id 与多个 files。
pub async fn import_upload(
    State(state): State<SharedState>,
    mut multipart: Multipart,
) -> ApiResult<Json<TaskStatus>> {
    let mut account_id: Option<i64> = None;
    let mut folder_id: Option<i64> = None;
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("上传内容解析失败: {e}")))?
    {
        let name = field.name().unwrap_or_default().to_string();
        match name.as_str() {
            "account_id" => {
                let text = field
                    .text()
                    .await
                    .map_err(|e| ApiError::bad_request(format!("account_id 读取失败: {e}")))?;
                account_id = text.trim().parse().ok();
            }
            "folder_id" => {
                let text = field
                    .text()
                    .await
                    .map_err(|e| ApiError::bad_request(format!("folder_id 读取失败: {e}")))?;
                folder_id = text.trim().parse().ok();
            }
            "files" => {
                let filename = field
                    .file_name()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "upload.eml".to_string());
                let data = field
                    .bytes()
                    .await
                    .map_err(|e| ApiError::bad_request(format!("文件读取失败: {e}")))?;
                if crate::import::is_eml_name(&filename) {
                    files.push((filename, data.to_vec()));
                }
            }
            _ => {
                let _ = field.bytes().await;
            }
        }
    }

    let account_id = account_id.ok_or_else(|| ApiError::bad_request("缺少 account_id"))?;
    let folder_id = folder_id.ok_or_else(|| ApiError::bad_request("缺少 folder_id"))?;
    validate_target(&state, account_id, folder_id)?;
    if files.is_empty() {
        return Err(ApiError::bad_request("没有收到 .eml 文件"));
    }

    let task_id = tasks::create(&state, "import_upload");
    let state_bg = Arc::clone(&state);
    let task_bg = task_id.clone();
    tokio::task::spawn_blocking(move || {
        tasks::update(&state_bg, &task_bg, |t| {
            t.status = "running".to_string();
            t.total = files.len() as i64;
        });
        let result = crate::import::import_uploads(
            &state_bg,
            account_id,
            folder_id,
            files,
            |report| {
                tasks::update(&state_bg, &task_bg, |t| {
                    t.processed = report.success + report.skipped + report.failed;
                    t.success = report.success;
                    t.skipped = report.skipped;
                    t.failed = report.failed;
                    t.errors = report.errors.clone();
                });
            },
        );
        tasks::update(&state_bg, &task_bg, |t| match result {
            Ok(report) => {
                t.status = "done".to_string();
                t.processed = t.total;
                t.success = report.success;
                t.skipped = report.skipped;
                t.failed = report.failed;
                t.errors = report.errors;
            }
            Err(err) => {
                t.status = "failed".to_string();
                t.errors.push(err.to_string());
            }
        });
    });

    let task = tasks::get(&state, &task_id).ok_or_else(|| ApiError::internal("任务创建失败"))?;
    Ok(Json(task))
}

/// 导入整个目录（可选递归）。
pub async fn import_folder(
    State(state): State<SharedState>,
    Json(req): Json<ImportFolderRequest>,
) -> ApiResult<Json<TaskStatus>> {
    validate_target(&state, req.account_id, req.folder_id)?;

    let task_id = tasks::create(&state, "import_folder");
    let state_bg = Arc::clone(&state);
    let task_bg = task_id.clone();
    tokio::task::spawn_blocking(move || {
        tasks::update(&state_bg, &task_bg, |t| t.status = "running".to_string());
        let result = crate::import::collect_eml_files(PathBuf::from(&req.path).as_path(), req.recursive)
            .and_then(|paths| {
                tasks::update(&state_bg, &task_bg, |t| t.total = paths.len() as i64);
                crate::import::import_paths(
                    &state_bg,
                    req.account_id,
                    req.folder_id,
                    &paths,
                    |report| {
                        tasks::update(&state_bg, &task_bg, |t| {
                            t.processed = report.success + report.skipped + report.failed;
                            t.success = report.success;
                            t.skipped = report.skipped;
                            t.failed = report.failed;
                            t.errors = report.errors.clone();
                        });
                    },
                )
            });
        tasks::update(&state_bg, &task_bg, |t| match result {
            Ok(report) => {
                t.status = "done".to_string();
                t.processed = t.total;
                t.success = report.success;
                t.skipped = report.skipped;
                t.failed = report.failed;
                t.errors = report.errors;
            }
            Err(err) => {
                t.status = "failed".to_string();
                t.errors.push(err.to_string());
            }
        });
    });

    let task = tasks::get(&state, &task_id)
        .ok_or_else(|| ApiError::internal("任务创建失败"))?;
    Ok(Json(task))
}

pub async fn task_status(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> ApiResult<Json<TaskStatus>> {
    tasks::get(&state, &id)
        .map(Json)
        .ok_or_else(|| ApiError::not_found(format!("任务 {id} 不存在")))
}

pub async fn export_full(
    State(state): State<SharedState>,
    Json(req): Json<ExportRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let out = PathBuf::from(&req.output_path);
    let state_bg = Arc::clone(&state);
    let out_path = out.clone();
    tokio::task::spawn_blocking(move || {
        let conn = state_bg.db.lock().unwrap();
        crate::export::export_full(&conn, &out_path)
    })
    .await
    .map_err(|e| ApiError::internal(format!("导出线程异常: {e}")))??;

    Ok(Json(json!({
        "mode": "full",
        "output_path": out.to_string_lossy(),
    })))
}

pub async fn export_selective(
    State(state): State<SharedState>,
    Json(req): Json<ExportRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let selection = req.selection.clone().unwrap_or_default();
    if selection.account_ids.is_empty() && selection.folder_ids.is_empty() {
        return Err(ApiError::bad_request("请至少选择一个文件夹"));
    }
    let out = PathBuf::from(&req.output_path);
    let state_bg = Arc::clone(&state);
    let out_path = out.clone();
    tokio::task::spawn_blocking(move || {
        let conn = state_bg.db.lock().unwrap();
        crate::export::export_selective(&conn, &out_path, &selection)
    })
    .await
    .map_err(|e| ApiError::internal(format!("导出线程异常: {e}")))??;

    Ok(Json(json!({
        "mode": "selective",
        "output_path": out.to_string_lossy(),
    })))
}

/// 备份恢复：mode = replace | merge
pub async fn import_backup(
    State(state): State<SharedState>,
    Json(req): Json<BackupRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let mode = req
        .mode
        .clone()
        .unwrap_or_else(|| "merge".to_string());
    if !matches!(mode.as_str(), "replace" | "merge") {
        return Err(ApiError::bad_request("mode 必须是 replace 或 merge"));
    }
    let src = PathBuf::from(&req.path);
    // 先校验备份文件，非法输入返回 400 而不是 500
    crate::export::validate_backup(&src)
        .map_err(|e| ApiError::bad_request(format!("备份文件无效: {e:#}")))?;
    let state_bg = Arc::clone(&state);
    let mode_bg = mode.clone();

    let response = tokio::task::spawn_blocking(move || -> anyhow::Result<serde_json::Value> {
        crate::export::validate_backup(&src)?;
        if mode_bg == "replace" {
            crate::export::restore_replace(&state_bg, &src)?;
            Ok(json!({ "mode": "replace", "restored": true }))
        } else {
            let report = crate::export::restore_merge(&state_bg, &src)?;
            Ok(json!({ "mode": "merge", "report": report }))
        }
    })
    .await
    .map_err(|e| ApiError::internal(format!("恢复线程异常: {e}")))??;

    Ok(Json(response))
}

fn unique_name(prefix: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{prefix}-{}-{nanos}", std::process::id())
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct SnapshotRequest {
    #[serde(default)]
    pub selection: Option<crate::models::Selection>,
}

/// 生成备份快照并直接返回字节，供浏览器保存到用户选择的位置。
pub async fn export_snapshot(
    State(state): State<SharedState>,
    Json(req): Json<SnapshotRequest>,
) -> ApiResult<Response> {
    let selection = req.selection;
    if let Some(sel) = &selection {
        if sel.account_ids.is_empty() && sel.folder_ids.is_empty() {
            return Err(ApiError::bad_request("请至少选择一个文件夹"));
        }
    }
    let state_bg = Arc::clone(&state);

    let bytes = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<u8>> {
        let conn = state_bg.db.lock().unwrap();
        let path = state_bg.data_dir.join(format!("{}.db", unique_name("export-snapshot")));
        let result = match &selection {
            None => crate::export::export_full(&conn, &path),
            Some(sel) => crate::export::export_selective(&conn, &path, sel),
        };
        let data = result.and_then(|_| std::fs::read(&path).map_err(Into::into));
        let _ = std::fs::remove_file(&path);
        data
    })
    .await
    .map_err(|e| ApiError::internal(format!("导出线程异常: {e}")))??;

    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"wormail-backup.db\"".to_string(),
            ),
        ],
        bytes,
    )
        .into_response())
}

/// 上传备份文件，返回内容摘要（用于恢复前预览），并把文件暂存到服务端。
pub async fn backup_inspect(
    State(state): State<SharedState>,
    mut multipart: Multipart,
) -> ApiResult<Json<serde_json::Value>> {
    let mut uploaded: Option<(String, Vec<u8>)> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("上传内容解析失败: {e}")))?
    {
        if field.name() == Some("file") {
            let name = field
                .file_name()
                .unwrap_or("backup.db")
                .to_string();
            let data = field
                .bytes()
                .await
                .map_err(|e| ApiError::bad_request(format!("读取备份文件失败: {e}")))?;
            uploaded = Some((name, data.to_vec()));
        } else {
            let _ = field.bytes().await;
        }
    }
    let (file_name, data) = uploaded.ok_or_else(|| ApiError::bad_request("没有收到备份文件"))?;

    let dir = state.data_dir.join("backup-tmp");
    std::fs::create_dir_all(&dir)
        .map_err(|e| ApiError::internal(format!("创建临时目录失败: {e}")))?;
    let token = format!("{}.db", unique_name("backup"));
    let path = dir.join(&token);
    std::fs::write(&path, &data)
        .map_err(|e| ApiError::internal(format!("保存备份失败: {e}")))?;

    match crate::export::summarize_backup(&path) {
        Ok(mut summary) => {
            summary["token"] = json!(token);
            summary["file_name"] = json!(file_name);
            Ok(Json(summary))
        }
        Err(err) => {
            let _ = std::fs::remove_file(&path);
            Err(ApiError::bad_request(format!("备份文件无效: {err:#}")))
        }
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct BackupApplyRequest {
    pub token: String,
    #[serde(default)]
    pub mode: Option<String>,
}

/// 使用已上传（inspected）的备份执行 replace / merge 恢复。
pub async fn backup_apply(
    State(state): State<SharedState>,
    Json(req): Json<BackupApplyRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let token = req.token.trim();
    let safe = !token.is_empty()
        && !token.contains("..")
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'));
    if !safe {
        return Err(ApiError::bad_request("非法的备份 token"));
    }
    let mode = req.mode.clone().unwrap_or_else(|| "merge".to_string());
    if !matches!(mode.as_str(), "replace" | "merge") {
        return Err(ApiError::bad_request("mode 必须是 replace 或 merge"));
    }

    let path = state.data_dir.join("backup-tmp").join(token);
    if !path.exists() {
        return Err(ApiError::not_found("备份已过期，请重新选择文件"));
    }

    let state_bg = Arc::clone(&state);
    let path_bg = path.clone();
    let mode_bg = mode.clone();
    let result = tokio::task::spawn_blocking(move || -> anyhow::Result<serde_json::Value> {
        crate::export::validate_backup(&path_bg)?;
        if mode_bg == "replace" {
            crate::export::restore_replace(&state_bg, &path_bg)?;
            Ok(json!({ "mode": "replace", "restored": true }))
        } else {
            let report = crate::export::restore_merge(&state_bg, &path_bg)?;
            Ok(json!({ "mode": "merge", "report": report }))
        }
    })
    .await
    .map_err(|e| ApiError::internal(format!("恢复线程异常: {e}")))?;
    let _ = std::fs::remove_file(&path);
    Ok(Json(result?))
}

fn validate_target(state: &AppState, account_id: i64, folder_id: i64) -> ApiResult<()> {
    let conn = state.db.lock().unwrap();
    if queries::get_account(&conn, account_id)?.is_none() {
        return Err(ApiError::not_found(format!("账户 {account_id} 不存在")));
    }
    let folder = queries::get_folder(&conn, folder_id)?
        .ok_or_else(|| ApiError::not_found(format!("文件夹 {folder_id} 不存在")))?;
    if folder.account_id != account_id {
        return Err(ApiError::bad_request("文件夹不属于指定账户"));
    }
    Ok(())
}
