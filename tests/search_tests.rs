//! 全文搜索（FTS5 trigram）与范围/分组测试。

use std::sync::Arc;

use wormail::db::queries;
use wormail::models::{AccountInput, MessageQuery, NewMessage};
use wormail::AppState;

fn setup() -> (Arc<AppState>, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let state = AppState::new(dir.path()).expect("app state");
    (state, dir)
}

fn add_account(state: &AppState, email: &str) -> i64 {
    let conn = state.db.lock().unwrap();
    let input = AccountInput {
        email_address: email.to_string(),
        display_name: None,
        protocol: "local".to_string(),
        incoming_host: None,
        incoming_port: None,
        incoming_ssl: true,
        outgoing_host: None,
        outgoing_port: None,
        outgoing_ssl: true,
        username: None,
        password: None,
        is_active: true,
    };
    queries::create_account(&conn, &input, None).expect("create account")
}

fn add_folder(state: &AppState, account_id: i64, name: &str) -> i64 {
    let conn = state.db.lock().unwrap();
    queries::create_folder(&conn, account_id, name, "custom", None, None).expect("create folder")
}

#[allow(clippy::too_many_arguments)]
fn add_msg(
    state: &AppState,
    account_id: i64,
    folder_id: i64,
    uid: i64,
    subject: &str,
    from_addr: &str,
    body: &str,
) -> i64 {
    let conn = state.db.lock().unwrap();
    let message = NewMessage {
        account_id,
        folder_id,
        message_id: Some(format!("<{uid}@search.test>")),
        uid: Some(uid),
        subject: Some(subject.to_string()),
        from_addr: Some(from_addr.to_string()),
        from_name: Some("发件人".to_string()),
        to_addrs: "[]".to_string(),
        cc_addrs: "[]".to_string(),
        bcc_addrs: "[]".to_string(),
        date_sent: Some(uid),
        date_received: Some(uid),
        body_text: Some(body.to_string()),
        body_html: None,
        raw_content: b"raw".to_vec(),
        size_bytes: 3,
        has_attachments: false,
        is_read: false,
        is_starred: false,
        is_draft: false,
        source: "imap".to_string(),
    };
    queries::insert_message(&conn, &message).expect("insert message")
}

fn search(state: &AppState, query: MessageQuery) -> wormail::models::MessagePage {
    let conn = state.db.lock().unwrap();
    queries::list_messages(&conn, &query).expect("search")
}

fn query(search: &str, scope: &str, account_id: Option<i64>, folder_id: Option<i64>) -> MessageQuery {
    MessageQuery {
        account_id,
        folder_id,
        page: Some(1),
        page_size: Some(50),
        search: Some(search.to_string()),
        scope: Some(scope.to_string()),
    }
}

#[test]
fn fts_matches_three_char_chinese_and_two_char_falls_back() {
    let (state, _dir) = setup();
    let account = add_account(&state, "a@example.com");
    let folder = add_folder(&state, account, "收件箱");
    add_msg(&state, account, folder, 1, "账单", "x@example.com", "发票进行另外打款。");
    add_msg(&state, account, folder, 2, "通知", "y@example.com", "这是一张发票，请查收。");
    add_msg(&state, account, folder, 3, "invoice", "z@example.com", "invoice payment 2024");

    // 3 字中文：FTS trigram 命中
    let page = search(&state, query("发票进", "folder", Some(account), Some(folder)));
    assert_eq!(page.total, 1, "3 字中文应走 FTS 命中 1 封");

    // 2 字中文：trigram 无法命中，应回退 LIKE 并命中 2 封
    let page = search(&state, query("发票", "folder", Some(account), Some(folder)));
    assert_eq!(page.total, 2, "2 字中文应回退 LIKE 并命中 2 封");

    // 英文子串：trigram 命中
    let page = search(&state, query("invo", "folder", Some(account), Some(folder)));
    assert_eq!(page.total, 1, "英文子串应命中 1 封");
}

