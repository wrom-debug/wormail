//! IMAP 同步（自带精简客户端）。
//!
//! 为什么不用现成库：`imap` 2.x 对 139 等服务器返回的响应（UID SEARCH / 中文文件夹名
//! 的 modified-UTF7）解析不兼容，会 panic 或报 "Unable to parse status response"。
//! 这里只实现同步必需的 5 条命令，解析宽松，遇到未知响应直接忽略：
//!   LOGIN / LIST / SELECT / UID SEARCH / UID FETCH / LOGOUT
//!
//! 特性：
//! - 每个文件夹独立连接，互不影响
//! - `sync_state.last_uid` + `uid_validity` 增量；uid_validity 变化时清空重同步
//! - 新邮件按 UID 升序拉取，本地列表按时间倒序展示
//! - 保留服务器 \Seen / \Flagged 状态

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use base64::Engine as _;
use native_tls::TlsConnector;

use crate::db::queries;
use crate::mail::parser::parse_eml;
use crate::models::{addrs_to_json, NewMessage};
use crate::AppState;

#[derive(Debug, Clone, serde::Serialize)]
pub struct ImapSyncReport {
    pub folders: i64,
    pub fetched: i64,
    pub inserted: i64,
    pub skipped: i64,
    pub failed: i64,
    pub errors: Vec<String>,
}

/// 根据服务器文件夹名推断本地类型（兼容 QQ/163/139 中文文件夹名）。
pub fn folder_kind(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    let leaf = lower
        .rsplit(['/', '.', '\\'])
        .next()
        .unwrap_or(&lower)
        .to_string();

    if leaf == "inbox" || leaf.contains("收件箱") {
        "inbox"
    } else if leaf.contains("sent") || leaf.contains("已发送") || leaf.contains("发件箱") {
        "sent"
    } else if leaf.contains("draft") || leaf.contains("草稿") {
        "drafts"
    } else if leaf.contains("trash")
        || leaf.contains("deleted")
        || leaf.contains("已删除")
        || leaf.contains("废件")
    {
        "trash"
    } else if leaf.contains("junk") || leaf.contains("spam") || leaf.contains("垃圾") {
        "junk"
    } else {
        "custom"
    }
}

/// 解码 IMAP modified UTF-7（仅用于显示名，remote_path 保留原始编码）。
pub fn decode_mutf7(input: &str) -> String {
    let mut out = String::new();
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '&' {
            out.push(c);
            continue;
        }
        let mut encoded = String::new();
        let mut terminated = false;
        while let Some(&next) = chars.peek() {
            if next == '-' {
                chars.next();
                terminated = true;
                break;
            }
            encoded.push(next);
            chars.next();
        }
        if encoded.is_empty() {
            out.push('&');
            continue;
        }
        if !terminated {
            out.push('&');
            out.push_str(&encoded);
            break;
        }
        let b64 = encoded.replace(',', "/");
        let pad = (4 - b64.len() % 4) % 4;
        let padded = format!("{}{}", b64, "=".repeat(pad));
        match base64::engine::general_purpose::STANDARD.decode(padded) {
            Ok(bytes) => {
                let units: Vec<u16> = bytes
                    .chunks_exact(2)
                    .map(|chunk| u16::from_be_bytes([chunk[0], chunk[1]]))
                    .collect();
                out.push_str(&String::from_utf16_lossy(&units));
            }
            Err(_) => {
                out.push('&');
                out.push_str(&encoded);
                out.push('-');
            }
        }
    }
    out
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

struct ResponseLine {
    text: String,
    literal: Option<Vec<u8>>,
}

struct CommandResult {
    untagged: Vec<ResponseLine>,
    status: String,
}

struct Imap {
    reader: BufReader<Stream>,
    tag: u32,
}

