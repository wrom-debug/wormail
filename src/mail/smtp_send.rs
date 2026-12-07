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

    let mut builder = Message::builder()
        .from(from)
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