#[test]
fn scope_all_account_folder_are_respected() {
    let (state, _dir) = setup();
    let a = add_account(&state, "a@example.com");
    let b = add_account(&state, "b@example.com");
    let fa = add_folder(&state, a, "收件箱");
    let fb = add_folder(&state, b, "收件箱");
    add_msg(&state, a, fa, 1, "alpha", "x@example.com", "alpha project");
    add_msg(&state, b, fb, 2, "alpha", "y@example.com", "alpha meeting");

    assert_eq!(search(&state, query("alpha", "all", None, None)).total, 2);
    assert_eq!(search(&state, query("alpha", "account", Some(a), None)).total, 1);
    assert_eq!(search(&state, query("alpha", "folder", Some(a), Some(fa))).total, 1);
}

#[test]
fn results_are_grouped_by_account_then_folder_and_carry_names() {
    let (state, _dir) = setup();
    let a = add_account(&state, "a@example.com");
    let b = add_account(&state, "b@example.com");
    let a1 = add_folder(&state, a, "收件箱");
    let a2 = add_folder(&state, a, "归档");
    let b1 = add_folder(&state, b, "收件箱");
    add_msg(&state, a, a2, 1, "keyword", "x@example.com", "keyword in a2");
    add_msg(&state, a, a1, 2, "keyword", "x@example.com", "keyword in a1");
    add_msg(&state, b, b1, 3, "keyword", "y@example.com", "keyword in b1");

    let page = search(&state, query("keyword", "all", None, None));
    assert_eq!(page.total, 3);
    let groups: Vec<(i64, i64)> = page
        .items
        .iter()
        .map(|m| (m.account_id.unwrap(), m.folder_id))
        .collect();
    let mut sorted = groups.clone();
    sorted.sort_unstable();
    assert_eq!(groups, sorted, "结果应按账户、文件夹分组排序");
    assert!(page.items.iter().all(|m| m.account_email.is_some() && m.folder_name.is_some()));
}

#[test]
fn results_are_ordered_by_date_desc_within_folder() {
    let (state, _dir) = setup();
    let account = add_account(&state, "a@example.com");
    let folder = add_folder(&state, account, "收件箱");
    // uid 同时作为 date_sent：3 最新，1 最旧
    add_msg(&state, account, folder, 1, "keyword", "x@example.com", "keyword old");
    add_msg(&state, account, folder, 2, "keyword", "x@example.com", "keyword mid");
    add_msg(&state, account, folder, 3, "keyword", "x@example.com", "keyword new");

    // FTS 路径（>=3 字符）
    let page = search(&state, query("keyword", "folder", Some(account), Some(folder)));
    let dates: Vec<i64> = page.items.iter().map(|m| m.date_sent.unwrap()).collect();
    assert_eq!(dates, vec![3, 2, 1], "组内应按时间从新到旧排序");

    // LIKE 回退路径（短词）
    let page = search(&state, query("ke", "folder", Some(account), Some(folder)));
    let dates: Vec<i64> = page.items.iter().map(|m| m.date_sent.unwrap()).collect();
    assert_eq!(dates, vec![3, 2, 1], "回退路径组内也应按时间从新到旧排序");
}

#[test]
fn exclude_term_and_triggers_work() {
    let (state, _dir) = setup();
    let account = add_account(&state, "a@example.com");
    let folder = add_folder(&state, account, "收件箱");
    let first = add_msg(&state, account, folder, 1, "keyword", "x@example.com", "keyword one");
    add_msg(&state, account, folder, 2, "keyword", "y@example.com", "keyword two");

    let page = search(&state, query("keyword -two", "folder", Some(account), Some(folder)));
    assert_eq!(page.total, 1, "-two 应排除第二封");

    {
        let conn = state.db.lock().unwrap();
        conn.execute(
            "UPDATE messages SET body_text = 'keyword three' WHERE id = ?1",
            [first],
        )
        .unwrap();
    }
    let page = search(&state, query("keyword three", "folder", Some(account), Some(folder)));
    assert_eq!(page.total, 1, "UPDATE 后索引应同步");

    {
        let conn = state.db.lock().unwrap();
        conn.execute("DELETE FROM messages WHERE id = ?1", [first]).unwrap();
    }
    let page = search(&state, query("keyword three", "folder", Some(account), Some(folder)));
    assert_eq!(page.total, 0, "DELETE 后索引应同步");
}
