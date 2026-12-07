//! POP3 收信：native-tls 上的最小 POP3 客户端。
//!
//! 提速策略：
//! - 用 `UIDL` 跳过已收取过的邮件（`pop3_seen` 表），第二次同步几乎秒回
//! - 按邮件编号倒序，**先收最新的邮件**
//! - 多连接并行下载（默认 3 条连接）
//! - 老版本升级后的首次同步：若服务器邮件编号与本地完全一致，直接标记为已收，不重复下载

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use native_tls::TlsConnector;

use crate::db::queries;
use crate::mail::parser::parse_eml;
use crate::models::{addrs_to_json, NewMessage};
use crate::AppState;

/// 并发下载连接数（QQ/163 一般允许 3~5 个）
const PARALLEL_CONNECTIONS: usize = 3;

#[derive(Debug, Clone, serde::Serialize)]
pub struct SyncReport {
    pub fetched: i64,
    pub inserted: i64,
    pub skipped: i64,
    pub failed: i64,
    pub errors: Vec<String>,
}

enum Stream {
    Tls(Box<native_tls::TlsStream<TcpStream>>),
    Plain(TcpStream),
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Stream::Tls(stream) => stream.read(buf),
            Stream::Plain(stream) => stream.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Stream::Tls(stream) => stream.write(buf),
            Stream::Plain(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Stream::Tls(stream) => stream.flush(),
            Stream::Plain(stream) => stream.flush(),
        }
    }
}

#[derive(Debug, Clone)]
struct ConnectionConfig {
    host: String,
    port: u16,
    ssl: bool,
    username: String,
    password: String,
}

struct Pop3 {
    reader: BufReader<Stream>,
}

impl Pop3 {
    fn connect(host: &str, port: u16, ssl: bool) -> Result<Self> {
        let tcp = TcpStream::connect((host, port))
            .with_context(|| format!("连接 {host}:{port} 失败"))?;
        tcp.set_read_timeout(Some(Duration::from_secs(60)))?;
        tcp.set_write_timeout(Some(Duration::from_secs(30)))?;

        let stream = if ssl {
            let connector = TlsConnector::builder()
                .build()
                .map_err(|e| anyhow!("初始化 TLS 失败: {e}"))?;
            Stream::Tls(Box::new(
                connector
                    .connect(host, tcp)
                    .map_err(|e| anyhow!("TLS 握手失败: {e}"))?,
            ))
        } else {
            Stream::Plain(tcp)
        };

        let mut client = Self {
            reader: BufReader::new(stream),
        };
        client.expect_ok("连接问候")?;
        Ok(client)
    }

    fn open(config: &ConnectionConfig) -> Result<Self> {
        let mut client = Self::connect(&config.host, config.port, config.ssl)?;
        client.command_ok(&format!("USER {}", config.username))?;
        client.command_ok(&format!("PASS {}", config.password))?;
        Ok(client)
    }

    fn send_line(&mut self, line: &str) -> Result<()> {
        let stream = self.reader.get_mut();
        stream.write_all(line.as_bytes())?;
        stream.write_all(b"\r\n")?;
        stream.flush()?;
        Ok(())
    }

    fn read_line(&mut self) -> Result<String> {
        let mut buf = Vec::new();
        let n = self.reader.read_until(b'\n', &mut buf)?;
        if n == 0 {
            bail!("POP3 连接被服务器关闭");
        }
        Ok(String::from_utf8_lossy(&buf)
            .trim_end_matches(['\r', '\n'])
            .to_string())
    }

    fn expect_ok(&mut self, what: &str) -> Result<String> {
        let line = self.read_line()?;
        if line.starts_with("+OK") {
            Ok(line)
        } else {
            bail!("POP3 {what} 失败: {line}")
        }
    }

    fn command_ok(&mut self, command: &str) -> Result<String> {
        self.send_line(command)?;
        self.expect_ok(command)
    }

    fn command_multiline(&mut self, command: &str) -> Result<Vec<String>> {
        self.send_line(command)?;
        self.expect_ok(command)?;
        let mut lines = Vec::new();
        loop {
            let line = self.read_line()?;
            if line == "." {
                break;
            }
            if let Some(rest) = line.strip_prefix("..") {
                lines.push(format!(".{rest}"));
            } else {
                lines.push(line);
            }
        }
        Ok(lines)
    }

