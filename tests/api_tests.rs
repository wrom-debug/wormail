//! 端到端 API 测试：通过 tower::ServiceExt 直接驱动 axum Router。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

struct TestApp {
    app: axum::Router,
    state: Arc<wormail::AppState>,
    dir: tempfile::TempDir,
}

fn new_app() -> TestApp {
    let dir = tempfile::tempdir().expect("tempdir");
    let state = wormail::AppState::new(dir.path()).expect("app state");
    TestApp {
        app: wormail::build_app(Arc::clone(&state)),
        state,
        dir,
    }
}

async fn send(app: &TestApp, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            body.map(|b| b.to_string()).unwrap_or_else(|| "{}".to_string()),
        ))
        .unwrap();
    let response = app.app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    (status, value)
}

async fn send_raw(app: &TestApp, uri: &str) -> (StatusCode, Vec<u8>, String) {
    let request = Request::builder()
        .uri(uri)
        .body(Body::empty())
        .unwrap();
    let response = app.app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .map(|v| v.to_str().unwrap_or("").to_string())
        .unwrap_or_default();
    let bytes = response.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, bytes, content_type)
}

async fn send_headers(app: &TestApp, uri: &str) -> (StatusCode, String, String) {
    let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
    let response = app.app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let header_value = |name: axum::http::HeaderName| {
        response
            .headers()
            .get(name)
            .map(|v| v.to_str().unwrap_or("").to_string())
            .unwrap_or_default()
    };
    (
        status,
        header_value(header::CONTENT_TYPE),
        header_value(header::CONTENT_DISPOSITION),
    )
}

async fn post_json_bytes(app: &TestApp, uri: &str, body: Value) -> (StatusCode, Vec<u8>) {
    let request = Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app.app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, bytes)
}