fn quote(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

fn trailing_literal_size(text: &str) -> Option<usize> {
    if !text.ends_with('}') {
        return None;
    }
    let start = text.rfind('{')?;
    text[start + 1..text.len() - 1].parse::<usize>().ok()
}

/// 解析一行里的最后一个引号字符串（LIST 的文件夹名）。
fn last_quoted(text: &str) -> Option<String> {
    let mut result = None;
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in text.chars() {
        if in_quotes {
            if escaped {
                current.push(ch);
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                result = Some(std::mem::take(&mut current));
                in_quotes = false;
            } else {
                current.push(ch);
            }
        } else if ch == '"' {
            in_quotes = true;
        }
    }
    result
}

impl Imap {
    fn connect(config: &ConnectionConfig) -> Result<Self> {
        let tcp = TcpStream::connect((config.host.as_str(), config.port))
            .map_err(|e| anyhow!("连接 {}:{} 失败: {e}", config.host, config.port))?;
        tcp.set_read_timeout(Some(Duration::from_secs(60)))?;
        tcp.set_write_timeout(Some(Duration::from_secs(30)))?;

        if !config.ssl {
            bail!("IMAP 需要 SSL/TLS，请在账户设置里勾选 SSL（常用端口 993）");
        }
        let tls = TlsConnector::builder()
            .build()
            .map_err(|e| anyhow!("初始化 TLS 失败: {e}"))?;
        let stream = tls
            .connect(&config.host, tcp)
            .map_err(|e| anyhow!("TLS 握手失败: {e}"))?;

        let mut client = Self {
            reader: BufReader::new(Stream::Tls(Box::new(stream))),
            tag: 0,
        };
        let greeting = client.read_line()?;
        if !greeting.starts_with("* OK") && !greeting.starts_with("* PREAUTH") {
            bail!("IMAP 服务器拒绝连接: {greeting}");
        }
        Ok(client)
    }

    fn connect_and_login(config: &ConnectionConfig) -> Result<Self> {
        let mut client = Self::connect(config)?;
        let result = client.command(&format!(
            "LOGIN {} {}",
            quote(&config.username),
            quote(&config.password)
        ))?;
        if !result.status.contains(" OK") {
            bail!("IMAP 登录失败: {}", result.status);
        }

        // 139 / 163 / 126 等要求客户端先发送 ID，否则后续 SELECT 会返回
        // "NO SELECT Unsafe Login"。不支持的服务器返回 BAD，忽略即可。
        let id_status = client.command(
            "ID (\"name\" \"wormail\" \"version\" \"0.1\" \"vendor\" \"wormail\")",
        )?;
        if !id_status.status.contains(" OK") {
            tracing::debug!("IMAP 服务器不支持 ID 命令: {}", id_status.status);
        }
        Ok(client)
    }

    fn read_line(&mut self) -> Result<String> {
        let mut buf = Vec::new();
        let n = self.reader.read_until(b'\n', &mut buf)?;
        if n == 0 {
            bail!("IMAP 连接被服务器关闭");
        }
        Ok(String::from_utf8_lossy(&buf)
            .trim_end_matches(['\r', '\n'])
            .to_string())
    }

    fn send_line(&mut self, line: &str) -> Result<()> {
        let stream = self.reader.get_mut();
        stream.write_all(line.as_bytes())?;
        stream.write_all(b"\r\n")?;
        stream.flush()?;
        Ok(())
    }

    fn command(&mut self, command: &str) -> Result<CommandResult> {
        self.tag += 1;
        let tag = format!("a{}", self.tag);
        self.send_line(&format!("{tag} {command}"))?;

        let mut untagged: Vec<ResponseLine> = Vec::new();
        loop {
            let mut text = self.read_line()?;
            let mut literal = None;

            if let Some(size) = trailing_literal_size(&text) {
                let mut payload = vec![0u8; size];
                self.reader.read_exact(&mut payload)?;
                let rest = self.read_line()?;
                text.push_str(&rest);
                literal = Some(payload);
            }

            if text.starts_with(&format!("{tag} ")) {
                return Ok(CommandResult {
                    untagged,
                    status: text,
                });
            }
            if text.starts_with("* BYE") {
                return Ok(CommandResult {
                    untagged,
                    status: text,
                });
            }
            untagged.push(ResponseLine { text, literal });
            if untagged.len() > 500_000 {
                bail!("IMAP 响应异常过长，已中止");
            }
        }
    }

    fn logout(&mut self) {
        self.tag += 1;
        let tag = format!("a{}", self.tag);
        let _ = self.send_line(&format!("{tag} LOGOUT"));
        // 读掉响应，忽略错误
        for _ in 0..16 {
            if self.read_line().is_err() {
                break;
            }
        }
    }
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

fn connection_config(account: &crate::models::Account, password: &str) -> Result<ConnectionConfig> {
    Ok(ConnectionConfig {
        host: account
            .incoming_host
            .clone()
            .filter(|h| !h.trim().is_empty())
            .ok_or_else(|| anyhow!("账户未配置收件服务器"))?,
        port: account.incoming_port.unwrap_or(993) as u16,
        ssl: account.incoming_ssl,
        username: account
            .username
            .clone()
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| account.email_address.clone()),
        password: password.to_string(),
    })
}

struct ProgressSink<'a> {
    processed: i64,
    total: i64,
    callback: &'a mut dyn FnMut(i64, i64),
}

