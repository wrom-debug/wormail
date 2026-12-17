use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub fn default_true() -> bool {
    true
}

// ---------- 账户 ----------

#[derive(Debug, Clone, Serialize)]
pub struct Account {
    pub id: i64,
    pub email_address: String,
    pub display_name: Option<String>,
    pub protocol: String,
    pub incoming_host: Option<String>,
    pub incoming_port: Option<i64>,
    pub incoming_ssl: bool,
    pub outgoing_host: Option<String>,
    pub outgoing_port: Option<i64>,
    pub outgoing_ssl: bool,
    pub username: Option<String>,
    /// 是否已保存密码（从不返回密码本身）
    pub has_password: bool,
    pub is_active: bool,
    /// 最近一次连接成功时间
    pub last_ok_at: Option<i64>,
    /// 最近一次连接失败原因；成功后清空
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
    /// auth / network / key / other
    pub last_error_kind: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AccountInput {
    pub email_address: String,
    #[serde(default)]
    pub display_name: Option<String>,
    pub protocol: String,
    #[serde(default)]
    pub incoming_host: Option<String>,
    #[serde(default)]
    pub incoming_port: Option<i64>,
    #[serde(default = "default_true")]
    pub incoming_ssl: bool,
    #[serde(default)]
    pub outgoing_host: Option<String>,
    #[serde(default)]
    pub outgoing_port: Option<i64>,
    #[serde(default = "default_true")]
    pub outgoing_ssl: bool,
    #[serde(default)]
    pub username: Option<String>,
    /// 新建/编辑时可选。为空表示保留原密码。
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default = "default_true")]
    pub is_active: bool,
}

// ---------- 文件夹 ----------

#[derive(Debug, Clone, Serialize)]
pub struct Folder {
    pub id: i64,
    pub account_id: i64,
    pub parent_id: Option<i64>,
    pub name: String,
    pub remote_path: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    pub unread_count: i64,
    pub total_count: i64,
    pub sort_order: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FolderInput {
    #[serde(default)]
    pub account_id: Option<i64>,
    #[serde(default)]
    pub parent_id: Option<i64>,
    pub name: String,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub remote_path: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FolderDeleteQuery {
    #[serde(default)]
    pub mode: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct OrderInput {
    pub sort_order: i64,
}

// ---------- 邮件 ----------

#[derive(Debug, Clone, Serialize)]
pub struct MessageSummary {
    pub id: i64,
    pub folder_id: i64,
    pub message_id: Option<String>,
    pub subject: Option<String>,
    pub from_addr: Option<String>,
    pub from_name: Option<String>,
    pub to_addrs: Vec<String>,
    pub date_sent: Option<i64>,
    pub size_bytes: i64,
    pub has_attachments: bool,
    pub is_read: bool,
    pub is_starred: bool,
    pub is_draft: bool,
    /// 搜索结果分组用（普通列表为 None，不输出）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Attachment {
    pub id: i64,
    pub message_id: i64,
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub size_bytes: Option<i64>,
    pub content_id: Option<String>,
    pub part_index: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MessageDetail {
    #[serde(flatten)]
    pub summary: MessageSummary,
    pub cc_addrs: Vec<String>,
    pub bcc_addrs: Vec<String>,
    pub date_received: Option<i64>,
    pub body_text: Option<String>,
    pub body_html: Option<String>,
    pub source: String,
    pub attachments: Vec<Attachment>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct MessageQuery {
    #[serde(default)]
    pub account_id: Option<i64>,
    #[serde(default)]
    pub folder_id: Option<i64>,
    #[serde(default)]
    pub page: Option<i64>,
    #[serde(default)]
    pub page_size: Option<i64>,
    #[serde(default)]
    pub search: Option<String>,
    /// 搜索范围：folder / account / all（默认按传入的 folder_id/account_id 推断）
    #[serde(default)]
    pub scope: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MessagePage {
    pub items: Vec<MessageSummary>,
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct AttachmentQuery {
    /// 1 = 允许浏览器内联预览（图片/PDF/文本/音视频）
    #[serde(default)]
    pub inline: Option<u8>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MoveRequest {
    pub folder_id: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FlagRequest {
    #[serde(default)]
    pub value: Option<bool>,
}

/// 写入 messages 表所需的完整数据。
#[derive(Debug, Clone)]
pub struct NewMessage {
    pub account_id: i64,
    pub folder_id: i64,
    pub message_id: Option<String>,
    pub uid: Option<i64>,
    pub subject: Option<String>,
    pub from_addr: Option<String>,
    pub from_name: Option<String>,
    pub to_addrs: String,
    pub cc_addrs: String,
    pub bcc_addrs: String,
    pub date_sent: Option<i64>,
    pub date_received: Option<i64>,
    pub body_text: Option<String>,
    pub body_html: Option<String>,
    pub raw_content: Vec<u8>,
    pub size_bytes: i64,
    pub has_attachments: bool,
    pub is_read: bool,
    pub is_starred: bool,
    pub is_draft: bool,
    pub source: String,
}

// ---------- 通讯录 ----------

#[derive(Debug, Clone, Serialize)]
pub struct Contact {
    pub id: i64,
    pub email: String,
    pub name: Option<String>,
    /// 是否由收发邮件自动收集（false = 用户手工创建或编辑过）
    pub is_auto: bool,
    pub group_id: Option<i64>,
    pub group_name: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ContactInput {
    pub email: String,
    #[serde(default)]
    pub name: Option<String>,
    /// 仅新建时生效；移动已有联系人请用 `PUT /api/contacts/{id}/group`
    #[serde(default)]
    pub group_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContactGroup {
    pub id: i64,
    pub name: String,
    pub sort_order: i64,
    pub contact_count: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ContactGroupInput {
    pub name: String,
    #[serde(default)]
    pub sort_order: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct AssignGroupInput {
    #[serde(default)]
    pub group_id: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ContactQuery {
    #[serde(default)]
    pub search: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SuggestQuery {
    #[serde(default)]
    pub q: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
}

// ---------- 任务 / 导入导出 ----------

#[derive(Debug, Clone, Serialize, Default)]
pub struct TaskStatus {
    pub id: String,
    pub kind: String,
    /// pending / running / done / failed
    pub status: String,
    pub processed: i64,
    pub total: i64,
    pub success: i64,
    pub skipped: i64,
    pub failed: i64,
    pub errors: Vec<String>,
    pub output_path: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ImportFilesRequest {
    pub account_id: i64,
    pub folder_id: i64,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ImportFolderRequest {
    pub account_id: i64,
    pub folder_id: i64,
    pub path: String,
    #[serde(default)]
    pub recursive: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SettingsPayload(pub HashMap<String, String>);


// ---------- 小工具 ----------

pub fn addrs_to_json(addrs: &[String]) -> String {
    serde_json::to_string(addrs).unwrap_or_else(|_| "[]".to_string())
}

pub fn addrs_from_json(text: Option<&str>) -> Vec<String> {
    match text {
        Some(s) if !s.trim().is_empty() => serde_json::from_str(s).unwrap_or_default(),
        _ => Vec::new(),
    }
}