async fn send_multipart(
    app: &TestApp,
    uri: &str,
    fields: Vec<(String, Option<String>, Vec<u8>)>,
) -> (StatusCode, Value) {
    let boundary = "----wormail-test-boundary";
    let mut body: Vec<u8> = Vec::new();
    for (name, filename, data) in fields {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        match filename {
            Some(file) => body.extend_from_slice(
                format!(
                    "Content-Disposition: form-data; name=\"{name}\"; filename=\"{file}\"\r\n\
                     Content-Type: application/octet-stream\r\n\r\n"
                )
                .as_bytes(),
            ),
            None => body.extend_from_slice(
                format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
            ),
        }
        body.extend_from_slice(&data);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

    let request = Request::builder()
        .method("POST")
        .uri(uri)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .unwrap();
    let response = app.app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    (status, value)
}

async fn create_account(app: &TestApp, email: &str) -> i64 {
    let (status, value) = send(
        app,
        "POST",
        "/api/accounts",
        Some(json!({
            "email_address": email,
            "display_name": "测试账户",
            "protocol": "local",
            "password": "super-secret"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "创建账户失败: {value}");
    assert_eq!(value["has_password"], true, "应记录已保存密码");
    assert!(value.get("password").is_none(), "响应不应包含密码");
    value["id"].as_i64().unwrap()
}

async fn create_folder(app: &TestApp, account_id: i64, name: &str) -> i64 {
    let (status, value) = send(
        app,
        "POST",
        "/api/folders",
        Some(json!({ "account_id": account_id, "name": name, "type": "custom" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "创建文件夹失败: {value}");
    value["id"].as_i64().unwrap()
}

async fn inbox_id(app: &TestApp, account_id: i64) -> i64 {
    let (_, folders) = send(
        app,
        "GET",
        &format!("/api/accounts/{account_id}/folders"),
        None,
    )
    .await;
    folders
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["type"] == "inbox")
        .expect("账户应有收件箱")["id"]
        .as_i64()
        .unwrap()
}

async fn wait_task(app: &TestApp, task_id: &str) -> Value {
    for _ in 0..200 {
        let (status, value) = send(app, "GET", &format!("/api/tasks/{task_id}"), None).await;
        assert_eq!(status, StatusCode::OK);
        if value["status"] == "done" || value["status"] == "failed" {
            return value;
        }
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    }
    panic!("导入任务超时未完成");
}

fn simple_eml(subject: &str, body: &str, message_id: Option<&str>) -> Vec<u8> {
    let mut head = String::new();
    head.push_str("From: 张三 <zhangsan@example.com>\r\n");
    head.push_str("To: lisi@example.com, wangwu@example.com\r\n");
    head.push_str(&format!("Subject: {subject}\r\n"));
    if let Some(id) = message_id {
        head.push_str(&format!("Message-ID: <{id}>\r\n"));
    }
    head.push_str("Date: Tue, 2 Jan 2024 09:30:00 +0800\r\n");
    head.push_str("Content-Type: text/plain; charset=utf-8\r\n");
    head.push_str("Content-Transfer-Encoding: 8bit\r\n\r\n");
    head.push_str(body);
    head.push_str("\r\n");
    head.into_bytes()
}

fn attachment_eml() -> Vec<u8> {
    b"From: sender@example.com\r\n\
To: rcpt@example.com\r\n\
Subject: with attachment\r\n\
Message-ID: <att-test@example.com>\r\n\
Date: Tue, 2 Jan 2024 10:00:00 +0800\r\n\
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
--b1--\r\n"
        .to_vec()
}

fn html_attachment_eml() -> Vec<u8> {
    b"From: sender@example.com\r\n\
To: rcpt@example.com\r\n\
Subject: html attachment\r\n\
Message-ID: <html-att@example.com>\r\n\
Content-Type: multipart/mixed; boundary=\"b1\"\r\n\
\r\n\
--b1\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
see html\r\n\
--b1\r\n\
Content-Type: text/html; name=\"page.html\"\r\n\
Content-Disposition: attachment; filename=\"page.html\"\r\n\
\r\n\
<script>alert(1)</script><h1>hi</h1>\r\n\
--b1--\r\n"
        .to_vec()
}

fn write_eml(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn data_dir(app: &TestApp) -> &Path {
    app.dir.path()
}

#[tokio::test]
async fn accounts_folders_crud_and_cascade_delete() {
    let app = new_app();

    let account_id = create_account(&app, "a@example.com").await;

    // 新账户自带 4 个系统文件夹
    let (status, folders) = send(&app, "GET", &format!("/api/accounts/{account_id}/folders"), None).await;
    assert_eq!(status, StatusCode::OK);
    let kinds: Vec<&str> = folders
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["type"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, vec!["inbox", "drafts", "sent", "trash"]);
    let names: Vec<&str> = folders
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["收件箱", "草稿箱", "发件箱", "废件箱"]);

    // 系统文件夹不能删除
    let inbox = folders[0]["id"].as_i64().unwrap();
    let (status, value) = send(&app, "DELETE", &format!("/api/folders/{inbox}?mode=cascade"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "系统文件夹不应被删除: {value}");

    // 新建自定义文件夹 + 子文件夹
    let custom = create_folder(&app, account_id, "项目资料").await;
    let (status, child) = send(
        &app,
        "POST",
        "/api/folders",
        Some(json!({
            "account_id": account_id, "name": "子文件夹", "type": "custom", "parent_id": custom
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(child["parent_id"], custom);

    // 重命名
    let (status, value) = send(
        &app,
        "PUT",
        &format!("/api/folders/{custom}"),
        Some(json!({ "name": "项目资料-改名" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["name"], "项目资料-改名");

    // 删除父文件夹 → 子文件夹一起级联消失
    let (status, _) = send(&app, "DELETE", &format!("/api/folders/{custom}?mode=cascade"), None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, folders) = send(&app, "GET", &format!("/api/accounts/{account_id}/folders"), None).await;
    assert_eq!(folders.as_array().unwrap().len(), 4);

    // 删除账户后文件夹级联消失
    let (status, _) = send(&app, "DELETE", &format!("/api/accounts/{account_id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send(&app, "GET", &format!("/api/accounts/{account_id}/folders"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn import_dedup_list_detail_raw_and_attachment() {
    let app = new_app();
    let account_id = create_account(&app, "import@example.com").await;
    let folder_id = inbox_id(&app, account_id).await;

    let files_dir = tempfile::tempdir().unwrap();
    let f1 = write_eml(files_dir.path(), "01.eml", &simple_eml("第一封", "正文一", Some("m1@example.com")));
    let f2 = write_eml(files_dir.path(), "02.eml", &simple_eml("第二封", "正文二", Some("m2@example.com")));
    let f3 = write_eml(files_dir.path(), "03.eml", &attachment_eml());
    let f4 = write_eml(
        files_dir.path(),
        "04.eml",
        &simple_eml("无 Message-ID", "正文四", None),
    );

    let paths: Vec<String> = [&f1, &f2, &f3, &f4]
        .iter()
        .map(|p| p.display().to_string())
        .collect();

    let (status, task) = send(
        &app,
        "POST",
        "/api/import/files",
        Some(json!({ "account_id": account_id, "folder_id": folder_id, "paths": paths })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发起导入失败: {task}");
    let task_id = task["id"].as_str().unwrap().to_string();
    let done = wait_task(&app, &task_id).await;
    assert_eq!(done["status"], "done", "导入任务失败: {done}");
    assert_eq!(done["success"], 4);
    assert_eq!(done["skipped"], 0);
    assert_eq!(done["failed"], 0);

    // 重复导入应全部跳过
    let (_, task) = send(
        &app,
        "POST",
        "/api/import/files",
        Some(json!({ "account_id": account_id, "folder_id": folder_id, "paths": paths })),
    )
    .await;
    let again = wait_task(&app, task["id"].as_str().unwrap()).await;
    assert_eq!(again["skipped"], 4, "重复导入未被去重: {again}");
    assert_eq!(again["success"], 0);

    // 列表
    let (status, page) = send(
        &app,
        "GET",
        &format!("/api/messages?folder_id={folder_id}&page=1&page_size=10"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["total"], 4);
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 4);
    // 按日期倒序：带日期的最新在前
    assert!(items.iter().any(|m| m["subject"] == "第一封"));

    let first_id = items
        .iter()
        .find(|m| m["subject"] == "第一封")
        .unwrap()["id"]
        .as_i64()
        .unwrap();

    // 详情
    let (status, detail) = send(&app, "GET", &format!("/api/messages/{first_id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["subject"], "第一封");
    assert_eq!(detail["from_name"], "张三");
    assert_eq!(detail["from_addr"], "zhangsan@example.com");
    assert!(detail["body_text"].as_str().unwrap().contains("正文一"));
    assert_eq!(detail["to_addrs"].as_array().unwrap().len(), 2);

    // 原始字节
    let (status, raw, content_type) = send_raw(&app, &format!("/api/messages/{first_id}/raw")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("application/octet-stream"));
    assert!(String::from_utf8_lossy(&raw).contains("Subject: 第一封"));

    // 附件：列表 + 下载
    let att_id = items
        .iter()
        .find(|m| m["subject"] == "with attachment")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let (status, attachments) = send(
        &app,
        "GET",
        &format!("/api/messages/{att_id}/attachments"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let atts = attachments.as_array().unwrap();
    assert_eq!(atts.len(), 1);
    assert_eq!(atts[0]["filename"], "note.txt");

    let (status, bytes, _) = send_raw(
        &app,
        &format!("/api/messages/{att_id}/attachments/{}", atts[0]["id"]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, b"hello attachment");

    // 已读 / 星标 / 软删除
    let (status, _) = send(
        &app,
        "PUT",
        &format!("/api/messages/{first_id}/read"),
        Some(json!({ "value": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, value) = send(
        &app,
        "PUT",
        &format!("/api/messages/{first_id}/star"),
        Some(json!({ "value": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["is_starred"], true);

    let (status, _) = send(&app, "DELETE", &format!("/api/messages/{first_id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, page) = send(
        &app,
        "GET",
        &format!("/api/messages?folder_id={folder_id}"),
        None,
    )
    .await;
    assert_eq!(page["total"], 3);
}

#[tokio::test]
async fn intra_batch_duplicate_is_counted_as_skipped() {
    let app = new_app();
    let account_id = create_account(&app, "dup@example.com").await;
    let folder_id = inbox_id(&app, account_id).await;

    let files_dir = tempfile::tempdir().unwrap();
    let p1 = write_eml(files_dir.path(), "a.eml", &simple_eml("重复", "同内容", Some("dup-1@example.com")));
    let p2 = write_eml(files_dir.path(), "b.eml", &simple_eml("重复", "同内容", Some("dup-1@example.com")));

    let (_, task) = send(
        &app,
        "POST",
        "/api/import/files",
        Some(json!({
            "account_id": account_id, "folder_id": folder_id,
            "paths": [p1.display().to_string(), p2.display().to_string()]
        })),
    )
    .await;
    let done = wait_task(&app, task["id"].as_str().unwrap()).await;
    assert_eq!(done["status"], "done", "批次内重复处理异常: {done}");
    assert_eq!(done["success"], 1);
    assert_eq!(done["skipped"], 1);
    assert_eq!(done["failed"], 0);

    let (_, page) = send(&app, "GET", &format!("/api/messages?folder_id={folder_id}"), None).await;
    assert_eq!(page["total"], 1);
}

#[tokio::test]
async fn folder_import_directory_and_counts() {
    let app = new_app();
    let account_id = create_account(&app, "dir@example.com").await;
    let folder_id = create_folder(&app, account_id, "导入目录").await;

    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("sub")).unwrap();
    write_eml(root.path(), "a.eml", &simple_eml("A", "a", Some("dir-a@example.com")));
    write_eml(
        root.path().join("sub").as_path(),
        "b.eml",
        &simple_eml("B", "b", Some("dir-b@example.com")),
    );
    std::fs::write(root.path().join("ignore.txt"), b"not a mail").unwrap();

    // 非递归只导入顶层 1 封
    let (status, task) = send(
        &app,
        "POST",
        "/api/import/folder",
        Some(json!({
            "account_id": account_id,
            "folder_id": folder_id,
            "path": root.path().display().to_string(),
            "recursive": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let done = wait_task(&app, task["id"].as_str().unwrap()).await;
    assert_eq!(done["success"], 1);

    // 递归再导入：顶层那封跳过，子目录那封新增
    let (_, task) = send(
        &app,
        "POST",
        "/api/import/folder",
        Some(json!({
            "account_id": account_id,
            "folder_id": folder_id,
            "path": root.path().display().to_string(),
            "recursive": true
        })),
    )
    .await;
    let done = wait_task(&app, task["id"].as_str().unwrap()).await;
    assert_eq!(done["success"], 1);
    assert_eq!(done["skipped"], 1);

    // 文件夹计数
    let (_, folders) = send(
        &app,
        "GET",
        &format!("/api/accounts/{account_id}/folders"),
        None,
    )
    .await;
    let target = folders
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == folder_id)
        .unwrap();
    assert_eq!(target["total_count"], 2);
    assert_eq!(target["unread_count"], 2);
}

#[tokio::test]
async fn mark_folder_all_read_includes_subfolders() {
    let app = new_app();
    let account_id = create_account(&app, "read@example.com").await;
    let inbox = inbox_id(&app, account_id).await;

    let (status, child) = send(
        &app,
        "POST",
        "/api/folders",
        Some(json!({ "account_id": account_id, "name": "子目录", "type": "custom", "parent_id": inbox })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let child_id = child["id"].as_i64().unwrap();

    let files_dir = tempfile::tempdir().unwrap();
    let a = write_eml(files_dir.path(), "a.eml", &simple_eml("A", "a", Some("read-a@example.com")));
    let b = write_eml(files_dir.path(), "b.eml", &simple_eml("B", "b", Some("read-b@example.com")));
    let c = write_eml(files_dir.path(), "c.eml", &simple_eml("C", "c", Some("read-c@example.com")));
    for (folder_id, path) in [(inbox, &a), (inbox, &b), (child_id, &c)] {
        let (_, task) = send(
            &app,
            "POST",
            "/api/import/files",
            Some(json!({
                "account_id": account_id, "folder_id": folder_id,
                "paths": [path.display().to_string()]
            })),
        )
        .await;
        wait_task(&app, task["id"].as_str().unwrap()).await;
    }

    // 标记收件箱（含子文件夹）全部已读
    let (status, value) = send(&app, "PUT", &format!("/api/folders/{inbox}/read"), Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{value}");
    assert_eq!(value["updated"], 3);

    let (_, folders) = send(&app, "GET", &format!("/api/accounts/{account_id}/folders"), None).await;
    for folder in folders.as_array().unwrap() {
        assert_eq!(folder["unread_count"], 0, "未读计数应清零: {folder}");
    }

    let (_, page) = send(&app, "GET", &format!("/api/messages?folder_id={inbox}"), None).await;
    for message in page["items"].as_array().unwrap() {
        assert_eq!(message["is_read"], true);
    }
}

#[tokio::test]
async fn upload_files_via_multipart_ignores_non_eml_and_dedupes() {
    let app = new_app();
    let account_id = create_account(&app, "upload@example.com").await;
    let folder_id = inbox_id(&app, account_id).await;

    let mail = simple_eml("上传邮件", "上传正文", Some("upload-1@example.com"));
    let (status, task) = send_multipart(
        &app,
        "/api/import/upload",
        vec![
            ("account_id".to_string(), None, account_id.to_string().into_bytes()),
            ("folder_id".to_string(), None, folder_id.to_string().into_bytes()),
            ("files".to_string(), Some("a.eml".to_string()), mail.clone()),
            ("files".to_string(), Some("b.eml".to_string()), mail),
            ("files".to_string(), Some("notes.txt".to_string()), b"not a mail".to_vec()),
        ],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "上传失败: {task}");
    let done = wait_task(&app, task["id"].as_str().unwrap()).await;
    assert_eq!(done["status"], "done", "导入任务失败: {done}");
    assert_eq!(done["success"], 1);
    assert_eq!(done["skipped"], 1);

    let (_, page) = send(&app, "GET", &format!("/api/messages?folder_id={folder_id}"), None).await;
    assert_eq!(page["total"], 1);
    assert_eq!(page["items"][0]["subject"], "上传邮件");

    // 没有任何 .eml 时应拒绝
    let (status, _) = send_multipart(
        &app,
        "/api/import/upload",
        vec![
            ("account_id".to_string(), None, account_id.to_string().into_bytes()),
            ("folder_id".to_string(), None, folder_id.to_string().into_bytes()),
        ],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn attachment_preview_uses_inline_only_for_safe_types() {
    let app = new_app();
    let account_id = create_account(&app, "preview@example.com").await;
    let folder_id = inbox_id(&app, account_id).await;

    let files_dir = tempfile::tempdir().unwrap();
    let p1 = write_eml(files_dir.path(), "att.eml", &attachment_eml());
    let p2 = write_eml(files_dir.path(), "html.eml", &html_attachment_eml());
    let (_, task) = send(
        &app,
        "POST",
        "/api/import/files",
        Some(json!({
            "account_id": account_id, "folder_id": folder_id,
            "paths": [p1.display().to_string(), p2.display().to_string()]
        })),
    )
    .await;
    wait_task(&app, task["id"].as_str().unwrap()).await;

    let find_attachment = |subject: &str| {
        let app = &app;
        let subject = subject.to_string();
        async move {
            let (_, page) = send(app, "GET", &format!("/api/messages?folder_id={folder_id}"), None).await;
            let message = page["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["subject"] == subject)
                .unwrap()
                .clone();
            let message_id = message["id"].as_i64().unwrap();
            let (_, atts) = send(app, "GET", &format!("/api/messages/{message_id}/attachments"), None).await;
            (message_id, atts[0]["id"].as_i64().unwrap())
        }
    };

    // text/plain：默认下载，inline=1 时内联
    let (msg_id, att_id) = find_attachment("with attachment").await;
    let base = format!("/api/messages/{msg_id}/attachments/{att_id}");
    let (status, content_type, disposition) = send_headers(&app, &base).await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("text/plain"));
    assert!(disposition.starts_with("attachment"), "默认应下载: {disposition}");

    let (status, _, disposition) = send_headers(&app, &format!("{base}?inline=1")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(disposition.starts_with("inline"), "预览应内联: {disposition}");

    // text/html：即使请求 inline 也强制下载（防 XSS）
    let (msg_id, att_id) = find_attachment("html attachment").await;
    let url = format!("/api/messages/{msg_id}/attachments/{att_id}?inline=1");
    let (status, content_type, disposition) = send_headers(&app, &url).await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("text/html"));
    assert!(disposition.starts_with("attachment"), "HTML 附件不应内联: {disposition}");
}

#[tokio::test]
async fn save_draft_writes_to_drafts_folder() {
    let app = new_app();
    let account_id = create_account(&app, "draft@example.com").await;

    let (status, value) = send(
        &app,
        "POST",
        "/api/messages/draft",
        Some(json!({
            "account_id": account_id,
            "to": "friend@example.com, other@example.com",
            "cc": "cc@example.com",
            "subject": "草稿标题",
            "body": "草稿正文\n第二行"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "保存草稿失败: {value}");
    let drafts_folder = value["folder_id"].as_i64().unwrap();

    // 落在草稿箱
    let (_, folders) = send(&app, "GET", &format!("/api/accounts/{account_id}/folders"), None).await;
    let drafts = folders
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["type"] == "drafts")
        .unwrap();
    assert_eq!(drafts["id"], drafts_folder);
    assert_eq!(drafts["total_count"], 1);

    // 内容正确
    let message_id = value["id"].as_i64().unwrap();
    let (_, detail) = send(&app, "GET", &format!("/api/messages/{message_id}"), None).await;
    assert_eq!(detail["subject"], "草稿标题");
    assert_eq!(detail["to_addrs"].as_array().unwrap().len(), 2);
    assert_eq!(detail["cc_addrs"][0], "cc@example.com");
    assert!(detail["body_text"].as_str().unwrap().contains("草稿正文"));
}

#[tokio::test]
async fn save_draft_with_attachments() {
    let app = new_app();
    let account_id = create_account(&app, "draftatt@example.com").await;

    let (status, value) = send(
        &app,
        "POST",
        "/api/messages/draft",
        Some(json!({
            "account_id": account_id,
            "to": "a@example.com",
            "subject": "带附件的草稿",
            "body": "正文内容",
            "attachments": [
                { "filename": "note.txt", "content_type": "text/plain",
                  "data": "aGVsbG8gYXR0YWNobWVudA==" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "保存带附件草稿失败: {value}");
    let id = value["id"].as_i64().unwrap();

    let (_, attachments) = send(&app, "GET", &format!("/api/messages/{id}/attachments"), None).await;
    let list = attachments.as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["filename"], "note.txt");

    let att_id = list[0]["id"].as_i64().unwrap();
    let (status, bytes, content_type) =
        send_raw(&app, &format!("/api/messages/{id}/attachments/{att_id}")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("text/plain"));
    assert_eq!(bytes, b"hello attachment");

    // 正文仍可读
    let (_, detail) = send(&app, "GET", &format!("/api/messages/{id}"), None).await;
    assert_eq!(detail["subject"], "带附件的草稿");
    assert!(detail["body_text"].as_str().unwrap().contains("正文内容"));
}

#[tokio::test]
async fn saving_same_draft_updates_in_place() {
    let app = new_app();
    let account_id = create_account(&app, "draftedit@example.com").await;

    let (status, created) = send(
        &app,
        "POST",
        "/api/messages/draft",
        Some(json!({
            "account_id": account_id,
            "to": "first@example.com",
            "subject": "第一版",
            "body": "正文 v1",
            "attachments": [
                { "filename": "old.txt", "content_type": "text/plain", "data": "b2xk" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let draft_id = created["draft_id"].as_i64().unwrap();
    assert_eq!(created["created"], true);
    let folder_id = created["folder_id"].as_i64().unwrap();

    let (status, updated) = send(
        &app,
        "POST",
        "/api/messages/draft",
        Some(json!({
            "account_id": account_id,
            "draft_id": draft_id,
            "to": "second@example.com",
            "cc": "cc@example.com",
            "subject": "第二版",
            "body": "正文 v2",
            "attachments": [
                { "filename": "new.txt", "content_type": "text/plain", "data": "bmV3" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["draft_id"].as_i64().unwrap(), draft_id);
    assert_eq!(updated["folder_id"].as_i64().unwrap(), folder_id);
    assert_eq!(updated["created"], false);

    // 草稿箱仍然只有 1 封
    let (_, page) = send(
        &app,
        "GET",
        &format!("/api/messages?folder_id={folder_id}"),
        None,
    )
    .await;
    assert_eq!(page["total"], 1);
    let item = &page["items"][0];
    assert_eq!(item["subject"], "第二版");
    assert_eq!(item["to_addrs"][0], "second@example.com");
    assert_eq!(item["is_draft"], true);

    // 附件被整体替换，且内容正确
    let (_, attachments) = send(
        &app,
        "GET",
        &format!("/api/messages/{draft_id}/attachments"),
        None,
    )
    .await;
    let list = attachments.as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["filename"], "new.txt");
    let att_id = list[0]["id"].as_i64().unwrap();
    let (status, bytes, _) = send_raw(
        &app,
        &format!("/api/messages/{draft_id}/attachments/{att_id}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, b"new");

    let (_, detail) = send(&app, "GET", &format!("/api/messages/{draft_id}"), None).await;
    assert_eq!(detail["is_draft"], true);
    assert_eq!(detail["body_text"], "正文 v2");
}

#[tokio::test]
async fn deleting_draft_is_permanent_and_does_not_enter_trash() {
    let app = new_app();
    let account_id = create_account(&app, "draftdel@example.com").await;

    let (status, created) = send(
        &app,
        "POST",
        "/api/messages/draft",
        Some(json!({
            "account_id": account_id,
            "to": "x@example.com",
            "subject": "待删除草稿",
            "body": "内容"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_i64().unwrap();

    let (status, deleted) = send(&app, "DELETE", &format!("/api/messages/{id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    assert_eq!(deleted["permanent"], true);
    assert_eq!(deleted["discarded_draft"], true);

    let (status, _) = send(&app, "GET", &format!("/api/messages/{id}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (_, folders) = send(&app, "GET", &format!("/api/accounts/{account_id}/folders"), None).await;
    let trash = folders.as_array().unwrap().iter().find(|f| f["type"] == "trash").unwrap();
    assert_eq!(trash["total_count"], 0);
}

#[tokio::test]
async fn account_ssl_flags_are_persisted() {
    let app = new_app();
    let (status, value) = send(
        &app,
        "POST",
        "/api/accounts",
        Some(json!({
            "email_address": "ssl@example.com",
            "protocol": "imap",
            "incoming_host": "imap.example.com",
            "incoming_port": 143,
            "incoming_ssl": false,
            "outgoing_host": "smtp.example.com",
            "outgoing_port": 587,
            "outgoing_ssl": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    assert_eq!(value["incoming_ssl"], false);
    assert_eq!(value["outgoing_ssl"], false);

    // 未显式指定时应默认 true（旧行为保持）
    let (_, local) = send(
        &app,
        "POST",
        "/api/accounts",
        Some(json!({ "email_address": "local2@example.com", "protocol": "local" })),
    )
    .await;
    assert_eq!(local["incoming_ssl"], true);
    assert_eq!(local["outgoing_ssl"], true);

    // 改端口后可通过 PUT 更新 SSL
    let account_id = value["id"].as_i64().unwrap();
    let (status, updated) = send(
        &app,
        "PUT",
        &format!("/api/accounts/{account_id}"),
        Some(json!({
            "email_address": "ssl@example.com",
            "protocol": "imap",
            "incoming_host": "imap.example.com",
            "incoming_port": 993,
            "incoming_ssl": true,
            "outgoing_host": "smtp.example.com",
            "outgoing_port": 465,
            "outgoing_ssl": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["incoming_ssl"], true);
    assert_eq!(updated["outgoing_ssl"], true);
}

#[tokio::test]
async fn send_and_sync_endpoints_validate_input() {
    let app = new_app();
    let account_id = create_account(&app, "sendcheck@example.com").await; // local 协议

    // 本地账户不能发信
    let (status, value) = send(
        &app,
        "POST",
        "/api/messages/send",
        Some(json!({
            "account_id": account_id, "to": "x@example.com", "subject": "s", "body": "b"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{value}");

    // 不存在的账户
    let (status, _) = send(
        &app,
        "POST",
        "/api/messages/send",
        Some(json!({ "account_id": 999999, "to": "x@example.com" })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 本地账户不能 POP3 收取
    let (status, _) = send(
        &app,
        "POST",
        &format!("/api/accounts/{account_id}/sync"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 本地账户测试连接总是成功
    let (status, value) = send(
        &app,
        "POST",
        &format!("/api/accounts/{account_id}/test"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["ok"], true);
}

#[tokio::test]
async fn clear_folder_messages_moves_subtree_to_trash() {
    let app = new_app();
    let account_id = create_account(&app, "clear@example.com").await;
    let inbox = inbox_id(&app, account_id).await;
    let (_, child) = send(
        &app,
        "POST",
        "/api/folders",
        Some(json!({
            "account_id": account_id, "name": "子目录", "type": "custom", "parent_id": inbox
        })),
    )
    .await;
    let child_id = child["id"].as_i64().unwrap();

    let files_dir = tempfile::tempdir().unwrap();
    let a = write_eml(files_dir.path(), "a.eml", &simple_eml("1", "a", Some("clear-1@example.com")));
    let b = write_eml(files_dir.path(), "b.eml", &simple_eml("2", "b", Some("clear-2@example.com")));
    let c = write_eml(files_dir.path(), "c.eml", &simple_eml("3", "c", Some("clear-3@example.com")));
    for (folder_id, path) in [(inbox, &a), (inbox, &b), (child_id, &c)] {
        let (_, task) = send(
            &app,
            "POST",
            "/api/import/files",
            Some(json!({
                "account_id": account_id, "folder_id": folder_id,
                "paths": [path.display().to_string()]
            })),
        )
        .await;
        wait_task(&app, task["id"].as_str().unwrap()).await;
    }

    let (status, value) = send(
        &app,
        "DELETE",
        &format!("/api/folders/{inbox}/messages"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    assert_eq!(value["deleted"], 3, "应包含子文件夹里的邮件");
    assert_eq!(value["moved_to_trash"], true, "普通文件夹应移入废件箱");

    let (_, page) = send(&app, "GET", &format!("/api/messages?folder_id={inbox}"), None).await;
    assert_eq!(page["total"], 0);

    let (_, folders) = send(&app, "GET", &format!("/api/accounts/{account_id}/folders"), None).await;
    let trash = folders
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["type"] == "trash")
        .unwrap();
    assert_eq!(trash["total_count"], 3, "邮件应都在废件箱");
    for folder in folders.as_array().unwrap() {
        if folder["id"] == inbox || folder["id"] == child_id {
            assert_eq!(folder["total_count"], 0, "计数应清零: {folder}");
        }
    }

    // 废件箱里再清空 = 彻底删除
    let (status, value) = send(
        &app,
        "DELETE",
        &format!("/api/folders/{}/messages", trash["id"]),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    assert_eq!(value["permanent"], true);
    let (_, page) = send(
        &app,
        "GET",
        &format!("/api/messages?folder_id={}", trash["id"]),
        None,
    )
    .await;
    assert_eq!(page["total"], 0, "彻底删除后废件箱应为空");

    // 删除流程不应在库里留下任何 is_deleted=1 的残留
    let conn = app.state.db.lock().unwrap();
    let residue: i64 = conn
        .query_row("SELECT COUNT(*) FROM messages WHERE is_deleted = 1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(residue, 0, "不应使用软删除");
    let left: i64 = conn
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0, "三封邮件应被彻底删除");
}

/// 老版本用 is_deleted=1 做软删除，升级后启动时应自动清掉。
#[tokio::test]
async fn startup_purges_legacy_soft_deleted_rows() {
    let app = new_app();
    let account_id = create_account(&app, "legacy@example.com").await;
    let inbox = inbox_id(&app, account_id).await;
    let files_dir = tempfile::tempdir().unwrap();
    let p = write_eml(
        files_dir.path(),
        "a.eml",
        &simple_eml("legacy", "正文", Some("legacy-1@example.com")),
    );
    let (_, task) = send(
        &app,
        "POST",
        "/api/import/files",
        Some(json!({
            "account_id": account_id, "folder_id": inbox,
            "paths": [p.display().to_string()]
        })),
    )
    .await;
    wait_task(&app, task["id"].as_str().unwrap()).await;

    // 模拟老库：把邮件标记成软删除
    {
        let conn = app.state.db.lock().unwrap();
        conn.execute("UPDATE messages SET is_deleted = 1", []).unwrap();
    }

    let dir = app.dir.path().to_path_buf();
    drop(app);

    // 重新打开（等价于升级后启动）
    let state = wormail::AppState::new(&dir).expect("reopen");
    let conn = state.db.lock().unwrap();
    let residue: i64 = conn
        .query_row("SELECT COUNT(*) FROM messages WHERE is_deleted = 1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(residue, 0, "启动时应清理历史软删除邮件");
    let total: i64 = conn
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .unwrap();
    assert_eq!(total, 0, "软删除的行应被真正删除");
}

/// 导出快照不应包含库里残留的软删除邮件。
#[tokio::test]
async fn snapshot_excludes_soft_deleted_residue() {
    let app = new_app();
    let account_id = create_account(&app, "purge-export@example.com").await;
    let inbox = inbox_id(&app, account_id).await;
    let files_dir = tempfile::tempdir().unwrap();
    for (name, id) in [("a.eml", "a"), ("b.eml", "b")] {
        let p = write_eml(
            files_dir.path(),
            name,
            &simple_eml(id, "正文", Some(&format!("purge-{id}@example.com"))),
        );
        let (_, task) = send(
            &app,
            "POST",
            "/api/import/files",
            Some(json!({
                "account_id": account_id, "folder_id": inbox,
                "paths": [p.display().to_string()]
            })),
        )
        .await;
        wait_task(&app, task["id"].as_str().unwrap()).await;
    }
    // 模拟老库残留：把其中一封标成软删除
    {
        let conn = app.state.db.lock().unwrap();
        conn.execute(
            "UPDATE messages SET is_deleted = 1 WHERE id = (SELECT MIN(id) FROM messages)",
            [],
        )
        .unwrap();
    }

    let bytes = snapshot_bytes(&app).await;
    let dump = tempfile::tempdir().unwrap();
    let path = dump.path().join("backup.db");
    std::fs::write(&path, &bytes).unwrap();
    let conn = wormail::db::open_readonly(&path).unwrap();
    let residue: i64 = conn
        .query_row("SELECT COUNT(*) FROM messages WHERE is_deleted = 1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(residue, 0, "备份里不应有软删除残留");
    let total: i64 = conn
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .unwrap();
    assert_eq!(total, 1, "只应导出可见的 1 封邮件");
}

/// 恢复老备份时，备份里的软删除残留也不应被带进新库。
#[tokio::test]
async fn restore_purges_soft_deleted_residue_from_old_backup() {
    let app1 = new_app();
    let account_id = create_account(&app1, "old@example.com").await;
    let inbox = inbox_id(&app1, account_id).await;
    let files_dir = tempfile::tempdir().unwrap();
    for (name, id) in [("a.eml", "a"), ("b.eml", "b")] {
        let p = write_eml(
            files_dir.path(),
            name,
            &simple_eml(id, "正文", Some(&format!("old-{id}@example.com"))),
        );
        let (_, task) = send(
            &app1,
            "POST",
            "/api/import/files",
            Some(json!({
                "account_id": account_id, "folder_id": inbox,
                "paths": [p.display().to_string()]
            })),
        )
        .await;
        wait_task(&app1, task["id"].as_str().unwrap()).await;
    }
    let bytes = snapshot_bytes(&app1).await;

    // 把备份改成「老版本产物」：一封邮件带 is_deleted = 1
    let dump = tempfile::tempdir().unwrap();
    let path = dump.path().join("old-backup.db");
    std::fs::write(&path, &bytes).unwrap();
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute(
            "UPDATE messages SET is_deleted = 1 WHERE id = (SELECT MIN(id) FROM messages)",
            [],
        )
        .unwrap();
        conn.execute_batch("VACUUM").unwrap();
    }
    let backup = std::fs::read(&path).unwrap();

    let app2 = new_app();
    let summary = inspect_backup(&app2, &backup).await;
    apply_backup(&app2, summary["token"].as_str().unwrap()).await;

    let conn = app2.state.db.lock().unwrap();
    let residue: i64 = conn
        .query_row("SELECT COUNT(*) FROM messages WHERE is_deleted = 1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(residue, 0, "恢复后不应保留软删除残留");
    let total: i64 = conn
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .unwrap();
    assert_eq!(total, 1, "只应保留备份中可见的邮件");
}

#[tokio::test]
async fn delete_moves_to_trash_then_permanently_deletes() {
    let app = new_app();
    let account_id = create_account(&app, "trashflow@example.com").await;
    let inbox = inbox_id(&app, account_id).await;

    let files_dir = tempfile::tempdir().unwrap();
    let mail = write_eml(files_dir.path(), "d.eml", &simple_eml("待删邮件", "x", Some("trash-1@example.com")));
    let (_, task) = send(
        &app,
        "POST",
        "/api/import/files",
        Some(json!({
            "account_id": account_id, "folder_id": inbox,
            "paths": [mail.display().to_string()]
        })),
    )
    .await;
    wait_task(&app, task["id"].as_str().unwrap()).await;

    let (_, page) = send(&app, "GET", &format!("/api/messages?folder_id={inbox}"), None).await;
    let message = page["items"][0].clone();
    let message_id = message["id"].as_i64().unwrap();
    let message_key = message["message_id"].as_str().unwrap().to_string();

    // 第一次删除：移入废件箱
    let (status, value) = send(&app, "DELETE", &format!("/api/messages/{message_id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{value}");
    assert_eq!(value["moved_to_trash"], true);

    let (_, folders) = send(&app, "GET", &format!("/api/accounts/{account_id}/folders"), None).await;
    let trash = folders
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["type"] == "trash")
        .unwrap()
        .clone();
    assert_eq!(trash["total_count"], 1);
    let (_, page) = send(&app, "GET", &format!("/api/messages?folder_id={}", trash["id"]), None).await;
    assert_eq!(page["total"], 1);

    // 模拟这封邮件来自 POP3：写入 UIDL 映射
    {
        let conn = app.state.db.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO pop3_uids (account_id, uid, message_id) VALUES (?1, ?2, ?3)",
            rusqlite::params![account_id, "UID-TEST-1", message_key],
        )
        .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO pop3_seen (account_id, uid) VALUES (?1, ?2)",
            rusqlite::params![account_id, "UID-TEST-1"],
        )
        .unwrap();
    }

    // 废件箱内再删：彻底删除 + 清 UIDL
    let (status, value) = send(&app, "DELETE", &format!("/api/messages/{message_id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{value}");
    assert_eq!(value["permanent"], true);

    let (_, page) = send(&app, "GET", &format!("/api/messages?folder_id={}", trash["id"]), None).await;
    assert_eq!(page["total"], 0);

    let conn = app.state.db.lock().unwrap();
    let seen: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pop3_seen WHERE account_id = ?1 AND uid = ?2",
            rusqlite::params![account_id, "UID-TEST-1"],
            |r| r.get(0),
        )
        .unwrap();
    let mapped: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pop3_uids WHERE account_id = ?1",
            rusqlite::params![account_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(seen, 0, "删除后应清掉 UIDL，便于下次重新收取");
    assert_eq!(mapped, 0);
}

#[tokio::test]
async fn settings_roundtrip_and_search() {
    let app = new_app();
    let (status, value) = send(
        &app,
        "PUT",
        "/api/settings",
        Some(json!({ "theme": "dark", "page_size": "50" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["theme"], "dark");

    let (status, value) = send(&app, "GET", "/api/settings", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["page_size"], "50");

    // 搜索
    let account_id = create_account(&app, "search@example.com").await;
    let folder_id = inbox_id(&app, account_id).await;
    let files_dir = tempfile::tempdir().unwrap();
    let p1 = write_eml(files_dir.path(), "s1.eml", &simple_eml("项目周报", "本周完成", Some("s1@example.com")));
    let p2 = write_eml(files_dir.path(), "s2.eml", &simple_eml("账单", "水电费", Some("s2@example.com")));
    let (_, task) = send(
        &app,
        "POST",
        "/api/import/files",
        Some(json!({
            "account_id": account_id, "folder_id": folder_id,
            "paths": [p1.display().to_string(), p2.display().to_string()]
        })),
    )
    .await;
    wait_task(&app, task["id"].as_str().unwrap()).await;

    let (_, page) = send(
        &app,
        "GET",
        &format!("/api/messages?folder_id={folder_id}&search=%E5%91%A8%E6%8A%A5"),
        None,
    )
    .await;
    assert_eq!(page["total"], 1);
    assert_eq!(page["items"][0]["subject"], "项目周报");
}

#[tokio::test]
async fn invalid_inputs_are_rejected() {
    let app = new_app();

    // 非法协议
    let (status, _) = send(
        &app,
        "POST",
        "/api/accounts",
        Some(json!({ "email_address": "x@example.com", "protocol": "smtp" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 空邮箱
    let (status, _) = send(
        &app,
        "POST",
        "/api/accounts",
        Some(json!({ "email_address": "  ", "protocol": "local" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 不存在的账户文件夹
    let (status, _) = send(&app, "GET", "/api/accounts/9999/folders", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 不存在的任务
    let (status, _) = send(&app, "GET", "/api/tasks/nope", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 导入到不匹配的账户/文件夹组合
    let account_id = create_account(&app, "mismatch@example.com").await;
    let other_id = create_account(&app, "other@example.com").await;
    let folder_id = create_folder(&app, other_id, "别人的收件箱").await;
    let files_dir = tempfile::tempdir().unwrap();
    let p = write_eml(files_dir.path(), "m.eml", &simple_eml("M", "m", Some("m@example.com")));
    let (status, _) = send(
        &app,
        "POST",
        "/api/import/files",
        Some(json!({
            "account_id": account_id, "folder_id": folder_id,
            "paths": [p.display().to_string()]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 非法文件夹删除模式
    let (status, _) = send(&app, "DELETE", &format!("/api/folders/{folder_id}?mode=explode"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn frontend_is_served() {
    let app = new_app();
    let (status, bytes, content_type) = send_raw(&app, "/").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("text/html"));
    assert!(String::from_utf8_lossy(&bytes).contains("wormail"));

    let (status, _, content_type) = send_raw(&app, "/app.js").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("javascript"));

    let (status, _, _) = send_raw(&app, "/missing-file.js").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------- 通讯录

#[tokio::test]
async fn contacts_crud_suggest_and_delete() {
    let app = new_app();

    // 手工新建（带显示名）
    let (status, created) = send(
        &app,
        "POST",
        "/api/contacts",
        Some(json!({ "email": "Zhang.San@Example.com", "name": "张三" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "创建联系人失败: {created}");
    assert_eq!(created["email"], "Zhang.San@Example.com");
    assert_eq!(created["name"], "张三");
    assert_eq!(created["is_auto"], false);
    let id = created["id"].as_i64().unwrap();

    // 邮箱重复（大小写不敏感）应拒绝
    let (status, err) = send(
        &app,
        "POST",
        "/api/contacts",
        Some(json!({ "email": "zhang.san@example.com" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "重复邮箱未被拒绝: {err}");
    assert!(err["error"].as_str().unwrap().contains("已经"));

    // 不写名字时，从邮箱本地部分猜名字：li.si → li si
    let (status, derived) = send(
        &app,
        "POST",
        "/api/contacts",
        Some(json!({ "email": "li.si@example.com" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{derived}");
    assert_eq!(derived["name"], "li si");

    // 列表 / 搜索
    let (_, all) = send(&app, "GET", "/api/contacts", None).await;
    assert_eq!(all.as_array().unwrap().len(), 2);
    let (_, filtered) = send(&app, "GET", "/api/contacts?search=li", None).await;
    let filtered = filtered.as_array().unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0]["email"], "li.si@example.com");

    // 自动补全：名字前缀优先
    let (status, suggested) = send(&app, "GET", "/api/contacts/suggest?q=张", None).await;
    assert_eq!(status, StatusCode::OK);
    let suggested = suggested.as_array().unwrap();
    assert_eq!(suggested.len(), 1);
    assert_eq!(suggested[0]["email"], "Zhang.San@Example.com");
    let (_, none) = send(&app, "GET", "/api/contacts/suggest?q=不存在", None).await;
    assert_eq!(none.as_array().unwrap().len(), 0);

    // 修改
    let (status, updated) = send(
        &app,
        "PUT",
        &format!("/api/contacts/{id}"),
        Some(json!({ "email": "zhangsan@example.com", "name": "张三丰" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "更新失败: {updated}");
    assert_eq!(updated["name"], "张三丰");
    assert_eq!(updated["email"], "zhangsan@example.com");

    // 删除
    let (status, _) = send(&app, "DELETE", &format!("/api/contacts/{id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send(&app, "DELETE", &format!("/api/contacts/{id}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, all) = send(&app, "GET", "/api/contacts", None).await;
    assert_eq!(all.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn contacts_auto_collected_from_import_and_respect_toggle() {
    let app = new_app();
    let account_id = create_account(&app, "me@local.test").await;
    let folder_id = inbox_id(&app, account_id).await;

    let files_dir = tempfile::tempdir().unwrap();
    let f1 = write_eml(files_dir.path(), "01.eml", &simple_eml("来信", "正文", Some("contact-1@example.com")));

    let (_, task) = send(
        &app,
        "POST",
        "/api/import/files",
        Some(json!({ "account_id": account_id, "folder_id": folder_id, "paths": [f1.display().to_string()] })),
    )
    .await;
    let done = wait_task(&app, task["id"].as_str().unwrap()).await;
    assert_eq!(done["status"], "done", "{done}");

    // simple_eml: From 张三 <zhangsan@example.com>, To lisi / wangwu
    let (_, contacts) = send(&app, "GET", "/api/contacts", None).await;
    let contacts = contacts.as_array().unwrap();
    let emails: Vec<&str> = contacts.iter().map(|c| c["email"].as_str().unwrap()).collect();
    assert!(emails.contains(&"zhangsan@example.com"), "未收集发件人: {emails:?}");
    assert!(emails.contains(&"lisi@example.com"), "未收集收件人: {emails:?}");
    assert!(emails.contains(&"wangwu@example.com"), "未收集收件人: {emails:?}");
    // 自己的地址不应被收集
    assert!(!emails.contains(&"me@local.test"), "不应收集本机账户地址: {emails:?}");
    let sender = contacts.iter().find(|c| c["email"] == "zhangsan@example.com").unwrap();
    assert_eq!(sender["name"], "张三");
    assert_eq!(sender["is_auto"], true);
    let rcpt = contacts.iter().find(|c| c["email"] == "lisi@example.com").unwrap();
    assert_eq!(rcpt["name"], "lisi");

    // 用户改过名字后，再收集不应覆盖
    let (_, edited) = send(
        &app,
        "PUT",
        &format!("/api/contacts/{}", sender["id"]),
        Some(json!({ "email": "zhangsan@example.com", "name": "老张" })),
    )
    .await;
    assert_eq!(edited["is_auto"], false);
    let f2 = write_eml(
        files_dir.path(),
        "02.eml",
        &simple_eml("再来一封", "正文", Some("contact-2@example.com")),
    );
    let (_, task) = send(
        &app,
        "POST",
        "/api/import/files",
        Some(json!({ "account_id": account_id, "folder_id": folder_id, "paths": [f2.display().to_string()] })),
    )
    .await;
    wait_task(&app, task["id"].as_str().unwrap()).await;
    let (_, contacts) = send(&app, "GET", "/api/contacts", None).await;
    let sender = contacts
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["email"] == "zhangsan@example.com")
        .unwrap()
        .clone();
    assert_eq!(sender["name"], "老张", "自动收集不应覆盖用户改过的名字");

    // 但邮件头里的真实显示名应能替换掉之前从邮箱猜出来的名字
    let mut renamed = simple_eml("李四来信", "正文", Some("contact-2b@example.com"));
    renamed = String::from_utf8(renamed)
        .unwrap()
        .replace("From: 张三 <zhangsan@example.com>", "From: 李四 <lisi@example.com>")
        .into_bytes();
    let f2b = write_eml(files_dir.path(), "02b.eml", &renamed);
    let (_, task) = send(
        &app,
        "POST",
        "/api/import/files",
        Some(json!({ "account_id": account_id, "folder_id": folder_id, "paths": [f2b.display().to_string()] })),
    )
    .await;
    wait_task(&app, task["id"].as_str().unwrap()).await;
    let (_, contacts) = send(&app, "GET", "/api/contacts", None).await;
    let lisi = contacts
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["email"] == "lisi@example.com")
        .unwrap()
        .clone();
    assert_eq!(lisi["name"], "李四", "可信显示名应覆盖自动猜出的名字");

    // 关闭自动收集后，新地址不再入库
    let (status, _) = send(
        &app,
        "PUT",
        "/api/settings",
        Some(json!({ "contacts_auto_collect": "0" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let mut eml = simple_eml("第三封", "正文", Some("contact-3@example.com"));
    let text = String::from_utf8(eml).unwrap().replace("lisi@example.com, wangwu@example.com", "newbie@example.com");
    eml = text.into_bytes();
    let f3 = write_eml(files_dir.path(), "03.eml", &eml);
    let (_, task) = send(
        &app,
        "POST",
        "/api/import/files",
        Some(json!({ "account_id": account_id, "folder_id": folder_id, "paths": [f3.display().to_string()] })),
    )
    .await;
    wait_task(&app, task["id"].as_str().unwrap()).await;
    let (_, contacts) = send(&app, "GET", "/api/contacts", None).await;
    let emails: Vec<&str> = contacts
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["email"].as_str().unwrap())
        .collect();
    assert!(!emails.contains(&"newbie@example.com"), "关闭后不应再收集: {emails:?}");

    // 打开后可通过 backfill 从历史邮件补收
    send(&app, "PUT", "/api/settings", Some(json!({ "contacts_auto_collect": "1" }))).await;
    let (status, result) = send(&app, "POST", "/api/contacts/backfill", None).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert!(result["collected"].as_i64().unwrap() > 0);
    let (_, contacts) = send(&app, "GET", "/api/contacts", None).await;
    let emails: Vec<&str> = contacts
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["email"].as_str().unwrap())
        .collect();
    assert!(emails.contains(&"newbie@example.com"), "backfill 未补收: {emails:?}");
}

#[tokio::test]
async fn contact_groups_crud_assign_and_delete_keeps_contacts() {
    let app = new_app();

    // 建两个分组
    let (status, work) = send(&app, "POST", "/api/contact-groups", Some(json!({ "name": "同事" }))).await;
    assert_eq!(status, StatusCode::OK, "创建分组失败: {work}");
    let work_id = work["id"].as_i64().unwrap();
    assert_eq!(work["contact_count"], 0);

    let (_, family) = send(&app, "POST", "/api/contact-groups", Some(json!({ "name": "家人" }))).await;

    // 重名（大小写/空格）应拒绝
    let (status, err) = send(&app, "POST", "/api/contact-groups", Some(json!({ "name": " 同事 " }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert!(err["error"].as_str().unwrap().contains("同名"));
    let (status, _) = send(&app, "POST", "/api/contact-groups", Some(json!({ "name": "   " }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 新建联系人时直接指定分组
    let (status, contact) = send(
        &app,
        "POST",
        "/api/contacts",
        Some(json!({ "email": "wang@example.com", "name": "小王", "group_id": work_id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{contact}");
    let contact_id = contact["id"].as_i64().unwrap();
    assert_eq!(contact["group_id"], work_id);
    assert_eq!(contact["group_name"], "同事");

    // 再建一个未分组联系人，然后移动
    let (_, other) = send(&app, "POST", "/api/contacts", Some(json!({ "email": "li@example.com" }))).await;
    let other_id = other["id"].as_i64().unwrap();
    assert!(other["group_id"].is_null());

    let (status, moved) = send(
        &app,
        "PUT",
        &format!("/api/contacts/{other_id}/group"),
        Some(json!({ "group_id": family["id"] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(moved["group_name"], "家人");

    // 分组计数
    let (_, groups) = send(&app, "GET", "/api/contact-groups", None).await;
    let groups = groups.as_array().unwrap();
    assert_eq!(groups.len(), 2);
    let work_group = groups.iter().find(|g| g["id"] == work_id).unwrap();
    assert_eq!(work_group["contact_count"], 1);

    // 重命名
    let (status, renamed) = send(
        &app,
        "PUT",
        &format!("/api/contact-groups/{work_id}"),
        Some(json!({ "name": "同事与伙伴" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{renamed}");
    assert_eq!(renamed["name"], "同事与伙伴");

    // 删除分组：联系人保留，变成未分组
    let (status, _) = send(&app, "DELETE", &format!("/api/contact-groups/{work_id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, contacts) = send(&app, "GET", "/api/contacts", None).await;
    let contacts = contacts.as_array().unwrap();
    assert_eq!(contacts.len(), 2, "删除分组不应删除联系人");
    let wang = contacts.iter().find(|c| c["id"] == contact_id).unwrap();
    assert!(wang["group_id"].is_null(), "分组删除后应变为未分组: {wang}");
    assert!(wang["group_name"].is_null());

    // 移回未分组
    let (status, cleared) = send(
        &app,
        "PUT",
        &format!("/api/contacts/{other_id}/group"),
        Some(json!({ "group_id": null })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(cleared["group_id"].is_null());

    // 分组不存在时赋值应报错（外键约束）
    let (status, _) = send(
        &app,
        "PUT",
        &format!("/api/contacts/{other_id}/group"),
        Some(json!({ "group_id": 999999 })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

// ---------------------------------------------------------------- 全量备份 / 安全副本 / zip 导出

async fn post_raw(app: &TestApp, uri: &str) -> (StatusCode, Vec<u8>, u64, String) {
    let request = Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{}"))
        .unwrap();
    let response = app.app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let content_length = response
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let disposition = response
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .map(|v| v.to_str().unwrap_or("").to_string())
        .unwrap_or_default();
    let bytes = response.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, bytes, content_length, disposition)
}

async fn get_raw_with_headers(app: &TestApp, uri: &str) -> (StatusCode, Vec<u8>, String, String) {
    let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
    let response = app.app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .map(|v| v.to_str().unwrap_or("").to_string())
        .unwrap_or_default();
    let disposition = response
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .map(|v| v.to_str().unwrap_or("").to_string())
        .unwrap_or_default();
    let bytes = response.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, bytes, content_type, disposition)
}

async fn snapshot_bytes(app: &TestApp) -> Vec<u8> {
    let (status, bytes, content_length, disposition) = post_raw(app, "/api/export/snapshot").await;
    assert_eq!(status, StatusCode::OK, "导出快照失败");
    assert_eq!(content_length, bytes.len() as u64, "Content-Length 应与文件大小一致");
    assert!(disposition.contains("wormail-backup.db"), "缺少下载文件名: {disposition}");
    assert!(bytes.starts_with(b"SQLite format 3\0"), "快照不是 SQLite 文件");
    bytes
}

async fn inspect_backup(app: &TestApp, bytes: &[u8]) -> Value {
    let (status, value) = send_multipart(
        app,
        "/api/import/backup/inspect",
        vec![("file".to_string(), Some("backup.db".to_string()), bytes.to_vec())],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "备份预览失败: {value}");
    value
}

async fn apply_backup(app: &TestApp, token: &str) -> Value {
    let (status, value) = send(
        app,
        "POST",
        "/api/import/backup/apply",
        Some(json!({ "token": token })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "恢复失败: {value}");
    value
}

#[tokio::test]
async fn large_backup_upload_is_not_rejected_by_body_limit() {
    // 回归：备份上传曾继承全局 64MB body limit，1.3G 这类大备份上传会被 413 拒绝，
    // 前端表现为「无法读取备份」。这里发一个刚超过 64MB 的请求体，确认不再撞上限。
    // 内容不是合法 SQLite，所以预期是业务层的 400，而不是 413。
    let app = new_app();
    let size = 64 * 1024 * 1024 + 64 * 1024;
    let payload = vec![0u8; size];
    let (status, value) = send_multipart(
        &app,
        "/api/import/backup/inspect",
        vec![("file".to_string(), Some("big.db".to_string()), payload)],
    )
    .await;
    assert_ne!(
        status,
        StatusCode::PAYLOAD_TOO_LARGE,
        "大备份不应再被 body limit 拒绝: {value}"
    );
    assert_eq!(status, StatusCode::BAD_REQUEST, "非 SQLite 文件应是业务层 400: {value}");
    let message = value["error"].as_str().unwrap_or_default();
    assert!(
        !message.contains("length limit") && !message.contains("Payload Too Large"),
        "不应出现 body limit 报错: {message}"
    );
}

async fn account_emails(app: &TestApp) -> Vec<String> {
    let (_, accounts) = send(app, "GET", "/api/accounts", None).await;
    accounts
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["email_address"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn full_snapshot_includes_contacts_and_restores_on_another_machine() {
    let app = new_app();
    let account_id = create_account(&app, "snap@example.com").await;
    let folder_id = inbox_id(&app, account_id).await;

    let files_dir = tempfile::tempdir().unwrap();
    let p = write_eml(files_dir.path(), "a.eml", &simple_eml("快照", "正文", Some("snap-1@example.com")));
    let (_, task) = send(
        &app,
        "POST",
        "/api/import/files",
        Some(json!({ "account_id": account_id, "folder_id": folder_id, "paths": [p.display().to_string()] })),
    )
    .await;
    wait_task(&app, task["id"].as_str().unwrap()).await;

    // 手工建一个分组，验证分组也在快照里
    send(&app, "POST", "/api/contact-groups", Some(json!({ "name": "同事" }))).await;

    let bytes = snapshot_bytes(&app).await;

    // 另一台机器（不同 crypto.key）先预览备份内容
    let app2 = new_app();
    let summary = inspect_backup(&app2, &bytes).await;
    assert_eq!(summary["account_count"], 1);
    assert_eq!(summary["journal_mode"], "delete", "应用导出的快照不应是 WAL 模式");
    assert_eq!(summary["has_contacts"], true);
    assert_eq!(summary["has_contact_groups"], true);
    assert_eq!(summary["folder_count"], 4, "四个系统文件夹应都在: {summary}");
    assert_eq!(summary["message_count"], 1);
    assert_eq!(summary["contact_group_count"], 1);
    // 发件人 + 两个收件人，自己地址不收集
    assert_eq!(summary["contact_count"], 3, "通讯录应随全量快照导出: {summary}");

    apply_backup(&app2, summary["token"].as_str().unwrap()).await;
    assert_eq!(account_emails(&app2).await, vec!["snap@example.com"]);
    let (_, contacts) = send(&app2, "GET", "/api/contacts", None).await;
    assert_eq!(contacts.as_array().unwrap().len(), 3);
    let (_, groups) = send(&app2, "GET", "/api/contact-groups", None).await;
    assert_eq!(groups.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn restore_clears_undecryptable_passwords_and_undo_works_both_ways() {
    // 机器 A：账户带密码
    let app1 = new_app();
    create_account(&app1, "pw@example.com").await;
    let bytes = snapshot_bytes(&app1).await;

    // 机器 B：已有别的数据，恢复到 A 的备份
    let app2 = new_app();
    create_account(&app2, "local-only@example.com").await;

    let summary = inspect_backup(&app2, &bytes).await;
    let value = apply_backup(&app2, summary["token"].as_str().unwrap()).await;

    // 密码密文解不开 → 清空并明确告诉用户要重填
    let required = value["password_required"].as_array().unwrap();
    assert_eq!(required.len(), 1, "应提示 1 个账户需要重填密码: {value}");
    assert_eq!(required[0], "pw@example.com");
    let (_, accounts) = send(&app2, "GET", "/api/accounts", None).await;
    assert_eq!(accounts[0]["has_password"], false, "解不开的密码应被清空");

    // 恢复前已生成安全副本
    let (status, point) = send(&app2, "GET", "/api/backups/restore-point", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(point["exists"], true);
    assert!(point["size_bytes"].as_u64().unwrap() > 0);

    // 一键撤销：回到恢复前的状态
    let (status, value) = send(&app2, "POST", "/api/backups/undo", None).await;
    assert_eq!(status, StatusCode::OK, "撤销失败: {value}");
    assert_eq!(account_emails(&app2).await, vec!["local-only@example.com"]);

    // 撤销后槽位保存的是「撤销前」的状态，可以再切回去
    let (_, point) = send(&app2, "GET", "/api/backups/restore-point", None).await;
    assert_eq!(point["exists"], true);
    let (status, _) = send(&app2, "POST", "/api/backups/undo", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(account_emails(&app2).await, vec!["pw@example.com"]);
}

#[tokio::test]
async fn folder_export_zip_contains_only_direct_messages() {
    let app = new_app();
    let account_id = create_account(&app, "zip@example.com").await;
    let inbox = inbox_id(&app, account_id).await;

    let files_dir = tempfile::tempdir().unwrap();
    let p1 = write_eml(files_dir.path(), "1.eml", &simple_eml("第一封", "a", Some("zip-1@example.com")));
    let p2 = write_eml(files_dir.path(), "2.eml", &simple_eml("第二封", "b", Some("zip-2@example.com")));
    let (_, task) = send(
        &app,
        "POST",
        "/api/import/files",
        Some(json!({
            "account_id": account_id, "folder_id": inbox,
            "paths": [p1.display().to_string(), p2.display().to_string()]
        })),
    )
    .await;
    wait_task(&app, task["id"].as_str().unwrap()).await;

    // 子文件夹里的邮件不应该被导出
    let (_, child) = send(
        &app,
        "POST",
        "/api/folders",
        Some(json!({ "account_id": account_id, "name": "子文件夹", "type": "custom", "parent_id": inbox })),
    )
    .await;
    let child_id = child["id"].as_i64().unwrap();
    let p3 = write_eml(files_dir.path(), "3.eml", &simple_eml("子文件夹邮件", "c", Some("zip-3@example.com")));
    let (_, task) = send(
        &app,
        "POST",
        "/api/import/files",
        Some(json!({ "account_id": account_id, "folder_id": child_id, "paths": [p3.display().to_string()] })),
    )
    .await;
    wait_task(&app, task["id"].as_str().unwrap()).await;

    let (status, bytes, content_type, disposition) =
        get_raw_with_headers(&app, &format!("/api/folders/{inbox}/export.zip")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_type, "application/zip");
    assert!(disposition.contains(".zip"), "缺少下载文件名: {disposition}");
    assert!(disposition.contains("zip@example.com"), "文件名应含账户: {disposition}");
    assert!(bytes.starts_with(b"PK"), "不是 zip 文件");

    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("解析 zip 失败");
    assert_eq!(archive.len(), 2, "只应包含当前文件夹本级的 2 封邮件");
    let mut names = Vec::new();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).unwrap();
        names.push(file.name().to_string());
        let mut content = String::new();
        use std::io::Read as _;
        file.read_to_string(&mut content).unwrap();
        assert!(content.contains("Subject:"), "zip 内应是 .eml 原文");
    }
    assert!(names.iter().all(|name| name.ends_with(".eml")), "{names:?}");
}

#[tokio::test]
async fn empty_backup_is_refused_without_explicit_confirmation() {
    let app = new_app();
    create_account(&app, "keep-me@example.com").await;

    // 一个没有任何账户的“空备份”
    let empty_app = new_app();
    let bytes = snapshot_bytes(&empty_app).await;
    let summary = inspect_backup(&app, &bytes).await;
    assert_eq!(summary["account_count"], 0);
    let token = summary["token"].as_str().unwrap().to_string();

    // 默认拒绝：不允许空库覆盖
    let (status, value) = send(
        &app,
        "POST",
        "/api/import/backup/apply",
        Some(json!({ "token": token })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "空备份应被拒绝: {value}");
    assert_eq!(account_emails(&app).await, vec!["keep-me@example.com"]);

    // 显式允许后才会恢复成空库
    let (status, value) = send(
        &app,
        "POST",
        "/api/import/backup/apply",
        Some(json!({ "token": token, "allow_empty": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    assert!(account_emails(&app).await.is_empty());
}

#[tokio::test]
async fn account_health_is_recorded_after_connection_test() {
    let app = new_app();

    // 本地账户：测试直接成功，应记录 last_ok_at
    let ok_id = create_account(&app, "health@example.com").await;
    let (status, value) = send(&app, "POST", &format!("/api/accounts/{ok_id}/test"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["ok"], true);
    let (_, accounts) = send(&app, "GET", "/api/accounts", None).await;
    let account = accounts
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == ok_id)
        .unwrap();
    assert!(account["last_ok_at"].as_i64().unwrap() > 0, "{account}");
    assert!(account["last_error"].is_null());

    // 连不上的 IMAP 账户：应记录 network 类错误，并给出建议
    let (_, created) = send(
        &app,
        "POST",
        "/api/accounts",
        Some(json!({
            "email_address": "bad@example.com",
            "protocol": "imap",
            "incoming_host": "127.0.0.1",
            "incoming_port": 1,
            "incoming_ssl": false,
            "username": "bad",
            "password": "x"
        })),
    )
    .await;
    let bad_id = created["id"].as_i64().unwrap();
    let (status, value) = send(&app, "POST", &format!("/api/accounts/{bad_id}/test"), None).await;
    assert_eq!(status, StatusCode::OK, "{value}");
    assert_eq!(value["ok"], false);
    assert_eq!(value["incoming"]["kind"], "network", "{value}");
    assert!(!value["advice"].as_str().unwrap().is_empty());

    let (_, accounts) = send(&app, "GET", "/api/accounts", None).await;
    let account = accounts
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == bad_id)
        .unwrap();
    assert_eq!(account["last_error_kind"], "network", "{account}");
    assert!(!account["last_error"].as_str().unwrap().is_empty());
    assert!(account["last_error_at"].as_i64().unwrap() > 0);
}

// ---------------------------------------------------------------- 鉴权

/// 带 Cookie 的通用请求：返回 (状态码, JSON, Set-Cookie, Location)
async fn request_with_cookie(
    app: &TestApp,
    method: &str,
    uri: &str,
    body: Option<Value>,
    cookie: Option<&str>,
) -> (StatusCode, Value, Option<String>, Option<String>) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    let request = builder
        .body(Body::from(
            body.map(|b| b.to_string()).unwrap_or_else(|| "{}".to_string()),
        ))
        .unwrap();
    let response = app.app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let set_cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .map(|v| v.to_str().unwrap_or("").to_string());
    let location = response
        .headers()
        .get(header::LOCATION)
        .map(|v| v.to_str().unwrap_or("").to_string());
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    (status, value, set_cookie, location)
}

/// 托盘「重置访问密码」：清掉密码与会话，界面回到「设置密码」状态。
/// 新邮件 SSE：连接返回 text/event-stream，事件广播能被订阅者收到。
#[tokio::test]
async fn mail_events_sse_stream_and_broadcast() {
    let app = new_app();

    let request = Request::builder()
        .uri("/api/events")
        .body(Body::empty())
        .unwrap();
    let response = app.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    assert!(
        content_type.starts_with("text/event-stream"),
        "content-type: {content_type}"
    );

    // 广播：手动模拟一次收取完成
    let mut receiver = app.state.events.subscribe();
    app.state
        .publish(wormail::events::MailEvent::synced(1, 3, 2, 0));
    let event = receiver.recv().await.expect("应收到事件");
    assert_eq!(event.kind, "sync");
    assert_eq!(event.inserted, 3);
    assert_eq!(event.skipped, 2);
}

/// /api/config：设置页「当前配置」用的信息。
#[tokio::test]
async fn config_endpoint_reports_paths_and_sources() {
    let app = new_app();
    let (status, value) = send(&app, "GET", "/api/config", None).await;
    assert_eq!(status, StatusCode::OK, "{value}");

    assert!(value["data_dir"].as_str().unwrap_or_default().len() > 0, "{value}");
    assert!(
        value["data_dir_source"].as_str().unwrap_or_default().len() > 0,
        "来源说明不能为空: {value}"
    );
    assert!(
        value["log_path"].as_str().unwrap_or_default().ends_with("server.log"),
        "{value}"
    );
    assert_eq!(value["version"], env!("WORMAIL_VERSION"));
    assert!(value["bind"].as_str().unwrap_or_default().contains(':'));
    assert!(value["lan_ips"].is_array(), "{value}");
    assert!(value["platform"].as_str().unwrap_or_default().len() > 0);

    // 指定一个不存在的网卡 IP：不应该 500，只是回落到默认地址
    let (status, bytes, content_type, _) =
        get_raw_with_headers(&app, "/api/qr.svg?ip=10.255.255.254").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("image/svg+xml"));
    assert!(String::from_utf8_lossy(&bytes).contains("<svg"));
}

/// 手机访问二维码：SVG 接口 + 扫码页面。
#[tokio::test]
async fn qr_svg_and_page_are_served() {
    let app = new_app();

    let (status, bytes, content_type, _) = get_raw_with_headers(&app, "/api/qr.svg").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("image/svg+xml"), "content-type: {content_type}");
    let svg = String::from_utf8_lossy(&bytes);
    assert!(svg.contains("<svg"), "应返回 SVG: {}", &svg[..svg.len().min(80)]);

    let (status, bytes, content_type, _) = get_raw_with_headers(&app, "/qr").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("text/html"), "content-type: {content_type}");
    let html = String::from_utf8_lossy(&bytes);
    assert!(html.contains("<svg"), "页面里应内嵌二维码");
    assert!(html.contains("http://127.0.0.1:"), "应显示访问地址: {html}");

    // /api/auth/state 要带上手机使用的地址，前端据此展示
    let (_, state) = send(&app, "GET", "/api/auth/state", None).await;
    assert!(
        state["share_url"].as_str().unwrap_or_default().starts_with("http://"),
        "{state}"
    );
}

#[tokio::test]
async fn tray_reset_password_clears_password_and_sessions() {
    let app = new_app();

    let (status, value, set_cookie, _) = request_with_cookie(
        &app,
        "POST",
        "/api/auth/password",
        Some(json!({ "password": "first-pass-1" })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "设置密码失败: {value}");
    let session = set_cookie
        .expect("应返回会话 Cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string();

    // 有密码时未带会话会被拦
    let (status, _) = send(&app, "GET", "/api/accounts", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 托盘里点「重置访问密码」
    wormail::api::auth::reset_password(&app.state).expect("重置密码");

    let (_, state) = send(&app, "GET", "/api/auth/state", None).await;
    assert_eq!(state["enabled"], false, "重置后应回到未设置密码状态");

    // 会话表已被清空
    {
        let conn = app.state.db.lock().unwrap();
        let sessions: i64 = conn
            .query_row("SELECT COUNT(*) FROM auth_sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(sessions, 0, "重置密码应清空所有会话");
    }
    let _ = &session;

    // 重置后没有密码：不带 Cookie 也能访问
    let (status, _) = send(&app, "GET", "/api/accounts", None).await;
    assert_eq!(status, StatusCode::OK);

    // 可以重新设置密码
    let (status, value, _, _) = request_with_cookie(
        &app,
        "POST",
        "/api/auth/password",
        Some(json!({ "password": "second-pass-2" })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重新设置密码失败: {value}");
}

#[tokio::test]
async fn auth_password_then_login_and_logout() {
    let app = new_app();

    // 没有设置密码时，一切照旧（兼容本机老用法 / 老测试）
    let (status, state) = send(&app, "GET", "/api/auth/state", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(state["enabled"], false);
    let (status, _) = send(&app, "GET", "/api/accounts", None).await;
    assert_eq!(status, StatusCode::OK);

    // 首次设置密码：不需要旧密码，并自动登录
    let (status, value, set_cookie, _) = request_with_cookie(
        &app,
        "POST",
        "/api/auth/password",
        Some(json!({ "password": "s3cret-pass" })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "设置密码失败: {value}");
    let cookie = set_cookie.expect("应返回会话 Cookie");
    assert!(cookie.contains("wormail_session="), "{cookie}");
    let session = cookie.split(';').next().unwrap().to_string();

    // 未登录：API 401，页面跳登录页
    let (status, _) = send(&app, "GET", "/api/accounts", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _, location) = request_with_cookie(&app, "GET", "/", None, None).await;
    assert!(status.is_redirection(), "页面应跳转: {status}");
    assert_eq!(location.as_deref(), Some("/login"));

    // 登录页公开可访问
    let request = Request::builder().uri("/login").body(Body::empty()).unwrap();
    let response = app.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    // 密码错误 → 401
    let (status, value, _, _) = request_with_cookie(
        &app,
        "POST",
        "/api/auth/login",
        Some(json!({ "password": "wrong" })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{value}");

    // 密码正确 → 拿到新 Cookie，可访问 API 和首页
    let (status, _, set_cookie, _) = request_with_cookie(
        &app,
        "POST",
        "/api/auth/login",
        Some(json!({ "password": "s3cret-pass" })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let login_cookie = set_cookie.unwrap();
    let login_session = login_cookie.split(';').next().unwrap().to_string();
    let (status, ..) = request_with_cookie(&app, "GET", "/api/accounts", None, Some(&login_session)).await;
    assert_eq!(status, StatusCode::OK);
    let (status, ..) = request_with_cookie(&app, "GET", "/", None, Some(&login_session)).await;
    assert_eq!(status, StatusCode::OK);

    // 改密码必须带旧密码
    let (status, _, _, _) = request_with_cookie(
        &app,
        "POST",
        "/api/auth/password",
        Some(json!({ "old_password": "bad", "password": "another-pass" })),
        Some(&login_session),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, set_cookie, _) = request_with_cookie(
        &app,
        "POST",
        "/api/auth/password",
        Some(json!({ "old_password": "s3cret-pass", "password": "another-pass" })),
        Some(&login_session),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let new_session = set_cookie.unwrap().split(';').next().unwrap().to_string();

    // 换密码后旧会话失效
    let (status, ..) = request_with_cookie(&app, "GET", "/api/accounts", None, Some(&login_session)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "旧会话应失效");

    // 登出 → 会话失效
    let (status, _, set_cookie, _) =
        request_with_cookie(&app, "POST", "/api/auth/logout", Some(json!({})), Some(&new_session)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(set_cookie.unwrap().contains("Max-Age=0"));
    let (status, ..) = request_with_cookie(&app, "GET", "/api/accounts", None, Some(&new_session)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 关闭鉴权需要已登录 + 当前密码
    let (status, _, set_cookie, _) = request_with_cookie(
        &app,
        "POST",
        "/api/auth/login",
        Some(json!({ "password": "another-pass" })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let disable_session = set_cookie.unwrap().split(';').next().unwrap().to_string();
    let (status, ..) = request_with_cookie(
        &app,
        "POST",
        "/api/auth/password/disable",
        Some(json!({ "password": "another-pass" })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "未登录不能关闭鉴权");
    let (status, _, _, _) = request_with_cookie(
        &app,
        "POST",
        "/api/auth/password/disable",
        Some(json!({ "password": "another-pass" })),
        Some(&disable_session),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, state) = send(&app, "GET", "/api/auth/state", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(state["enabled"], false);
    let (status, _) = send(&app, "GET", "/api/accounts", None).await;
    assert_eq!(status, StatusCode::OK);
    // 关闭鉴权后的 Cookie 不再被接受（但也不会阻止访问）
    let _ = cookie;
}
