//! .eml 解析：提取元信息、正文与附件元数据，并保留原始字节。

use anyhow::{anyhow, Result};
use mail_parser::{AddressList, MessageParser};

use crate::crypto::sha256_hex;

#[derive(Debug, Clone)]
pub struct ParsedAttachment {
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub size_bytes: i64,
    pub content_id: Option<String>,
    pub part_index: i64,
}

#[derive(Debug, Clone)]
pub struct ParsedMail {
    pub message_id: Option<String>,
    pub subject: Option<String>,
    pub from_addr: Option<String>,
    pub from_name: Option<String>,
    pub to_addrs: Vec<String>,
    pub cc_addrs: Vec<String>,
    pub bcc_addrs: Vec<String>,
    pub date_sent: Option<i64>,
    pub body_text: Option<String>,
    pub body_html: Option<String>,
    pub has_attachments: bool,
    pub attachments: Vec<ParsedAttachment>,
    pub raw: Vec<u8>,
    /// 去重键：有 Message-ID 用它，否则用原始字节 SHA-256。
    pub dedupe_key: String,
}

fn addresses(list: Option<AddressList<'_>>) -> Vec<String> {
    list.map(|l| {
        l.mailboxes()
            .filter_map(|m| m.address().map(|a| a.to_string()))
            .collect()
    })
    .unwrap_or_default()
}

fn content_type_of(part: &mail_parser::MessagePart<'_>) -> Option<String> {
    part.content_type().map(|ct| match ct.subtype() {
        Some(sub) => format!("{}/{}", ct.ctype(), sub),
        None => ct.ctype().to_string(),
    })
}


/// 有些邮件（尤其 QQ 邮箱转发的通知）没有 Date 头，只有 Received 头。
/// 这里从最后一个 Received 头的分号后取日期做兜底。
fn received_date_from_headers(raw: &[u8]) -> Option<i64> {
    let text = String::from_utf8_lossy(raw);
    let header_end = text
        .find("\r\n\r\n")
        .or_else(|| text.find("\n\n"))
        .unwrap_or(text.len());
    let header_block = &text[..header_end];

    // 按行折叠续行，得到完整头部字段
    let mut fields: Vec<String> = Vec::new();
    let mut current = String::new();
    for line in header_block.lines() {
        if line.starts_with(' ') || line.starts_with('\t') {
            current.push(' ');
            current.push_str(line.trim());
        } else {
            if !current.is_empty() {
                fields.push(std::mem::take(&mut current));
            }
            current.push_str(line);
        }
    }
    if !current.is_empty() {
        fields.push(current);
    }

    for field in fields.iter().rev() {
        let lower = field.to_ascii_lowercase();
        if !lower.starts_with("received:") {
            continue;
        }
        if let Some((_, date_part)) = field.rsplit_once(';') {
            if let Some(dt) = mail_parser::DateTime::parse_rfc822(date_part.trim()) {
                return Some(dt.to_timestamp());
            }
        }
    }
    None
}

/// 解析原始邮件字节。解析失败返回错误，不 panic。
pub fn parse_eml(raw: &[u8]) -> Result<ParsedMail> {
    let message = MessageParser::default()
        .parse(raw)
        .ok_or_else(|| anyhow!("无法解析邮件内容"))?;

    let first_mailbox = message.from().and_then(|f| f.first());
    let from_addr = first_mailbox.and_then(|m| m.address().map(|a| a.to_string()));
    let from_name = first_mailbox.and_then(|m| m.name().map(|n| n.to_string()));

    let attachments: Vec<ParsedAttachment> = message
        .attachments()
        .enumerate()
        .map(|(idx, part)| ParsedAttachment {
            filename: part.attachment_name().map(|s| s.to_string()),
            content_type: content_type_of(&part),
            size_bytes: part.decoded_len() as i64,
            content_id: part
                .content_id()
                .map(|s| s.trim_matches(['<', '>']).to_string()),
            part_index: idx as i64,
        })
        .collect();

    let message_id = message
        .message_id()
        .map(|s| s.trim_matches(['<', '>']).to_string())
        .filter(|s| !s.is_empty());

    let dedupe_key = match message_id.as_deref() {
        Some(id) => format!("msgid:{id}"),
        None => format!("sha256:{}", sha256_hex(raw)),
    };

    Ok(ParsedMail {
        message_id,
        subject: message.subject().map(|s| s.to_string()),
        from_addr,
        from_name,
        to_addrs: addresses(message.to()),
        cc_addrs: addresses(message.cc()),
        bcc_addrs: addresses(message.bcc()),
        // Date 缺失时用 Received 头兜底，避免时间被写成"现在"
        date_sent: message
            .date()
            .map(|d| d.to_timestamp())
            .or_else(|| received_date_from_headers(raw)),
        body_text: message.body_text(0).map(|c| c.into_owned()),
        body_html: message.body_html(0).map(|c| c.into_owned()),
        has_attachments: !attachments.is_empty(),
        attachments,
        raw: raw.to_vec(),
        dedupe_key,
    })
}

/// 从原始字节中解出第 `part_index` 个附件的内容。
pub fn extract_attachment(raw: &[u8], part_index: i64) -> Option<(Option<String>, Option<String>, Vec<u8>)> {
    if part_index < 0 {
        return None;
    }
    let message = MessageParser::default().parse(raw)?;
    let part = message.attachments().nth(part_index as usize)?;
    Some((
        part.attachment_name().map(|s| s.to_string()),
        content_type_of(&part),
        part.decoded().into_owned(),
    ))
}

