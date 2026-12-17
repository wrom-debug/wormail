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
    let leaf = name
        .rsplit(['/', '.', '\\'])
        .next()
        .unwrap_or(name)
        .trim();
    let key = leaf.to_ascii_lowercase();
    // 用精确匹配而不是 contains：否则 Presents / Consent / Absent 会被误判成 sent。
    let hit = |aliases: &[&str]| aliases.iter().any(|alias| key == *alias);

    if key == "inbox" || hit(&["收件箱"]) {
        "inbox"
    } else if hit(&[
        "sent",
        "sent messages",
        "sent items",
        "sent mail",
        "已发送",
        "已发送邮件",
        "发件箱",
    ]) {
        "sent"
    } else if hit(&["drafts", "draft", "草稿箱", "草稿"]) {
        "drafts"
    } else if hit(&[
        "trash",
        "deleted",
        "deleted items",
        "deleted messages",
        "bin",
        "已删除",
        "已删除邮件",
        "废件箱",
        "废纸篓",
    ]) {
        "trash"
    } else if hit(&[
        "junk",
        "junk e-mail",
        "junk email",
        "spam",
        "垃圾邮件",
        "垃圾箱",
    ]) {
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
    /// 仅测试用：允许不加密的明文连接（连接到本地 mock 服务器）。生产构造恒为 false。
    allow_plain: bool,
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

/// IMAP 的 quoted-string 只允许 7bit；含非 ASCII/控制字符时优先用 literal 发送。
fn needs_literal(value: &str) -> bool {
    value.bytes().any(|b| b < 0x20 || b >= 0x7f)
}

fn trailing_literal_size(text: &str) -> Option<usize> {
    if !text.ends_with('}') {
        return None;
    }
    let start = text.rfind('{')?;
    text[start + 1..text.len() - 1].parse::<usize>().ok()
}

/// 按 RFC 3501 解析 `* LIST (flags) "delimiter" mailbox` 里的邮箱名。
/// 支持 mailbox 为 quoted-string 或未加引号的 atom；literal 由调用方传入。
fn parse_list_mailbox(text: &str, literal: Option<&[u8]>) -> Option<String> {
    let trimmed = text.trim_end();
    let upper = trimmed.to_ascii_uppercase();
    if !upper.starts_with("* LIST") {
        return None;
    }
    let open = trimmed.find('(')?;
    let close = trimmed[open..].find(')')? + open;
    let bytes = trimmed.as_bytes();
    let mut idx = skip_spaces(bytes, close + 1);

    // 分隔符：quoted-string / NIL / atom
    if bytes.get(idx) == Some(&b'"') {
        let (_, next) = parse_quoted(trimmed, idx)?;
        idx = next;
    } else if upper.get(idx..).map(|s| s.starts_with("NIL")).unwrap_or(false) {
        idx += 3;
    } else {
        while idx < bytes.len() && bytes[idx] != b' ' {
            idx += 1;
        }
    }
    idx = skip_spaces(bytes, idx);

    // 邮箱名：literal 优先；其次 quoted-string；最后 atom
    if let Some(literal) = literal {
        return Some(String::from_utf8_lossy(literal).into_owned());
    }
    if bytes.get(idx) == Some(&b'"') {
        let (name, _) = parse_quoted(trimmed, idx)?;
        Some(name)
    } else {
        let name = trimmed.get(idx..)?.trim();
        if name.is_empty() {
            None
        } else {
            Some(name.to_string())
        }
    }
}

fn skip_spaces(bytes: &[u8], mut idx: usize) -> usize {
    while idx < bytes.len() && bytes[idx] == b' ' {
        idx += 1;
    }
    idx
}

fn parse_quoted(text: &str, start: usize) -> Option<(String, usize)> {
    let slice = text.get(start..)?;
    let mut chars = slice.char_indices();
    let (_, first) = chars.next()?;
    if first != '"' {
        return None;
    }
    let mut out = String::new();
    let mut escaped = false;
    for (offset, ch) in chars {
        if escaped {
            out.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return Some((out, start + offset + ch.len_utf8()));
        } else {
            out.push(ch);
        }
    }
    None
}

impl Imap {
    fn connect(config: &ConnectionConfig) -> Result<Self> {
        let tcp = TcpStream::connect((config.host.as_str(), config.port))
            .map_err(|e| anyhow!("连接 {}:{} 失败: {e}", config.host, config.port))?;
        tcp.set_read_timeout(Some(Duration::from_secs(60)))?;
        tcp.set_write_timeout(Some(Duration::from_secs(30)))?;

        let mut client = if config.ssl {
            let tls = TlsConnector::builder()
                .build()
                .map_err(|e| anyhow!("初始化 TLS 失败: {e}"))?;
            let stream = tls
                .connect(&config.host, tcp)
                .map_err(|e| anyhow!("TLS 握手失败: {e}"))?;
            Self {
                reader: BufReader::new(Stream::Tls(Box::new(stream))),
                tag: 0,
            }
        } else if config.allow_plain {
            Self {
                reader: BufReader::new(Stream::Plain(tcp)),
                tag: 0,
            }
        } else {
            bail!("IMAP 需要 SSL/TLS，请在账户设置里勾选 SSL（常用端口 993）");
        };
        let greeting = client.read_line()?;
        if !greeting.starts_with("* OK") && !greeting.starts_with("* PREAUTH") {
            bail!("IMAP 服务器拒绝连接: {greeting}");
        }
        Ok(client)
    }

    fn connect_and_login(config: &ConnectionConfig) -> Result<Self> {
        let mut client = Self::connect(config)?;
        let result = client.login(&config.username, &config.password)?;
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
        self.read_reply(&tag)
    }

    /// 用 literal 方式发送 LOGIN，兼容含非 ASCII/特殊字符的用户名或密码
    ///（IMAP 的 quoted-string 只允许 7bit，中文授权码等必须走 literal）。
    fn login(&mut self, username: &str, password: &str) -> Result<CommandResult> {
        self.tag += 1;
        let tag = format!("a{}", self.tag);
        let mut line = format!("{tag} LOGIN");
        for value in [username, password] {
            if needs_literal(value) {
                line.push_str(&format!(" {{{}}}", value.len()));
                self.send_line(&line)?;
                self.wait_continuation()?;
                let stream = self.reader.get_mut();
                stream.write_all(value.as_bytes())?;
                stream.flush()?;
                line.clear();
            } else {
                line.push(' ');
                line.push_str(&quote(value));
            }
        }
        self.send_line(&line)?;
        self.read_reply(&tag)
    }

    /// APPEND 一封邮件到指定邮箱，返回服务器返回的 APPENDUID（若有）。
    fn append(&mut self, mailbox: &str, flags: Option<&str>, raw: &[u8]) -> Result<CommandResult> {
        self.tag += 1;
        let tag = format!("a{}", self.tag);
        let flag_part = match flags {
            Some(f) if !f.trim().is_empty() => format!(" ({})", f.trim()),
            _ => String::new(),
        };
        let line = format!(
            "{tag} APPEND {}{} {{{}}}",
            quote(mailbox),
            flag_part,
            raw.len()
        );
        self.send_line(&line)?;
        self.wait_continuation()?;
        {
            let stream = self.reader.get_mut();
            stream.write_all(raw)?;
            stream.write_all(b"\r\n")?;
            stream.flush()?;
        }
        self.read_reply(&tag)
    }

    fn wait_continuation(&mut self) -> Result<()> {
        let line = self.read_line()?;
        if line.starts_with('+') {
            Ok(())
        } else {
            bail!("IMAP 服务器未接受 literal 续行: {line}");
        }
    }

    fn read_reply(&mut self, tag: &str) -> Result<CommandResult> {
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

fn parse_appenduid(result: &CommandResult) -> Option<i64> {
    let mut texts = vec![result.status.as_str()];
    texts.extend(result.untagged.iter().map(|line| line.text.as_str()));
    for text in texts {
        let upper = text.to_ascii_uppercase();
        if let Some(pos) = upper.find("APPENDUID ") {
            let rest = &text[pos + "APPENDUID ".len()..];
            let mut parts = rest.split(|c: char| !c.is_ascii_digit());
            let _validity = parts.find(|p| !p.is_empty());
            if let Some(uid) = parts.find(|p| !p.is_empty()) {
                if let Ok(uid) = uid.parse::<i64>() {
                    return Some(uid);
                }
            }
        }
    }
    None
}

fn list_remote_folders(session: &mut Imap) -> Result<Vec<String>> {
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
        let flags = upper
            .find('(')
            .and_then(|start| upper.find(')').map(|end| upper[start..end].to_string()))
            .unwrap_or_default();
        if flags.contains("\\NOSELECT") {
            continue;
        }
        if let Some(name) = parse_list_mailbox(&line.text, line.literal.as_deref()) {
            names.push(name);
        }
    }
    Ok(names)
}

/// 解析目标类型的远端邮箱路径；优先使用本地记录的 remote_path。
fn resolve_remote_mailbox(
    session: &mut Imap,
    kind: &str,
    known_remote: Option<&str>,
) -> Result<Option<String>> {
    if let Some(path) = known_remote.filter(|p| !p.trim().is_empty()) {
        return Ok(Some(path.to_string()));
    }
    let names = list_remote_folders(session)?;
    Ok(names
        .into_iter()
        .find(|name| folder_kind(&decode_mutf7(name)) == kind))
}

/// 将一封邮件追加到 IMAP 账户某类型文件夹（sent/drafts）。
/// 找不到远端文件夹时不报错，返回 Ok(None)。
pub fn append_to_kind(
    account: &crate::models::Account,
    password: &str,
    kind: &str,
    known_remote: Option<&str>,
    raw: &[u8],
    flags: Option<&str>,
) -> Result<Option<i64>> {
    if account.protocol != "imap" {
        return Ok(None);
    }
    let config = connection_config(account, password)?;
    let mut session = Imap::connect_and_login(&config)?;
    let Some(mailbox) = resolve_remote_mailbox(&mut session, kind, known_remote)? else {
        session.logout();
        return Ok(None);
    };
    let result = session.append(&mailbox, flags, raw);
    session.logout();
    let result = result?;
    if !result.status.contains(" OK") {
        bail!("APPEND 到「{}」失败: {}", decode_mutf7(&mailbox), result.status);
    }
    Ok(parse_appenduid(&result))
}

/// 尽力删除远端某类型文件夹里的指定 UID 邮件（草稿更新/丢弃时使用）。
pub fn delete_from_kind(
    account: &crate::models::Account,
    password: &str,
    kind: &str,
    known_remote: Option<&str>,
    uid: i64,
) -> Result<bool> {
    if account.protocol != "imap" {
        return Ok(false);
    }
    let config = connection_config(account, password)?;
    let mut session = Imap::connect_and_login(&config)?;
    let Some(mailbox) = resolve_remote_mailbox(&mut session, kind, known_remote)? else {
        session.logout();
        return Ok(false);
    };
    let selected = session.command(&format!("SELECT {}", quote(&mailbox)))?;
    if !selected.status.contains(" OK") {
        session.logout();
        bail!("选择「{}」失败: {}", decode_mutf7(&mailbox), selected.status);
    }
    let marked = session.command(&format!("UID STORE {uid} +FLAGS (\\Deleted)"))?;
    if !marked.status.contains(" OK") {
        session.logout();
        bail!("标记远端草稿 {} 删除失败: {}", uid, marked.status);
    }
    let _ = session.command("EXPUNGE");
    session.logout();
    Ok(true)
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
        allow_plain: false,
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

    let (mut last_uid, stored_validity) = {
        let conn = state.db.lock().unwrap();
        queries::get_sync_state(&conn, account_id, folder_id)?
    };

    // 服务器 UIDVALIDITY 变化 = 它把邮件「重新编号」了，旧 UID 全部失效。
    // 清空本地该文件夹的 IMAP 邮件，并把进度归零；本地变量也要归零，
    // 否则下面仍会用旧 last_uid 去搜索，当次一封都拉不到。
    if let (Some(current), Some(stored)) = (uid_validity, stored_validity) {
        if current as i64 != stored {
            tracing::info!(
                "IMAP 「{display_name}」UIDVALIDITY {stored} -> {current}，清空并从头重同步"
            );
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
            last_uid = None;
        }
    }

    let progress_floor = last_uid.unwrap_or(0).max(0) as u32;
    let search_query = format!("UID SEARCH UID {}:*", progress_floor + 1);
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
    // `UID SEARCH n:*` 的 `*` 代表最大 UID；不少服务器在 n 已超过最大 UID 时，
    // 仍会把最大那封返回。过滤掉 <= 已同步进度的，避免每轮重复下载最后一封
    //（去重能挡住重复入库，但正文/附件会被白白下载一遍）。
    uids.retain(|uid| *uid > progress_floor);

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

    let mut advance_to = progress_floor;
    let mut blocked = false;

    for chunk in uids.chunks(20) {
        if blocked {
            break;
        }
        let uid_set = chunk
            .iter()
            .map(|uid| uid.to_string())
            .collect::<Vec<_>>()
            .join(",");
        tracing::info!("IMAP 「{display_name}」拉取一批 {} 封", chunk.len());

        let fetched = match session.command(&format!(
            "UID FETCH {uid_set} (UID FLAGS BODY.PEEK[])"
        )) {
            Ok(result) if result.status.contains(" OK") => result,
            Ok(result) => {
                // 服务器明确返回 NO/BAD：整批算失败，不能推进进度
                report.failed += chunk.len() as i64;
                report
                    .errors
                    .push(format!("拉取「{display_name}」失败: {}", result.status));
                for _ in 0..chunk.len() {
                    progress.tick();
                }
                break;
            }
            Err(err) => {
                report.failed += chunk.len() as i64;
                report
                    .errors
                    .push(format!("拉取「{display_name}」失败: {err:#}"));
                for _ in 0..chunk.len() {
                    progress.tick();
                }
                break;
            }
        };

        // 本批每封的处理结果：true=已入库/已存在（可推进），false=失败
        let mut outcomes: std::collections::HashMap<u32, bool> = std::collections::HashMap::new();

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
                if let Some(uid) = uid {
                    outcomes.insert(uid, false);
                }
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

            let ok = match parse_eml(body) {
                Ok(parsed) => {
                    let conn = state.db.lock().unwrap();
                    if queries::exists_message(&conn, account_id, &parsed.dedupe_key)? {
                        report.skipped += 1;
                        true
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
                                true
                            }
                            Err(err) => {
                                report.failed += 1;
                                report.errors.push(format!("UID {uid} 写入失败: {err}"));
                                false
                            }
                        }
                    }
                }
                Err(err) => {
                    report.failed += 1;
                    report.errors.push(format!("UID {uid} 解析失败: {err}"));
                    false
                }
            };
            outcomes.insert(uid, ok);
            progress.tick();
        }

        // 只推进到「连续成功」的最大 UID；遇到第一封失败就停下，
        // 让失败及之后的邮件下次还能被重新拉取，不会漏信。
        for uid in chunk.iter().copied() {
            if outcomes.get(&uid).copied().unwrap_or(false) {
                advance_to = uid;
            } else {
                blocked = true;
                break;
            }
        }
    }

    {
        let conn = state.db.lock().unwrap();
        queries::upsert_sync_state(
            &conn,
            account_id,
            folder_id,
            Some(advance_to as i64),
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
    sync_with_config(state, account_id, &config, &mut on_progress)
}

/// 用给定连接配置执行一次同步。抽成独立函数，便于测试注入本地 mock 服务器。
fn sync_with_config(
    state: &AppState,
    account_id: i64,
    config: &ConnectionConfig,
    on_progress: &mut dyn FnMut(i64, i64),
) -> Result<ImapSyncReport> {
    // 文件夹列表
    let folders: Vec<String> = {
        let mut session = Imap::connect_and_login(&config)?;
        tracing::info!(
            "IMAP 已登录 {}，读取文件夹列表",
            config.username
        );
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
            if let Some(name) = parse_list_mailbox(&line.text, line.literal.as_deref()) {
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
        callback: on_progress,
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
        allow_plain: false,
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
    use super::{
        decode_mutf7, folder_kind, parse_appenduid, parse_list_mailbox, sync_with_config,
        CommandResult, ConnectionConfig, Imap,
    };
    use crate::db::queries;
    use crate::models::{addrs_to_json, AccountInput, NewMessage};
    use crate::AppState;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;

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
        // 不能因为名字里含 sent 就误判
        assert_eq!(folder_kind("Presents"), "custom");
        assert_eq!(folder_kind("Consent"), "custom");
        assert_eq!(folder_kind("Nonsense"), "custom");
        // 带层级分隔符时只看最后一级
        assert_eq!(folder_kind("INBOX.Sent"), "sent");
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
    fn parses_list_mailbox_names() {
        assert_eq!(
            parse_list_mailbox("* LIST (\\HasNoChildren) \"/\" \"INBOX\"", None).as_deref(),
            Some("INBOX")
        );
        assert_eq!(
            parse_list_mailbox("* LIST (\\Noselect) \"/\" \"&XfJT0ZAB-\"", None).as_deref(),
            Some("&XfJT0ZAB-")
        );
        // 未加引号的 atom 名字：不能把分隔符 "/" 当成名字
        assert_eq!(
            parse_list_mailbox("* LIST (\\HasNoChildren) \"/\" INBOX", None).as_deref(),
            Some("INBOX")
        );
        assert_eq!(
            parse_list_mailbox("* LIST (\\HasNoChildren) \".\" Sent", None).as_deref(),
            Some("Sent")
        );
        // mailbox 用 literal 返回
        assert_eq!(
            parse_list_mailbox("* LIST (\\HasNoChildren) \"/\" {5}", Some(b"Inbox")).as_deref(),
            Some("Inbox")
        );
    }

    /// 用户名/密码含非 ASCII（如中文授权码）时，必须走 IMAP literal，
    /// 不能塞进 quoted-string。这里用一个极简服务器验证实际发送的字节与续行流程。
    #[test]
    fn login_uses_literal_for_non_ascii_credentials() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            write_str(&mut writer, "* OK mock ready\r\n");

            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            assert!(first.starts_with("a1 LOGIN {"), "got {first:?}");
            let ulen: usize = first
                .trim()
                .trim_start_matches("a1 LOGIN {")
                .trim_end_matches('}')
                .parse()
                .unwrap();
            write_str(&mut writer, "+ continue\r\n");
            let mut user = vec![0u8; ulen];
            reader.read_exact(&mut user).unwrap();
            assert_eq!(String::from_utf8(user).unwrap(), "收件人");

            let mut second = String::new();
            reader.read_line(&mut second).unwrap();
            let second = second.trim();
            assert!(second.starts_with('{'), "got {second:?}");
            let plen: usize = second
                .trim_start_matches('{')
                .trim_end_matches('}')
                .parse()
                .unwrap();
            write_str(&mut writer, "+ continue\r\n");
            let mut pass = vec![0u8; plen];
            reader.read_exact(&mut pass).unwrap();
            assert_eq!(String::from_utf8(pass).unwrap(), "中文密码");

            let mut end = String::new();
            reader.read_line(&mut end).unwrap();
            assert_eq!(end.trim(), "");
            write_str(&mut writer, "a1 OK LOGIN completed\r\n");
        });

        let config = ConnectionConfig {
            host: "127.0.0.1".to_string(),
            port: addr.port(),
            ssl: false,
            allow_plain: true,
            username: "收件人".to_string(),
            password: "中文密码".to_string(),
        };
        let mut client = Imap::connect(&config).expect("connect");
        let result = client
            .login(&config.username, &config.password)
            .expect("login");
        assert!(result.status.contains(" OK"), "{}", result.status);
        handle.join().unwrap();
    }

// ===================== 假邮箱（mock IMAP 服务器） =====================
// 用本地明文 TCP 充当一个可控的 IMAP 服务器：按脚本返回文件夹列表、UIDVALIDITY、
// 搜索结果与 FETCH 内容，并支持“故意让某封下载失败 / 文件夹名不加引号”等情形，
// 便于离线复现各类同步问题，不依赖任何真实邮箱。

#[derive(Clone)]
struct MockMessage {
    uid: u32,
    raw: Vec<u8>,
    seen: bool,
    flagged: bool,
}

#[derive(Clone)]
struct MockFolder {
    name: String,
    uid_validity: u32,
    messages: Vec<MockMessage>,
    /// 对这些 UID 的 FETCH 不返回 literal，模拟单封下载失败
    fail_fetch: Vec<u32>,
    /// LIST 时是否给邮箱名加引号；false 用于复现“未加引号解析错误”
    quote_names: bool,
}

struct Script {
    folders: Vec<MockFolder>,
}

fn mock_message(uid: u32) -> MockMessage {
    let raw = format!(
        "Message-ID: <mock-{uid}@wormail.test>\r\n\
         Subject: Mock {uid}\r\n\
         From: Alice <alice@example.com>\r\n\
         To: Bob <bob@example.com>\r\n\
         Date: Mon, 01 Jan 2024 00:00:00 +0000\r\n\
         \r\n\
         Hello body {uid}\r\n"
    )
    .into_bytes();
    MockMessage {
        uid,
        raw,
        seen: false,
        flagged: false,
    }
}

struct MockImap {
    addr: std::net::SocketAddr,
    script: Arc<Mutex<Script>>,
    shutdown: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockImap {
    fn start(folders: Vec<MockFolder>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock imap");
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let script = Arc::new(Mutex::new(Script { folders }));
        let shutdown = Arc::new(AtomicBool::new(false));
        let script_bg = Arc::clone(&script);
        let shutdown_bg = Arc::clone(&shutdown);
        let handle = thread::spawn(move || {
            while !shutdown_bg.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        serve_connection(stream, &script_bg);
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            addr,
            script,
            shutdown,
            handle: Some(handle),
        }
    }

    fn port(&self) -> u16 {
        self.addr.port()
    }

    /// 运行期间动态调整脚本（例如切换“让哪些 UID 下载失败”）。
    fn with_script<R>(&self, f: impl FnOnce(&mut Script) -> R) -> R {
        let mut guard = self.script.lock().unwrap();
        f(&mut guard)
    }
}

impl Drop for MockImap {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        // 唤醒阻塞在 accept 上的循环
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn write_str(w: &mut TcpStream, text: &str) {
    let _ = w.write_all(text.as_bytes());
    let _ = w.flush();
}

/// 去掉命令里的引号，取出邮箱名。
fn command_mailbox(rest: &str) -> String {
    let rest = rest.trim();
    if let Some(stripped) = rest.strip_prefix('"') {
        let mut out = String::new();
        let mut escaped = false;
        for ch in stripped.chars() {
            if escaped {
                out.push(ch);
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                break;
            } else {
                out.push(ch);
            }
        }
        out
    } else {
        rest.to_string()
    }
}

/// 计算结果集，模拟 `UID SEARCH UID a:*`。`*` 取最大 UID；当 a 超过最大 UID 时，
/// 按多数服务器行为仍把最大那封包含进来（用于暴露“每次重复拉最后一封”）。
fn compute_search(folders: &[MockFolder], selected: Option<usize>, rest: &str) -> Vec<u32> {
    let Some(idx) = selected else {
        return Vec::new();
    };
    let folder = &folders[idx];
    let expr = rest.get("UID SEARCH UID ".len()..).unwrap_or("").trim();
    let (start_text, end_text) = expr.split_once(':').unwrap_or((expr, "*"));
    let max_uid = folder.messages.iter().map(|m| m.uid).max().unwrap_or(0);
    let start = start_text.parse::<u32>().unwrap_or(0);
    let end = if end_text == "*" {
        max_uid
    } else {
        end_text.parse::<u32>().unwrap_or(max_uid)
    };
    let (lo, hi) = (start.min(end), start.max(end));
    let mut uids: Vec<u32> = folder
        .messages
        .iter()
        .map(|m| m.uid)
        .filter(|uid| *uid >= lo && *uid <= hi)
        .collect();
    uids.sort_unstable();
    uids
}

fn serve_connection(stream: TcpStream, script: &Arc<Mutex<Script>>) {
    let mut writer = stream.try_clone().expect("clone mock stream");
    let mut reader = BufReader::new(stream);
    write_str(&mut writer, "* OK mock IMAP ready\r\n");
    let mut selected: Option<usize> = None;

    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            continue;
        }
        let (tag, rest) = match line.split_once(' ') {
            Some((tag, rest)) => (tag.to_string(), rest.trim().to_string()),
            None => (line.to_string(), String::new()),
        };
        let upper = rest.to_ascii_uppercase();

        if upper.starts_with("LOGIN ") {
            write_str(&mut writer, &format!("{tag} OK LOGIN completed\r\n"));
        } else if upper == "ID" || upper.starts_with("ID ") {
            write_str(
                &mut writer,
                &format!("* ID (\"name\" \"mock\")\r\n{tag} OK ID completed\r\n"),
            );
        } else if upper.starts_with("LIST") {
            let guard = script.lock().unwrap();
            for folder in &guard.folders {
                let name = if folder.quote_names {
                    format!("\"{}\"", folder.name.replace('"', "\\\""))
                } else {
                    folder.name.clone()
                };
                write_str(
                    &mut writer,
                    &format!("* LIST (\\HasNoChildren) \"/\" {name}\r\n"),
                );
            }
            drop(guard);
            write_str(&mut writer, &format!("{tag} OK LIST completed\r\n"));
        } else if upper.starts_with("SELECT ") {
            let name = command_mailbox(&rest["SELECT ".len()..]);
            let guard = script.lock().unwrap();
            match guard
                .folders
                .iter()
                .position(|f| f.name.eq_ignore_ascii_case(&name))
            {
                Some(idx) => {
                    selected = Some(idx);
                    let folder = &guard.folders[idx];
                    write_str(
                        &mut writer,
                        &format!("* {} EXISTS\r\n", folder.messages.len()),
                    );
                    write_str(
                        &mut writer,
                        &format!("* OK [UIDVALIDITY {}] UIDs valid\r\n", folder.uid_validity),
                    );
                    write_str(
                        &mut writer,
                        &format!("{tag} OK [READ-WRITE] SELECT completed\r\n"),
                    );
                }
                None => write_str(&mut writer, &format!("{tag} NO no such mailbox\r\n")),
            }
        } else if upper.starts_with("UID SEARCH") {
            let uids = {
                let guard = script.lock().unwrap();
                compute_search(&guard.folders, selected, &rest)
            };
            let list = uids
                .iter()
                .map(|uid| uid.to_string())
                .collect::<Vec<_>>()
                .join(" ");
            write_str(&mut writer, &format!("* SEARCH {list}\r\n"));
            write_str(&mut writer, &format!("{tag} OK SEARCH completed\r\n"));
        } else if upper.starts_with("UID FETCH") {
            let set_text = rest.split_whitespace().nth(2).unwrap_or("");
            let requested: Vec<u32> = set_text
                .split(',')
                .filter_map(|part| part.parse::<u32>().ok())
                .collect();
            let guard = script.lock().unwrap();
            if let Some(idx) = selected {
                let folder = &guard.folders[idx];
                for uid in &requested {
                    let Some(pos) = folder.messages.iter().position(|m| m.uid == *uid) else {
                        continue;
                    };
                    let message = &folder.messages[pos];
                    let seq = pos + 1;
                    if folder.fail_fetch.contains(uid) {
                        // 有 UID/FLAGS 但没有 literal：模拟该封下载/解析失败
                        write_str(
                            &mut writer,
                            &format!("* {seq} FETCH (UID {uid} FLAGS ())\r\n"),
                        );
                        continue;
                    }
                    let mut flags = Vec::new();
                    if message.seen {
                        flags.push("\\Seen");
                    }
                    if message.flagged {
                        flags.push("\\Flagged");
                    }
                    let flag_text = flags.join(" ");
                    let header = format!(
                        "* {seq} FETCH (UID {uid} FLAGS ({flag_text}) BODY[] {{{}}}\r\n",
                        message.raw.len()
                    );
                    write_str(&mut writer, &header);
                    let _ = writer.write_all(&message.raw);
                    let _ = writer.write_all(b")\r\n");
                    let _ = writer.flush();
                }
            }
            drop(guard);
            write_str(&mut writer, &format!("{tag} OK FETCH completed\r\n"));
        } else if upper.starts_with("LOGOUT") {
            write_str(
                &mut writer,
                &format!("* BYE bye\r\n{tag} OK LOGOUT completed\r\n"),
            );
            break;
        } else {
            write_str(&mut writer, &format!("{tag} BAD unknown command\r\n"));
        }
    }
}

/// 建一个带 imap 账户的测试 AppState。
fn setup_state() -> (Arc<AppState>, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let state = AppState::new(dir.path()).expect("app state");
    (state, dir)
}

fn insert_imap_account(state: &AppState, email: &str) -> i64 {
    let conn = state.db.lock().unwrap();
    let input = AccountInput {
        email_address: email.to_string(),
        display_name: None,
        protocol: "imap".to_string(),
        incoming_host: Some("127.0.0.1".to_string()),
        incoming_port: Some(993),
        incoming_ssl: false,
        outgoing_host: None,
        outgoing_port: None,
        outgoing_ssl: true,
        username: Some(email.to_string()),
        password: None,
        is_active: true,
    };
    queries::create_account(&conn, &input, None).expect("create account")
}

fn config_for(mock: &MockImap, email: &str) -> ConnectionConfig {
    ConnectionConfig {
        host: "127.0.0.1".to_string(),
        port: mock.port(),
        ssl: false,
        allow_plain: true,
        username: email.to_string(),
        password: "secret".to_string(),
    }
}

fn message_count(state: &AppState, account_id: i64) -> i64 {
    let conn = state.db.lock().unwrap();
    conn.query_row(
        "SELECT COUNT(*) FROM messages WHERE account_id = ?1",
        [account_id],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn parses_appenduid_from_status_or_untagged() {
    let result = CommandResult {
        untagged: vec![],
        status: "a3 OK [APPENDUID 38505 3955] APPEND completed".to_string(),
    };
    assert_eq!(parse_appenduid(&result), Some(3955));
    let result = CommandResult {
        untagged: vec![super::ResponseLine {
            text: "* OK [APPENDUID 1 42] appended".to_string(),
            literal: None,
        }],
        status: "a3 OK APPEND completed".to_string(),
    };
    assert_eq!(parse_appenduid(&result), Some(42));
}

#[test]
fn local_sent_copy_with_same_message_id_is_not_duplicated_by_sync() {
    let (state, _dir) = setup_state();
    let account_id = insert_imap_account(&state, "sentlocal@example.com");
    let sent_folder_id = {
        let conn = state.db.lock().unwrap();
        let sent_folder_id = match queries::list_folders(&conn, account_id)
            .unwrap()
            .into_iter()
            .find(|f| f.kind == "sent")
        {
            Some(f) => f.id,
            None => {
                queries::create_folder(&conn, account_id, "发件箱", "sent", None, None).unwrap()
            }
        };
        // 构造与 mock_message(1) 相同 Message-ID 的本地已发送副本
        let raw = b"Message-ID: <mock-1@wormail.test>\r\nSubject: Sent copy\r\nFrom: me@example.com\r\nTo: Bob <bob@example.com>\r\nDate: Mon, 01 Jan 2024 00:00:00 +0000\r\n\r\nSent body\r\n".to_vec();
        let msg = NewMessage {
            account_id,
            folder_id: sent_folder_id,
            message_id: Some("msgid:mock-1@wormail.test".to_string()),
            uid: None,
            subject: Some("Sent copy".to_string()),
            from_addr: Some("me@example.com".to_string()),
            from_name: None,
            to_addrs: addrs_to_json(&["bob@example.com".to_string()]),
            cc_addrs: addrs_to_json(&[]),
            bcc_addrs: addrs_to_json(&[]),
            date_sent: Some(1),
            date_received: Some(1),
            body_text: Some("Sent body".to_string()),
            body_html: None,
            raw_content: raw.clone(),
            size_bytes: raw.len() as i64,
            has_attachments: false,
            is_read: true,
            is_starred: false,
            is_draft: false,
            source: "local_import".to_string(),
        };
        queries::insert_message(&conn, &msg).unwrap();
        sent_folder_id
    };
    let mock = MockImap::start(vec![MockFolder {
        name: "Sent".to_string(),
        uid_validity: 1,
        messages: vec![mock_message(1)],
        fail_fetch: Vec::new(),
        quote_names: true,
    }]);
    let config = config_for(&mock, "sentlocal@example.com");
    let mut progress = |_p: i64, _t: i64| {};
    let report = sync_with_config(&state, account_id, &config, &mut progress).expect("sync");
    assert_eq!(report.inserted, 0, "不应重复插入: {:?}", report);
    assert_eq!(report.skipped, 1, "应按 Message-ID 去重: {:?}", report);
    assert_eq!(message_count(&state, account_id), 1);
    let conn = state.db.lock().unwrap();
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE folder_id = ?1",
            [sent_folder_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn mock_server_smoke_syncs_messages() {
    let (state, _dir) = setup_state();
    let account_id = insert_imap_account(&state, "smoke@example.com");
    let mock = MockImap::start(vec![MockFolder {
        name: "INBOX".to_string(),
        uid_validity: 1,
        messages: vec![mock_message(1), mock_message(2), mock_message(3)],
        fail_fetch: Vec::new(),
        quote_names: true,
    }]);

    let config = config_for(&mock, "smoke@example.com");
    let mut progress = |_processed: i64, _total: i64| {};
    let report = sync_with_config(&state, account_id, &config, &mut progress).expect("sync");

    assert_eq!(report.folders, 1, "errors: {:?}", report.errors);
    assert_eq!(report.inserted, 3, "errors: {:?}", report.errors);
    assert_eq!(message_count(&state, account_id), 3);
}

fn folder_id_for(state: &AppState, account_id: i64, remote: &str) -> i64 {
    let conn = state.db.lock().unwrap();
    conn.query_row(
        "SELECT id FROM folders WHERE account_id = ?1 AND remote_path = ?2",
        rusqlite::params![account_id, remote],
        |r| r.get(0),
    )
    .unwrap()
}

fn sync_last_uid(state: &AppState, account_id: i64, folder_id: i64) -> Option<i64> {
    let conn = state.db.lock().unwrap();
    let (last, _validity) = queries::get_sync_state(&conn, account_id, folder_id).unwrap();
    last
}

fn one_inbox(messages: Vec<MockMessage>, uid_validity: u32) -> Vec<MockFolder> {
    vec![MockFolder {
        name: "INBOX".to_string(),
        uid_validity,
        messages,
        fail_fetch: Vec::new(),
        quote_names: true,
    }]
}

/// UIDVALIDITY 变化（服务器重新编号）后，当次就应该清空并从头重拉，
/// 而不是把本地邮件删了却一封也拉不回来。
#[test]
fn uid_validity_change_resyncs_in_same_run() {
    let (state, _dir) = setup_state();
    let account_id = insert_imap_account(&state, "validity@example.com");
    let mock = MockImap::start(one_inbox(
        vec![mock_message(1), mock_message(2), mock_message(3)],
        100,
    ));
    let config = config_for(&mock, "validity@example.com");
    let mut progress = |_p: i64, _t: i64| {};

    let first = sync_with_config(&state, account_id, &config, &mut progress).expect("first sync");
    assert_eq!(first.inserted, 3, "errors: {:?}", first.errors);
    let folder_id = folder_id_for(&state, account_id, "INBOX");
    assert_eq!(sync_last_uid(&state, account_id, folder_id), Some(3));

    // 服务器重新编号：UIDVALIDITY 变化，邮件重新从 1 开始
    mock.with_script(|script| {
        script.folders[0].uid_validity = 200;
    });

    let second = sync_with_config(&state, account_id, &config, &mut progress).expect("second sync");
    assert_eq!(
        message_count(&state, account_id),
        3,
        "重新编号后应在本轮就重新拉回全部邮件; errors: {:?}",
        second.errors
    );
    assert_eq!(second.inserted, 3, "errors: {:?}", second.errors);
    assert_eq!(sync_last_uid(&state, account_id, folder_id), Some(3));
}

/// 某封下载失败时，进度不能越过它；下一次同步要把失败的那封（及之后的）补拉回来。
#[test]
fn failed_fetch_does_not_advance_progress_and_retries() {
    let (state, _dir) = setup_state();
    let account_id = insert_imap_account(&state, "retry@example.com");
    let mut folders = one_inbox(
        vec![mock_message(1), mock_message(2), mock_message(3)],
        1,
    );
    folders[0].fail_fetch = vec![2];
    let mock = MockImap::start(folders);
    let config = config_for(&mock, "retry@example.com");
    let mut progress = |_p: i64, _t: i64| {};

    let first = sync_with_config(&state, account_id, &config, &mut progress).expect("first sync");
    let folder_id = folder_id_for(&state, account_id, "INBOX");
    assert!(first.failed >= 1, "应记录下载失败: {:?}", first);
    assert_eq!(
        sync_last_uid(&state, account_id, folder_id),
        Some(1),
        "进度必须停在失败那封之前"
    );

    // 第二次下载恢复正常
    mock.with_script(|script| {
        script.folders[0].fail_fetch.clear();
    });
    let second = sync_with_config(&state, account_id, &config, &mut progress).expect("second sync");
    assert_eq!(
        message_count(&state, account_id),
        3,
        "失败的那封应在下一轮补拉回来; errors: {:?}",
        second.errors
    );
    assert_eq!(sync_last_uid(&state, account_id, folder_id), Some(3));
}

/// 没有新邮件时，不应重复下载最后一封（`n:*` 语义会把它返回）。
#[test]
fn does_not_redownload_last_message_when_nothing_new() {
    let (state, _dir) = setup_state();
    let account_id = insert_imap_account(&state, "idle@example.com");
    let mock = MockImap::start(one_inbox(
        vec![mock_message(1), mock_message(2), mock_message(3)],
        1,
    ));
    let config = config_for(&mock, "idle@example.com");
    let mut progress = |_p: i64, _t: i64| {};

    let first = sync_with_config(&state, account_id, &config, &mut progress).expect("first sync");
    assert_eq!(first.inserted, 3);

    let second = sync_with_config(&state, account_id, &config, &mut progress).expect("second sync");
    assert_eq!(second.fetched, 0, "不应重复拉取: {:?}", second);
    assert_eq!(second.skipped, 0, "不应出现被去重跳过: {:?}", second);
    assert_eq!(message_count(&state, account_id), 3);
}
}
