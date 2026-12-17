//! SMTP 发送：lettre + native-tls，支持 465 隐式 TLS 与 587 STARTTLS。

use std::time::Duration;

use anyhow::{anyhow, Result};
use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, Message, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{SmtpTransport, Transport};

use crate::models::Account;

#[derive(Debug, Clone)]
pub struct OutgoingAttachment {
    pub filename: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

/// 生成带发件域名的 RFC 5322 Message-ID（不含尖括号）。
///
/// lettre 未启用 `hostname` feature 时默认会生成 `@localhost`，容易拉高反垃圾评分，
/// 因此这里显式使用发件邮箱域名。
pub fn generate_message_id(account: &Account) -> Result<String> {
    let domain = account
        .email_address
        .rsplit_once('@')
        .map(|(_, d)| d.trim())
        .filter(|d| {
            !d.is_empty()
                && d.bytes()
                    .all(|b| b.is_ascii() && !b.is_ascii_control() && b != b' ' && b != b'<' && b != b'>')
        })
        .unwrap_or("wormail.local");
    let mut random = [0u8; 12];
    getrandom::fill(&mut random).map_err(|e| anyhow!("生成 Message-ID 失败: {e}"))?;
    let mut suffix = String::with_capacity(random.len() * 2);
    for byte in random {
        suffix.push_str(&format!("{byte:02x}"));
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Ok(format!("{nanos}.{suffix}@{domain}"))
}

fn parse_mailboxes(addrs: &[String], field: &str) -> Result<Vec<Mailbox>> {
    addrs
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.parse::<Mailbox>()
                .map_err(|e| anyhow!("{field} 地址「{s}」非法: {e}"))
        })
        .collect()
}

pub fn build_message(
    account: &Account,
    to: &[String],
    cc: &[String],
    bcc: &[String],
    subject: &str,
    body: &str,
    attachments: &[OutgoingAttachment],
) -> Result<Message> {
    let from_addr = account
        .email_address
        .parse()
        .map_err(|e| anyhow!("发件地址非法: {e}"))?;
    let from = Mailbox::new(account.display_name.clone(), from_addr);
    let message_id = generate_message_id(account)?;

    let mut builder = Message::builder()
        .from(from)
        .message_id(Some(format!("<{message_id}>")))
        .subject(if subject.trim().is_empty() {
            "(无主题)".to_string()
        } else {
            subject.to_string()
        });

    for mailbox in parse_mailboxes(to, "收件人")? {
        builder = builder.to(mailbox);
    }
    for mailbox in parse_mailboxes(cc, "抄送")? {
        builder = builder.cc(mailbox);
    }
    for mailbox in parse_mailboxes(bcc, "密送")? {
        builder = builder.bcc(mailbox);
    }

    let message = if attachments.is_empty() {
        builder.body(body.to_string())?
    } else {
        let body_part = SinglePart::builder()
            .header(ContentType::TEXT_PLAIN)
            .body(body.to_string());
        let mut multipart = MultiPart::mixed().singlepart(body_part);
        for attachment in attachments {
            let content_type = attachment
                .content_type
                .parse::<ContentType>()
                .unwrap_or_else(|_| ContentType::parse("application/octet-stream").unwrap());
            multipart = multipart.singlepart(
                Attachment::new(attachment.filename.clone())
                    .body(attachment.data.clone(), content_type),
            );
        }
        builder.multipart(multipart)?
    };

    Ok(message)
}

pub fn build_transport(account: &Account, password: &str) -> Result<SmtpTransport> {
    let host = account
        .outgoing_host
        .as_deref()
        .filter(|h| !h.trim().is_empty())
        .ok_or_else(|| anyhow!("账户未配置发件服务器"))?;
    let port = account
        .outgoing_port
        .unwrap_or(if account.outgoing_ssl { 465 } else { 587 }) as u16;

    let tls = if account.outgoing_ssl {
        // 465：连接即 TLS
        Tls::Wrapper(TlsParameters::new(host.to_string())?)
    } else {
        // 587/25：先明文再 STARTTLS（服务器不支持则失败，避免明文泄露密码）
        Tls::Required(TlsParameters::new(host.to_string())?)
    };

    let username = account
        .username
        .clone()
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| account.email_address.clone());

    Ok(SmtpTransport::relay(host)?
        .port(port)
        .tls(tls)
        .timeout(Some(Duration::from_secs(30)))
        .credentials(Credentials::new(username, password.to_string()))
        .build())
}

/// 发送邮件，返回实际发出的原始 MIME 字节（用于存入发件箱）。
pub fn send_mail(
    account: &Account,
    password: &str,
    to: &[String],
    cc: &[String],
    bcc: &[String],
    subject: &str,
    body: &str,
    attachments: &[OutgoingAttachment],
) -> Result<Vec<u8>> {
    let message = build_message(account, to, cc, bcc, subject, body, attachments)?;
    let raw = message.formatted();
    let mailer = build_transport(account, password)?;
    mailer
        .send(&message)
        .map_err(|e| anyhow!("SMTP 发送失败: {e}"))?;
    Ok(raw)
}

/// 只做连接 + 认证测试，不真正发信。
pub fn test_connection(account: &Account, password: &str) -> Result<String> {
    let mailer = build_transport(account, password)?;
    mailer
        .test_connection()
        .map_err(|e| anyhow!("SMTP 连接/认证失败: {e}"))?;
    Ok("SMTP 连接与认证正常".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_account() -> Account {
        Account {
            id: 1,
            email_address: "sender@example.com".to_string(),
            display_name: Some("Sender".to_string()),
            protocol: "imap".to_string(),
            incoming_host: None,
            incoming_port: None,
            incoming_ssl: true,
            outgoing_host: Some("smtp.example.com".to_string()),
            outgoing_port: Some(465),
            outgoing_ssl: true,
            username: None,
            has_password: true,
            is_active: true,
            last_ok_at: None,
            last_error: None,
            last_error_at: None,
            last_error_kind: None,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn build_message_has_standard_headers_and_sender_domain_message_id() {
        let account = test_account();
        let message = build_message(
            &account,
            &["to@example.net".to_string()],
            &[],
            &[],
            "测试主题",
            "测试正文",
            &[],
        )
        .expect("build message");
        let raw = String::from_utf8(message.formatted()).expect("utf8 raw");

        let message_id_line = raw
            .lines()
            .find(|line| line.to_ascii_lowercase().starts_with("message-id:"))
            .expect("缺少 Message-ID 头");
        assert!(message_id_line.contains("@example.com>"), "Message-ID 应使用发件域名: {message_id_line}");
        assert!(!message_id_line.contains("@localhost"), "不应生成 @localhost: {message_id_line}");
        assert!(raw.to_ascii_lowercase().contains("\ndate:"), "缺少 Date 头");
        assert!(raw.to_ascii_lowercase().contains("mime-version:"), "缺少 MIME-Version 头");
    }

    #[test]
    fn generated_message_ids_are_unique() {
        let account = test_account();
        let first = generate_message_id(&account).unwrap();
        let second = generate_message_id(&account).unwrap();
        assert_ne!(first, second);
        assert!(first.ends_with("@example.com"));
    }
}