/// 从原始字节中提取某个 Content-ID 的内联资源。
pub fn extract_by_content_id(raw: &[u8], content_id: &str) -> Option<Vec<u8>> {
    let cid = content_id.trim_matches(['<', '>']);
    let message = MessageParser::default().parse(raw)?;
    message
        .attachments()
        .find(|p| p.content_id().map(|c| c.trim_matches(['<', '>'])) == Some(cid))
        .map(|p| p.decoded().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gbk_text() -> Vec<u8> {
        // "你好" 的 GB2312/GBK 编码
        let mut raw = b"From: =?gb2312?B?0KG+?= <sender@example.com>\r\n\
To: rcpt@example.com\r\n\
Subject: =?gb2312?B?xOO6ww==?=\r\n\
Message-ID: <gbk-1@example.com>\r\n\
Date: Mon, 1 Jan 2024 10:00:00 +0800\r\n\
Content-Type: text/plain; charset=gb2312\r\n\
Content-Transfer-Encoding: 8bit\r\n\
\r\n"
            .to_vec();
        raw.extend_from_slice(&[0xC4, 0xE3, 0xBA, 0xC3]);
        raw
    }

    #[test]
    fn parses_gbk_body_and_subject() {
        let parsed = parse_eml(&gbk_text()).unwrap();
        assert_eq!(parsed.subject.as_deref(), Some("你好"));
        assert_eq!(parsed.body_text.as_deref(), Some("你好"));
        assert_eq!(parsed.from_addr.as_deref(), Some("sender@example.com"));
        assert_eq!(parsed.to_addrs, vec!["rcpt@example.com".to_string()]);
        assert!(parsed.date_sent.is_some());
        assert_eq!(parsed.dedupe_key, "msgid:gbk-1@example.com");
    }

    #[test]
    fn parses_html_alternative() {
        let raw = b"From: a@example.com\r\n\
To: b@example.com\r\n\
Subject: html\r\n\
Message-ID: <html-1@example.com>\r\n\
Content-Type: multipart/alternative; boundary=\"b1\"\r\n\
\r\n\
--b1\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
plain body\r\n\
--b1\r\n\
Content-Type: text/html; charset=utf-8\r\n\
\r\n\
<p>html <b>body</b></p>\r\n\
--b1--\r\n";
        let parsed = parse_eml(raw).unwrap();
        assert!(parsed.body_text.as_deref().unwrap().contains("plain body"));
        assert!(parsed.body_html.as_deref().unwrap().contains("<b>body</b>"));
        assert!(!parsed.has_attachments);
    }

    #[test]
    fn parses_attachment_and_extracts_content() {
        let raw = b"From: a@example.com\r\n\
To: b@example.com\r\n\
Subject: with attachment\r\n\
Message-ID: <att-1@example.com>\r\n\
Content-Type: multipart/mixed; boundary=\"b1\"\r\n\
\r\n\
--b1\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
see attachment\r\n\
--b1\r\n\
Content-Type: text/plain; name=\"note.txt\"\r\n\
Content-Disposition: attachment; filename=\"note.txt\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
aGVsbG8gYXR0YWNobWVudA==\r\n\
--b1--\r\n";
        let parsed = parse_eml(raw).unwrap();
        assert!(parsed.has_attachments);
        assert_eq!(parsed.attachments.len(), 1);
        assert_eq!(parsed.attachments[0].filename.as_deref(), Some("note.txt"));
        assert_eq!(parsed.attachments[0].part_index, 0);

        let (name, ctype, data) = extract_attachment(raw, 0).unwrap();
        assert_eq!(name.as_deref(), Some("note.txt"));
        assert_eq!(ctype.as_deref(), Some("text/plain"));
        assert_eq!(data, b"hello attachment");
        assert!(extract_attachment(raw, 5).is_none());
    }

#[test]
    fn falls_back_to_received_header_when_date_missing() {
        let raw = b"Received: from out22.mail.alibaba.com (unknown [1.2.3.4])\r\n\t\
by newmx33.qq.com (NewMx) with SMTP id abc for <me@qq.com>; Sat, 06 Jun 2020 16:46:17 +0800\r\n\
Message-ID: <noreceived-date@example.com>\r\n\
Subject: no date header\r\n\
Content-Type: text/plain; charset=utf-8\r\n\r\nbody\r\n";
        let parsed = parse_eml(raw).unwrap();
        let expected = mail_parser::DateTime::parse_rfc822("06 Jun 2020 16:46:17 +0800")
            .unwrap()
            .to_timestamp();
        assert_eq!(parsed.date_sent, Some(expected));
    }

    #[test]
    fn missing_message_id_uses_content_hash() {
        let raw = b"From: a@example.com\r\nTo: b@example.com\r\nSubject: no id\r\n\r\nbody\r\n";
        let parsed = parse_eml(raw).unwrap();
        assert!(parsed.message_id.is_none());
        assert!(parsed.dedupe_key.starts_with("sha256:"));
        // 同样的内容产生同样的键
        let again = parse_eml(raw).unwrap();
        assert_eq!(parsed.dedupe_key, again.dedupe_key);
    }

    #[test]
    fn invalid_input_returns_error_not_panic() {
        assert!(parse_eml(b"").is_err());
    }
}