    fn uidl(&mut self) -> Result<Vec<(i64, String)>> {
        let lines = self.command_multiline("UIDL")?;
        Ok(parse_uidl_lines(&lines))
    }

    fn retr(&mut self, number: i64) -> Result<Vec<u8>> {
        let lines = self.command_multiline(&format!("RETR {number}"))?;
        Ok(lines.join("\r\n").into_bytes())
    }

    fn stat_count(&mut self) -> Result<i64> {
        let line = self.command_ok("STAT")?;
        line.split_whitespace()
            .nth(1)
            .and_then(|v| v.parse::<i64>().ok())
            .ok_or_else(|| anyhow!("无法解析 STAT 响应: {line}"))
    }

    fn quit(&mut self) {
        let _ = self.command_ok("QUIT");
    }
}

fn parse_uidl_lines(lines: &[String]) -> Vec<(i64, String)> {
    lines
        .iter()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let number = parts.next()?.parse::<i64>().ok()?;
            let uid = parts.next()?.to_string();
            Some((number, uid))
        })
        .collect()
}

fn account_credentials(
    state: &AppState,
    account_id: i64,
) -> Result<(crate::models::Account, String)> {
    let (account, password_enc) = {
        let conn = state.db.lock().unwrap();
        let account = queries::get_account(&conn, account_id)?
            .ok_or_else(|| anyhow!("账户 {account_id} 不存在"))?;
        let enc = queries::get_password_enc(&conn, account_id)?;
        (account, enc)
    };
    let password = match password_enc {
        Some(enc) => state.crypto.decrypt(&enc)?,
        None => bail!("该账户没有保存密码"),
    };
    Ok((account, password))
}

fn insert_one(
    state: &AppState,
    account_id: i64,
    inbox: i64,
    now: i64,
    raw: &[u8],
    uid: &str,
    report: &mut SyncReport,
) -> Result<()> {
    match parse_eml(raw) {
        Ok(parsed) => {
            let conn = state.db.lock().unwrap();
            if queries::exists_message(&conn, account_id, &parsed.dedupe_key)? {
                // 已存在也补一条 UIDL 映射，方便日后删除时能清掉
                let _ = queries::pop3_record_uid(&conn, account_id, uid, &parsed.dedupe_key);
                report.skipped += 1;
                return Ok(());
            }
            let message = NewMessage {
                account_id,
                folder_id: inbox,
                message_id: Some(parsed.dedupe_key.clone()),
                uid: None,
                subject: parsed.subject.clone(),
                from_addr: parsed.from_addr.clone(),
                from_name: parsed.from_name.clone(),
                to_addrs: addrs_to_json(&parsed.to_addrs),
                cc_addrs: addrs_to_json(&parsed.cc_addrs),
                bcc_addrs: addrs_to_json(&parsed.bcc_addrs),
                // 没有 Date/Received 时保持 NULL，不要伪造成"现在"
                date_sent: parsed.date_sent,
                date_received: Some(now),
                body_text: parsed.body_text.clone(),
                body_html: parsed.body_html.clone(),
                raw_content: parsed.raw.clone(),
                size_bytes: parsed.raw.len() as i64,
                has_attachments: parsed.has_attachments,
                is_read: false,
                is_starred: false,
                is_draft: false,
                source: "pop3".to_string(),
            };
            match queries::insert_message(&conn, &message) {
                Ok(message_id) => {
                    for att in &parsed.attachments {
                        let _ = queries::insert_attachment(
                            &conn,
                            message_id,
                            att.filename.as_deref(),
                            att.content_type.as_deref(),
                            Some(att.size_bytes),
                            att.content_id.as_deref(),
                            att.part_index,
                        );
                    }
                    report.inserted += 1;
                    let _ = queries::pop3_record_uid(&conn, account_id, uid, &parsed.dedupe_key);
                }
                Err(err) => {
                    report.failed += 1;
                    report.errors.push(format!("写入失败: {err}"));
                }
            }
            Ok(())
        }
        Err(err) => {
            report.failed += 1;
            report.errors.push(format!("解析失败: {err}"));
            Ok(())
        }
    }
}

