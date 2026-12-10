use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Multipart, Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;
use tokio::io::AsyncWriteExt;

use crate::db::queries;
use crate::models::{ImportFilesRequest, ImportFolderRequest, TaskStatus};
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
        if let Ok(report) = &result {
            tracing::info!(
                "上传导入完成：成功 {} / 跳过 {} / 失败 {}",
                report.success,
                report.skipped,
                report.failed
            );
        } else if let Err(err) = &result {
            tracing::warn!("上传导入失败: {err:#}");
        }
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
///
/// 每个文件**流式写到临时文件**（不在内存里囤），再交给 `import_paths` 处理：
/// 这样一次选几百封、总量上 GB 的邮件也不会撑爆内存，也不会撞上请求体大小限制。
pub async fn import_upload(
    State(state): State<SharedState>,
    mut multipart: Multipart,
) -> ApiResult<Json<TaskStatus>> {
    let mut account_id: Option<i64> = None;
    let mut folder_id: Option<i64> = None;
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut total_bytes: u64 = 0;
    let mut index = 0usize;

    let temp_dir = unique_upload_dir(&state);
    std::fs::create_dir_all(&temp_dir)
        .map_err(|err| ApiError::internal(format!("创建临时目录失败: {err}")))?;

    while let Some(mut field) = multipart.next_field().await.map_err(|e| {
        // 连接被中断 / 请求体被拒绝时 axum 会在这里报错，浏览器侧通常只看到
        // "Failed to fetch"，所以必须留下日志与可读原因。
        tracing::warn!("上传解析失败（可能是连接中断或单次请求过大）: {e}");
        let _ = std::fs::remove_dir_all(&temp_dir);
        ApiError::bad_request(format!("上传中断（可重试，已成功的邮件不会重复）: {e}"))
    })? {
        let name = field.name().unwrap_or_default().to_string();
        match name.as_str() {
            "account_id" => {
                let text = field.text().await.map_err(|e| {
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    ApiError::bad_request(format!("account_id 读取失败: {e}"))
                })?;
                account_id = text.trim().parse().ok();
            }
            "folder_id" => {
                let text = field.text().await.map_err(|e| {
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    ApiError::bad_request(format!("folder_id 读取失败: {e}"))
                })?;
                folder_id = text.trim().parse().ok();
            }
            "files" => {
                let filename = field
                    .file_name()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "upload.eml".to_string());
                if !crate::import::is_eml_name(&filename) {
                    let _ = field.bytes().await;
                    continue;
                }
                index += 1;
                let path = temp_dir.join(temp_file_name(index, &filename));
                let mut file = tokio::fs::File::create(&path).await.map_err(|e| {
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    ApiError::internal(format!("创建临时文件失败: {e}"))
                })?;
                let mut size: u64 = 0;
                while let Some(chunk) = field.chunk().await.map_err(|e| {
                    tracing::warn!("上传文件 {filename} 读取失败: {e}");
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    ApiError::bad_request(format!("文件 {filename} 上传中断: {e}"))
                })? {
                    file.write_all(&chunk).await.map_err(|e| {
                        let _ = std::fs::remove_dir_all(&temp_dir);
                        ApiError::internal(format!("写入临时文件失败: {e}"))
                    })?;
                    size += chunk.len() as u64;
                }
                let _ = file.flush().await;
                drop(file);
                total_bytes += size;
                paths.push(path);
            }
            _ => {
                let _ = field.bytes().await;
            }
        }
    }

    let parsed_account = account_id.ok_or_else(|| {
        let _ = std::fs::remove_dir_all(&temp_dir);
        ApiError::bad_request("缺少 account_id")
    })?;
    let parsed_folder = folder_id.ok_or_else(|| {
        let _ = std::fs::remove_dir_all(&temp_dir);
        ApiError::bad_request("缺少 folder_id")
    })?;
    if let Err(err) = validate_target(&state, parsed_account, parsed_folder) {
        let _ = std::fs::remove_dir_all(&temp_dir);
        return Err(err);
    }
    if paths.is_empty() {
        let _ = std::fs::remove_dir_all(&temp_dir);
        return Err(ApiError::bad_request("没有收到 .eml 文件"));
    }

    tracing::info!(
        "收到上传导入：{} 个 .eml（{:.1} MB），账户 {parsed_account} / 文件夹 {parsed_folder}",
        paths.len(),
        total_bytes as f64 / 1048576.0
    );

    let task_id = tasks::create(&state, "import_upload");
    let state_bg = Arc::clone(&state);
    let task_bg = task_id.clone();
    tokio::task::spawn_blocking(move || {
        tasks::update(&state_bg, &task_bg, |t| {
            t.status = "running".to_string();
            t.total = paths.len() as i64;
        });
        let result = crate::import::import_paths(
            &state_bg,
            parsed_account,
            parsed_folder,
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
        if let Ok(report) = &result {
            tracing::info!(
                "上传导入完成：成功 {} / 跳过 {} / 失败 {}",
                report.success,
                report.skipped,
                report.failed
            );
        } else if let Err(err) = &result {
            tracing::warn!("上传导入失败: {err:#}");
        }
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
        let _ = std::fs::remove_dir_all(&temp_dir);
    });

    let task =
        tasks::get(&state, &task_id).ok_or_else(|| ApiError::internal("任务创建失败"))?;
    Ok(Json(task))
}