impl ProgressSink<'_> {
    fn emit(&mut self) {
        (self.callback)(self.processed, self.total);
    }

    fn add_total(&mut self, count: i64) {
        self.total += count;
        self.emit();
    }

    fn tick(&mut self) {
        self.processed += 1;
        self.emit();
    }
}

/// 同步单个文件夹（独立连接）。
fn sync_one_folder(
    state: &AppState,
    account_id: i64,
    config: &ConnectionConfig,
    remote: &str,
    report: &mut ImapSyncReport,
    progress: &mut ProgressSink<'_>,
) -> Result<()> {
    let display_name = decode_mutf7(remote);
    let kind = folder_kind(&display_name);

    let folder_id = {
        let conn = state.db.lock().unwrap();
        let folders = queries::list_folders(&conn, account_id)?;
        match folders
            .iter()
            .find(|folder| folder.remote_path.as_deref() == Some(remote))
        {
            Some(folder) => folder.id,
            None => {
                // 同类型的默认文件夹（无 remote_path）优先复用，避免出现「收件箱 / INBOX」两份
                let reusable = folders
                    .iter()
                    .find(|folder| folder.kind == kind && folder.remote_path.is_none())
                    .map(|folder| folder.id);
                match reusable {
                    Some(id) => {
                        queries::bind_folder_remote_path(&conn, id, remote)?;
                        id
                    }
                    None => queries::create_folder(
                        &conn,
                        account_id,
                        &display_name,
                        kind,
                        Some(remote),
                        None,
                    )?,
                }
            }
        }
    };
    report.folders += 1;

    let mut session = Imap::connect_and_login(config)?;

    tracing::info!("IMAP 选择文件夹「{display_name}」（{kind}）");
    let selected = session.command(&format!("SELECT {}", quote(remote)))?;
    if !selected.status.contains(" OK") {
        bail!("选择文件夹失败: {}", selected.status);
    }

    let mut uid_validity: Option<u32> = None;
    for line in &selected.untagged {
        let upper = line.text.to_ascii_uppercase();
        if let Some(pos) = upper.find("UIDVALIDITY ") {
            let rest = &line.text[pos + "UIDVALIDITY ".len()..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            uid_validity = digits.parse().ok();
        }
    }

    let (last_uid, stored_validity) = {
        let conn = state.db.lock().unwrap();
        queries::get_sync_state(&conn, account_id, folder_id)?
    };

    if let (Some(current), Some(stored)) = (uid_validity, stored_validity) {
        if current as i64 != stored {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "DELETE FROM messages WHERE folder_id = ?1 AND source = 'imap'",
                [folder_id],
            )?;
            queries::upsert_sync_state(
                &conn,
                account_id,
                folder_id,
                Some(0),
                uid_validity.map(|v| v as i64),
            )?;
        }
    }

    let search_query = format!("UID SEARCH UID {}:*", last_uid.unwrap_or(0).max(0) + 1);
    tracing::info!("IMAP 「{display_name}」{search_query}");
    let searched = session.command(&search_query)?;
    if !searched.status.contains(" OK") {
        bail!("搜索失败: {}", searched.status);
    }

    let mut uids: Vec<u32> = Vec::new();
    for line in &searched.untagged {
        if !line.text.to_ascii_uppercase().starts_with("* SEARCH") {
            continue;
        }
        for token in line.text.split_whitespace().skip(2) {
            if let Ok(uid) = token.parse::<u32>() {
                uids.push(uid);
            }
        }
    }
    uids.sort_unstable();

    if uids.is_empty() {
        session.logout();
        return Ok(());
    }

    tracing::info!("IMAP 「{display_name}」待拉取 {} 封", uids.len());
    report.fetched += uids.len() as i64;
    progress.add_total(uids.len() as i64);

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    for chunk in uids.chunks(20) {
        let uid_set = chunk
            .iter()
            .map(|uid| uid.to_string())
            .collect::<Vec<_>>()
            .join(",");
        tracing::info!("IMAP 「{display_name}」拉取一批 {} 封", chunk.len());

        let fetched = match session.command(&format!(
            "UID FETCH {uid_set} (UID FLAGS BODY.PEEK[])"
        )) {
            Ok(result) => result,
            Err(err) => {
                report.failed += chunk.len() as i64;
                report
                    .errors
                    .push(format!("拉取「{display_name}」失败: {err:#}"));
                for _ in 0..chunk.len() {
                    progress.tick();
                }
                continue;
            }
        };

        for line in &fetched.untagged {
            let upper = line.text.to_ascii_uppercase();
            if !upper.contains("FETCH") {
                continue;
            }

            let uid = upper
                .find("UID ")
                .and_then(|pos| {
                    let rest = &line.text[pos + 4..];
                    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                    digits.parse::<u32>().ok()
                });

            let (Some(uid), Some(body)) = (uid, line.literal.as_ref().map(|v| v.as_slice())) else {
                report.failed += 1;
                progress.tick();
                continue;
            };

            let flag_text = upper
                .find("FLAGS (")
                .map(|pos| {
                    let rest = &upper[pos + "FLAGS (".len()..];
                    rest.split(')').next().unwrap_or("").to_string()
                })
                .unwrap_or_default();
            let is_read = flag_text.contains("\\SEEN");
            let is_starred = flag_text.contains("\\FLAGGED");

            match parse_eml(body) {
                Ok(parsed) => {
                    let conn = state.db.lock().unwrap();
                    if queries::exists_message(&conn, account_id, &parsed.dedupe_key)? {
                        report.skipped += 1;
                    } else {
                        let message = NewMessage {
                            account_id,
                            folder_id,
                            message_id: Some(parsed.dedupe_key.clone()),
                            uid: Some(uid as i64),
                            subject: parsed.subject.clone(),
                            from_addr: parsed.from_addr.clone(),
                            from_name: parsed.from_name.clone(),
                            to_addrs: addrs_to_json(&parsed.to_addrs),
                            cc_addrs: addrs_to_json(&parsed.cc_addrs),
                            bcc_addrs: addrs_to_json(&parsed.bcc_addrs),
                            date_sent: parsed.date_sent,
                            date_received: Some(now),
                            body_text: parsed.body_text.clone(),
                            body_html: parsed.body_html.clone(),
                            raw_content: parsed.raw.clone(),
                            size_bytes: parsed.raw.len() as i64,
                            has_attachments: parsed.has_attachments,
                            is_read,
                            is_starred,
                            is_draft: kind == "drafts",
                            source: "imap".to_string(),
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
                            }
                            Err(err) => {
                                report.failed += 1;
                                report.errors.push(format!("UID {uid} 写入失败: {err}"));
                            }
                        }
                    }
                }
                Err(err) => {
                    report.failed += 1;
                    report.errors.push(format!("UID {uid} 解析失败: {err}"));
                }
            }
            progress.tick();
        }
    }

    if let Some(max_uid) = uids.iter().max() {
        let conn = state.db.lock().unwrap();
        queries::upsert_sync_state(
            &conn,
            account_id,
            folder_id,
            Some(*max_uid as i64),
            uid_validity.map(|v| v as i64),
        )?;
        queries::recalc_folder_counts(&conn, folder_id)?;
    }

    session.logout();
    Ok(())
}