/// 拉取账户收件箱所有邮件并写入本地（按 UIDL / message-id 去重）。
pub fn sync_account(state: &AppState, account_id: i64) -> Result<SyncReport> {
    sync_account_with_progress(state, account_id, |_, _| {})
}

/// 带进度的收取：`on_progress(已处理, 总数)`；总数只统计"需要下载的新邮件"。
pub fn sync_account_with_progress(
    state: &AppState,
    account_id: i64,
    mut on_progress: impl FnMut(i64, i64),
) -> Result<SyncReport> {
    let (account, password) = account_credentials(state, account_id)?;
    if account.protocol != "pop3" {
        bail!(
            "该账户协议是 {}，POP3 收取仅适用于 pop3 账户",
            account.protocol
        );
    }
    let host = account
        .incoming_host
        .as_deref()
        .filter(|h| !h.trim().is_empty())
        .ok_or_else(|| anyhow!("账户未配置收件服务器"))?;
    let port = account.incoming_port.unwrap_or(995) as u16;
    let username = account
        .username
        .clone()
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| account.email_address.clone());

    let config = ConnectionConfig {
        host: host.to_string(),
        port,
        ssl: account.incoming_ssl,
        username,
        password: password.clone(),
    };

    // 目标文件夹：收件箱
    let inbox = {
        let conn = state.db.lock().unwrap();
        let folders = queries::list_folders(&conn, account_id)?;
        match folders.into_iter().find(|f| f.kind == "inbox") {
            Some(folder) => folder.id,
            None => queries::create_folder(&conn, account_id, "收件箱", "inbox", None, None)?,
        }
    };

    // 1) UIDL：拿到全部邮件编号 + 唯一标识
    let (entries, seen, existing_numbers) = {
        let mut client = Pop3::open(&config)?;
        let entries = client.uidl()?;
        client.quit();

        let conn = state.db.lock().unwrap();
        (
            entries,
            queries::pop3_seen_uids(&conn, account_id)?,
            queries::pop3_existing_numbers(&conn, account_id)?,
        )
    };

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let mut report = SyncReport {
        fetched: 0,
        inserted: 0,
        skipped: 0,
        failed: 0,
        errors: Vec::new(),
    };

    // 2) 老版本升级后的第一次：如果服务器编号与本地完全一致，直接全部标记为已收，
    //    避免把整箱邮件重新下一遍。
    if seen.is_empty() && !existing_numbers.is_empty() {
        let existing: HashSet<i64> = existing_numbers.iter().copied().collect();
        let same_mailbox = existing.len() == entries.len()
            && entries.iter().all(|(number, _)| existing.contains(number));
        if same_mailbox {
            let conn = state.db.lock().unwrap();
            for (_, uid) in &entries {
                queries::mark_pop3_seen(&conn, account_id, uid)?;
            }
            report.skipped = entries.len() as i64;
            queries::recalc_folder_counts(&conn, inbox)?;
            on_progress(entries.len() as i64, entries.len() as i64);
            return Ok(report);
        }
    }

    // 3) 只下载没见过的 UIDL；编号倒序 = 最新的邮件优先
    let entries_len = entries.len();
    let mut pending: Vec<(i64, String)> = entries
        .into_iter()
        .filter(|(_, uid)| !seen.contains(uid))
        .collect();
    pending.sort_by_key(|(number, _)| std::cmp::Reverse(*number));

    let total = pending.len() as i64;
    // 之前已经收过的（按 UIDL 跳过，不再下载）
    report.skipped = (entries_len as i64 - total).max(0);
    on_progress(0, total);

    if pending.is_empty() {
        let conn = state.db.lock().unwrap();
        queries::recalc_folder_counts(&conn, inbox)?;
        return Ok(report);
    }

    // 4) 多连接并行下载（结果按到达顺序处理，进度更平滑）
    let workers = PARALLEL_CONNECTIONS.min(pending.len()).max(1);
    let chunk_size = pending.len().div_ceil(workers);
    let (tx, rx) = mpsc::channel::<(i64, String, Result<Vec<u8>>)>();
    let mut handles = Vec::new();

    for chunk in pending.chunks(chunk_size) {
        let items: Vec<(i64, String)> = chunk.to_vec();
        let config = config.clone();
        let tx = tx.clone();
        handles.push(thread::spawn(move || {
            match Pop3::open(&config) {
                Ok(mut client) => {
                    for (number, uid) in items {
                        let result = client.retr(number);
                        if tx.send((number, uid, result)).is_err() {
                            break;
                        }
                    }
                    client.quit();
                }
                Err(err) => {
                    let message = format!("{err:#}");
                    for (number, uid) in items {
                        let _ = tx.send((number, uid, Err(anyhow!("{message}"))));
                    }
                }
            }
        }));
    }
    drop(tx);

    let mut processed = 0i64;
    while processed < total {
        let (number, uid, result) = match rx.recv() {
            Ok(value) => value,
            Err(_) => break,
        };
        processed += 1;

        match result {
            Ok(raw) => {
                if let Err(err) =
                    insert_one(state, account_id, inbox, now, &raw, &uid, &mut report)
                {
                    report.failed += 1;
                    report.errors.push(format!("第 {number} 封: {err:#}"));
                }
                let conn = state.db.lock().unwrap();
                let _ = queries::mark_pop3_seen(&conn, account_id, &uid);
            }
            Err(err) => {
                report.failed += 1;
                report.errors.push(format!("第 {number} 封下载失败: {err:#}"));
            }
        }
        on_progress(processed, total);
    }

    for handle in handles {
        let _ = handle.join();
    }

    {
        let conn = state.db.lock().unwrap();
        queries::recalc_folder_counts(&conn, inbox)?;
    }
    Ok(report)
}