/// 上传临时目录：放在数据目录下，启动时会被整体清理。
fn unique_upload_dir(state: &AppState) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    state
        .data_dir
        .join("upload-tmp")
        .join(format!("{}-{stamp}", std::process::id()))
}

/// 临时文件名：序号 + 截断后的原文件名。
///
/// 真实邮件文件名可能非常长（有的邮件客户端拿主题当文件名），直接拼进路径会撞上
/// 单段 255 字节（Linux/overlayfs）或整路径 260 字符（Windows）的限制，报
/// `File name too long (os error 36)`。这里统一截断到 40 个字符以内。
fn temp_file_name(index: usize, original: &str) -> String {
    let base = original.rsplit(['/', '\\']).next().unwrap_or("upload.eml").trim();
    let cleaned: String = base
        .chars()
        .map(|c| if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
            '_'
        } else {
            c
        })
        .collect();
    let limited: String = cleaned.chars().take(40).collect();
    let limited = limited.trim_end_matches('.').trim();
    if limited.is_empty() {
        format!("{index:05}.eml")
    } else {
        format!("{index:05}-{limited}.eml")
    }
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
        if let Ok(report) = &result {
            tracing::info!(
                "上传导入完成：成功 {} / 跳过 {} / 失败 {}",
                report.success,
                report.skipped,
                report.failed
            );
        } else if let Err(err) = &result {
            tracing::warn!("上传导入失败: {err:#}");
        }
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

/// 生成全量备份快照并以流式响应下载（不在内存里缓冲整库）。
pub async fn export_snapshot(State(state): State<SharedState>) -> ApiResult<Response> {
    let state_bg = Arc::clone(&state);
    let path = tokio::task::spawn_blocking(move || -> anyhow::Result<PathBuf> {
        let conn = state_bg.db.lock().unwrap();
        let path = tmp_dir(&state_bg).join(format!("{}.db", unique_name("export")));
        crate::export::export_full(&conn, &path)?;
        Ok(path)
    })
    .await
    .map_err(|e| ApiError::internal(format!("导出线程异常: {e}")))??;

    stream_file(path, "wormail-backup.db", "application/octet-stream").await
}

/// 安全副本信息（没有则为 null）。
pub async fn restore_point(State(state): State<SharedState>) -> ApiResult<Json<serde_json::Value>> {
    Ok(Json(crate::export::snapshot_info(&state.data_dir)))
}

/// 一键撤销：把安全副本换回主库。
pub async fn restore_undo(State(state): State<SharedState>) -> ApiResult<Json<serde_json::Value>> {
    let state_bg = Arc::clone(&state);
    let outcome = tokio::task::spawn_blocking(move || crate::export::undo_restore(&state_bg))
        .await
        .map_err(|e| ApiError::internal(format!("撤销线程异常: {e}")))??;
    Ok(Json(json!({
        "restored": true,
        "password_required": outcome.password_required,
    })))
}

fn unique_name(prefix: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{prefix}-{}-{nanos}", std::process::id())
}

fn tmp_dir(state: &AppState) -> PathBuf {
    let dir = state.data_dir.join("tmp");
    let _ = std::fs::create_dir_all(&dir);
    // 顺手清理 1 小时前的临时文件（流式响应结束后不一定能及时删）
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let cutoff = std::time::SystemTime::now()
            .checked_sub(std::time::Duration::from_secs(3600))
            .unwrap_or(std::time::UNIX_EPOCH);
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata() {
                if let Ok(modified) = meta.modified() {
                    if modified < cutoff {
                        let _ = std::fs::remove_file(entry.path());
                    }
                }
            }
        }
    }
    dir
}

/// 把磁盘文件流式写回浏览器。
async fn stream_file(
    path: PathBuf,
    filename: &str,
    content_type: &str,
) -> ApiResult<Response> {
    use tokio_util::io::ReaderStream;

    let file = tokio::fs::File::open(&path)
        .await
        .map_err(|e| ApiError::internal(format!("打开导出文件失败: {e}")))?;
    let size = file
        .metadata()
        .await
        .map(|m| m.len())
        .map_err(|e| ApiError::internal(format!("读取导出文件大小失败: {e}")))?;
    let stream = ReaderStream::with_capacity(file, 64 * 1024);
    let body = axum::body::Body::from_stream(stream);

    // 传输结束后删掉临时文件（Unix 上即使还在读，删除也不影响已打开的句柄）
    let cleanup = path.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(300)).await;
        let _ = tokio::fs::remove_file(&cleanup).await;
    });

    Ok((
        [
            (header::CONTENT_TYPE, content_type.to_string()),
            (header::CONTENT_LENGTH, size.to_string()),
            (
                header::CONTENT_DISPOSITION,
                crate::api::messages::attachment_disposition(filename),
            ),
        ],
        body,
    )
        .into_response())
}