pub fn sync_account(state: &AppState, account_id: i64) -> Result<ImapSyncReport> {
    sync_account_with_progress(state, account_id, |_, _| {})
}

pub fn sync_account_with_progress(
    state: &AppState,
    account_id: i64,
    mut on_progress: impl FnMut(i64, i64),
) -> Result<ImapSyncReport> {
    let (account, password) = account_credentials(state, account_id)?;
    if account.protocol != "imap" {
        bail!(
            "该账户协议是 {}，IMAP 同步仅适用于 imap 账户",
            account.protocol
        );
    }
    let config = connection_config(&account, &password)?;

    // 文件夹列表
    let folders: Vec<String> = {
        let mut session = Imap::connect_and_login(&config)?;
        tracing::info!("IMAP 已登录 {}，读取文件夹列表", account.email_address);
        let listed = session.command("LIST \"\" \"*\"")?;
        if !listed.status.contains(" OK") {
            bail!("读取文件夹列表失败: {}", listed.status);
        }
        let mut names = Vec::new();
        for line in &listed.untagged {
            let upper = line.text.to_ascii_uppercase();
            if !upper.starts_with("* LIST") {
                continue;
            }
            // 跳过 \Noselect 容器文件夹
            let flags = upper
                .find('(')
                .and_then(|start| upper.find(')').map(|end| upper[start..end].to_string()))
                .unwrap_or_default();
            if flags.contains("\\NOSELECT") {
                continue;
            }
            if let Some(name) = last_quoted(&line.text) {
                names.push(name);
            }
        }
        session.logout();
        names
    };
    tracing::info!("IMAP 文件夹列表 {} 个", folders.len());

    let mut report = ImapSyncReport {
        folders: 0,
        fetched: 0,
        inserted: 0,
        skipped: 0,
        failed: 0,
        errors: Vec::new(),
    };
    let mut progress = ProgressSink {
        processed: 0,
        total: 0,
        callback: &mut on_progress,
    };

    for remote in folders {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            sync_one_folder(state, account_id, &config, &remote, &mut report, &mut progress)
        }));

        match outcome {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                report.failed += 1;
                report.errors.push(format!(
                    "文件夹「{}」同步失败: {err:#}",
                    decode_mutf7(&remote)
                ));
                tracing::warn!("IMAP 文件夹「{remote}」同步失败: {err:#}");
            }
            Err(_) => {
                report.failed += 1;
                report.errors.push(format!(
                    "文件夹「{}」同步时出现异常，已跳过",
                    decode_mutf7(&remote)
                ));
                tracing::warn!("IMAP 文件夹「{remote}」触发 panic，已跳过");
            }
        }
    }

    tracing::info!(
        "IMAP 同步完成：文件夹 {}，新增 {}，跳过 {}，失败 {}",
        report.folders,
        report.inserted,
        report.skipped,
        report.failed
    );
    Ok(report)
}