/// 仅测试连接与登录，返回邮件数量。
pub fn test_connection(
    host: &str,
    port: u16,
    ssl: bool,
    username: &str,
    password: &str,
) -> Result<String> {
    let mut client = Pop3::connect(host, port, ssl)?;
    client.command_ok(&format!("USER {username}"))?;
    client.command_ok(&format!("PASS {password}"))?;
    let count = client.stat_count()?;
    client.quit();
    Ok(format!("POP3 连接与登录正常，收件箱 {count} 封"))
}

/// 修复历史数据：把"缺失 Date 头、被写成当前时间"的 POP3 邮件按 Received 头纠正。
pub fn repair_missing_dates(conn: &rusqlite::Connection) -> Result<usize> {
    let rows: Vec<(i64, Vec<u8>)> = {
        let mut stmt = conn.prepare(
            "SELECT id, raw_content FROM messages
             WHERE source = 'pop3' AND date_sent IS NOT NULL
               AND date_sent > CAST(strftime('%s','now') AS INTEGER) - 172800",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    let mut fixed = 0usize;
    for (id, raw) in rows {
        if let Ok(parsed) = parse_eml(&raw) {
            match parsed.date_sent {
                Some(date) => {
                    let changed = conn.execute(
                        "UPDATE messages SET date_sent = ?2 WHERE id = ?1 AND date_sent <> ?2",
                        rusqlite::params![id, date],
                    )?;
                    if changed > 0 {
                        fixed += 1;
                    }
                }
                None => {
                    let changed = conn.execute(
                        "UPDATE messages SET date_sent = NULL
                         WHERE id = ?1 AND date_sent IS NOT NULL AND date_sent = date_received",
                        rusqlite::params![id],
                    )?;
                    if changed > 0 {
                        fixed += 1;
                    }
                }
            }
        }
    }
    Ok(fixed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_uidl_lines() {
        let lines = vec![
            "1 QSDFJ23LKJ".to_string(),
            "2 ASD9F8S7D".to_string(),
            "garbage".to_string(),
        ];
        let parsed = parse_uidl_lines(&lines);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0], (1, "QSDFJ23LKJ".to_string()));
        assert_eq!(parsed[1], (2, "ASD9F8S7D".to_string()));
    }
}