/// 把某个文件夹（仅本级，不含子文件夹）导出成 zip 压缩包并下载。
pub async fn export_folder_zip(
    State(state): State<SharedState>,
    Path(folder_id): Path<i64>,
) -> ApiResult<Response> {
    let state_bg = Arc::clone(&state);
    let (path, zip_name) = tokio::task::spawn_blocking(move || -> anyhow::Result<(PathBuf, String)> {
        let conn = state_bg.db.lock().unwrap();
        let path = tmp_dir(&state_bg).join(format!("{}.zip", unique_name("folder")));
        let (name, _count) = crate::export::export_folder_zip(&conn, folder_id, &path)?;
        Ok((path, name))
    })
    .await
    .map_err(|e| ApiError::internal(format!("导出线程异常: {e}")))??;

    stream_file(path, &zip_name, "application/zip").await
}

/// 上传备份文件，返回内容摘要（用于恢复前预览），并把文件暂存到服务端。
pub async fn backup_inspect(
    State(state): State<SharedState>,
    mut multipart: Multipart,
) -> ApiResult<Json<serde_json::Value>> {
    let dir = state.data_dir.join("backup-tmp");
    std::fs::create_dir_all(&dir)
        .map_err(|e| ApiError::internal(format!("创建临时目录失败: {e}")))?;
    let token = format!("{}.db", unique_name("backup"));
    let path = dir.join(&token);

    let mut file_name = String::from("backup.db");
    let mut got_file = false;
    let mut file = tokio::fs::File::create(&path)
        .await
        .map_err(|e| ApiError::internal(format!("创建临时文件失败: {e}")))?;

    // 边收边写盘，避免把整个备份读进内存
    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("上传内容解析失败: {e}")))?
    {
        if field.name() != Some("file") {
            while field
                .chunk()
                .await
                .map_err(|e| ApiError::bad_request(format!("读取上传内容失败: {e}")))?
                .is_some()
            {}
            continue;
        }
        got_file = true;
        file_name = field.file_name().unwrap_or("backup.db").to_string();
        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|e| ApiError::bad_request(format!("读取备份文件失败: {e}")))?
        {
            use tokio::io::AsyncWriteExt;
            file.write_all(&chunk)
                .await
                .map_err(|e| ApiError::internal(format!("写入备份失败: {e}")))?;
        }
    }
    {
        use tokio::io::AsyncWriteExt;
        file.flush()
            .await
            .map_err(|e| ApiError::internal(format!("写入备份失败: {e}")))?;
    }
    drop(file);

    if !got_file {
        let _ = std::fs::remove_file(&path);
        return Err(ApiError::bad_request("没有收到备份文件"));
    }

    let result = tokio::task::spawn_blocking({
        let path = path.clone();
        move || crate::export::summarize_backup(&path)
    })
    .await
    .map_err(|e| ApiError::internal(format!("备份解析线程异常: {e}")))?;

    match result {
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
    /// 备份里一个账户都没有时，必须显式允许才会清空当前数据
    #[serde(default)]
    pub allow_empty: bool,
}

/// 使用已上传（inspected）的备份执行全量替换恢复。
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

    let path = state.data_dir.join("backup-tmp").join(token);
    if !path.exists() {
        return Err(ApiError::not_found("备份已过期，请重新选择文件"));
    }

    // 拦截“空库覆盖”：备份里没有账户时默认拒绝
    let account_count = {
        let path = path.clone();
        tokio::task::spawn_blocking(move || crate::export::backup_account_count(&path))
            .await
            .map_err(|e| ApiError::internal(format!("备份检查线程异常: {e}")))?
            .map_err(|e| ApiError::bad_request(format!("无法读取备份账户信息: {e}")))? 
    };
    if account_count == 0 && !req.allow_empty {
        return Err(ApiError::bad_request(
            "备份里没有任何账户，已拒绝覆盖（这会把当前数据清空）。如果确实要恢复成空库，请在预览里确认。",
        ));
    }

    let state_bg = Arc::clone(&state);
    let path_bg = path.clone();
    let result = tokio::task::spawn_blocking(move || -> anyhow::Result<crate::export::RestoreOutcome> {
        crate::export::restore_replace(&state_bg, &path_bg)
    })
    .await
    .map_err(|e| ApiError::internal(format!("恢复线程异常: {e}")))?;
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{}", path.display(), suffix));
    }

    let outcome = result?;
    Ok(Json(json!({
        "restored": true,
        "password_required": outcome.password_required,
        "snapshot_path": outcome.snapshot_path,
    })))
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
