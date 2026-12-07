//! 导入流程编排：解析 → 去重 → 每 50 封一个事务写入。
//!
//! 支持两种来源：
//! - 服务端本地路径（`import_paths`，用于 API/CLI 场景）
//! - 浏览器上传的字节（`import_uploads`，前端文件选择器）

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

use crate::db::queries;
use crate::mail::parser::{parse_eml, ParsedMail};
use crate::models::{addrs_to_json, NewMessage};
use crate::AppState;

#[derive(Debug, Default, Clone)]
pub struct ImportReport {
    pub total: i64,
    pub success: i64,
    pub skipped: i64,
    pub failed: i64,
    pub errors: Vec<String>,
}

/// 收集待导入的 .eml 文件：单个文件或目录（可选递归）。
pub fn collect_eml_files(path: &Path, recursive: bool) -> Result<Vec<PathBuf>> {
    let meta = fs::metadata(path).with_context(|| format!("无法访问 {}", path.display()))?;
    let mut out = Vec::new();
    if meta.is_file() {
        out.push(path.to_path_buf());
        return Ok(out);
    }
    if !meta.is_dir() {
        bail!("{} 既不是文件也不是目录", path.display());
    }
    collect_dir(path, recursive, &mut out)?;
    out.sort();
    Ok(out)
}

fn collect_dir(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("读取目录 {} 失败", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            if recursive {
                collect_dir(&path, recursive, out)?;
            }
        } else if file_type.is_file() && is_eml_path(&path) {
            out.push(path);
        }
    }
    Ok(())
}

pub fn is_eml_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".eml") || lower.ends_with(".mail")
}

fn is_eml_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(is_eml_name)
        .unwrap_or(false)
}

fn to_new_message(account_id: i64, folder_id: i64, parsed: &ParsedMail) -> NewMessage {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    NewMessage {
        account_id,
        folder_id,
        // 用去重键占位 message_id，保证 UNIQUE(account_id, message_id) 生效
        message_id: Some(parsed.dedupe_key.clone()),
        uid: None,
        subject: parsed.subject.clone(),
        from_addr: parsed.from_addr.clone(),
        from_name: parsed.from_name.clone(),
        to_addrs: addrs_to_json(&parsed.to_addrs),
        cc_addrs: addrs_to_json(&parsed.cc_addrs),
        bcc_addrs: addrs_to_json(&parsed.bcc_addrs),
        date_sent: parsed.date_sent.or(Some(now)),
        date_received: Some(now),
        body_text: parsed.body_text.clone(),
        body_html: parsed.body_html.clone(),
        raw_content: parsed.raw.clone(),
        size_bytes: parsed.raw.len() as i64,
        has_attachments: parsed.has_attachments,
        is_read: false,
        is_starred: false,
        is_draft: false,
        source: "local_import".to_string(),
    }
}

fn flush_batch(
    state: &AppState,
    batch: &mut Vec<(NewMessage, ParsedMail)>,
    report: &mut ImportReport,
) -> Result<()> {
    if batch.is_empty() {
        return Ok(());
    }
    let conn = state.db.lock().unwrap();
    let tx = conn.unchecked_transaction()?;
    for (message, parsed) in batch.iter() {
        match queries::insert_message(&tx, message) {
            Ok(message_id) => {
                for att in &parsed.attachments {
                    queries::insert_attachment(
                        &tx,
                        message_id,
                        att.filename.as_deref(),
                        att.content_type.as_deref(),
                        Some(att.size_bytes),
                        att.content_id.as_deref(),
                        att.part_index,
                    )?;
                }
                report.success += 1;
            }
            Err(err) => {
                report.failed += 1;
                report.errors.push(format!(
                    "写入「{}」失败: {err}",
                    message.subject.clone().unwrap_or_default()
                ));
            }
        }
    }
    tx.commit()?;
    batch.clear();
    Ok(())
}

/// 通用导入：`sources` 为 (显示名, 读取结果)。
///
/// 去重规则：同一账户下 message_id（含无 Message-ID 时的 SHA-256 键）唯一；
/// 同时还对本次批次内重复的文件去重。
pub fn import_sources(
    state: &AppState,
    account_id: i64,
    folder_id: i64,
    sources: Vec<(String, Result<Vec<u8>>)>,
    mut progress: impl FnMut(&ImportReport),
) -> Result<ImportReport> {
    {
        let conn = state.db.lock().unwrap();
        let folder = queries::require_folder(&conn, folder_id)?;
        if folder.account_id != account_id {
            bail!("文件夹 {} 不属于账户 {}", folder_id, account_id);
        }
    }

    let mut report = ImportReport {
        total: sources.len() as i64,
        ..Default::default()
    };
    let mut batch: Vec<(NewMessage, ParsedMail)> = Vec::new();
    // 同一批次内的重复文件也要去重（exists_message 只查已入库的数据）
    let mut seen_keys: HashSet<String> = HashSet::new();

    for (label, bytes) in sources {
        match bytes {
            Ok(bytes) => match parse_eml(&bytes) {
                Ok(parsed) => {
                    let duplicated = {
                        let conn = state.db.lock().unwrap();
                        queries::exists_message(&conn, account_id, &parsed.dedupe_key)?
                    };
                    let newly_seen = seen_keys.insert(parsed.dedupe_key.clone());
                    if duplicated || !newly_seen {
                        report.skipped += 1;
                    } else {
                        batch.push((to_new_message(account_id, folder_id, &parsed), parsed));
                    }
                }
                Err(err) => {
                    report.failed += 1;
                    report.errors.push(format!("{label}: {err}"));
                }
            },
            Err(err) => {
                report.failed += 1;
                report.errors.push(format!("{label}: 读取失败 ({err})"));
            }
        }

        if batch.len() >= 50 {
            flush_batch(state, &mut batch, &mut report)?;
        }
        progress(&report);
    }

    flush_batch(state, &mut batch, &mut report)?;
    {
        let conn = state.db.lock().unwrap();
        queries::recalc_folder_counts(&conn, folder_id)?;
    }
    Ok(report)
}

/// 从服务端本地路径导入。
pub fn import_paths(
    state: &AppState,
    account_id: i64,
    folder_id: i64,
    paths: &[PathBuf],
    progress: impl FnMut(&ImportReport),
) -> Result<ImportReport> {
    let sources = paths
        .iter()
        .map(|p| {
            (
                p.display().to_string(),
                fs::read(p).map_err(|e| anyhow::anyhow!(e)),
            )
        })
        .collect();
    import_sources(state, account_id, folder_id, sources, progress)
}

/// 从浏览器上传的字节导入（文件名仅用于错误信息）。
pub fn import_uploads(
    state: &AppState,
    account_id: i64,
    folder_id: i64,
    files: Vec<(String, Vec<u8>)>,
    progress: impl FnMut(&ImportReport),
) -> Result<ImportReport> {
    let sources = files.into_iter().map(|(name, bytes)| (name, Ok(bytes))).collect();
    import_sources(state, account_id, folder_id, sources, progress)
}