/// 仅测试连接与登录。
pub fn test_connection(
    host: &str,
    port: u16,
    ssl: bool,
    username: &str,
    password: &str,
) -> Result<String> {
    let config = ConnectionConfig {
        host: host.to_string(),
        port,
        ssl,
        username: username.to_string(),
        password: password.to_string(),
    };
    let mut session = Imap::connect_and_login(&config)?;
    let selected = session.command("SELECT \"INBOX\"")?;
    if !selected.status.contains(" OK") {
        bail!("选择 INBOX 失败: {}", selected.status);
    }
    let mut count = 0u32;
    for line in &selected.untagged {
        let upper = line.text.to_ascii_uppercase();
        if let Some(pos) = upper.find(" EXISTS") {
            let digits: String = line.text[..pos]
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_digit())
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            if let Ok(value) = digits.parse::<u32>() {
                count = value;
            }
        }
    }
    session.logout();
    Ok(format!("IMAP 连接与登录正常，收件箱 {count} 封"))
}

#[cfg(test)]
mod tests {
    use super::{decode_mutf7, folder_kind, last_quoted};

    #[test]
    fn detects_common_folder_kinds() {
        assert_eq!(folder_kind("INBOX"), "inbox");
        assert_eq!(folder_kind("Sent Messages"), "sent");
        assert_eq!(folder_kind("已发送"), "sent");
        assert_eq!(folder_kind("Drafts"), "drafts");
        assert_eq!(folder_kind("草稿箱"), "drafts");
        assert_eq!(folder_kind("Trash"), "trash");
        assert_eq!(folder_kind("已删除"), "trash");
        assert_eq!(folder_kind("Junk"), "junk");
        assert_eq!(folder_kind("垃圾邮件"), "junk");
        assert_eq!(folder_kind("Other"), "custom");
    }

    #[test]
    fn decodes_modified_utf7() {
        assert_eq!(decode_mutf7("INBOX"), "INBOX");
        // &g0l6P3ux- = 草稿箱，&XfJT0ZAB- = 已发送
        assert_eq!(decode_mutf7("&g0l6P3ux-"), "草稿箱");
        assert_eq!(decode_mutf7("&XfJT0ZAB-"), "已发送");
        assert_eq!(decode_mutf7("A&-B"), "A&B");
    }

    #[test]
    fn parses_quoted_folder_names() {
        assert_eq!(
            last_quoted("* LIST (\\HasNoChildren) \"/\" \"INBOX\"").as_deref(),
            Some("INBOX")
        );
        assert_eq!(
            last_quoted("* LIST (\\Noselect) \"/\" \"&XfJT0ZAB-\"").as_deref(),
            Some("&XfJT0ZAB-")
        );
    }
}
