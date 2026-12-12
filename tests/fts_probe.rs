#[test]
fn bundled_sqlite_has_fts5_trigram() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    let opts: Vec<String> = conn
        .prepare("PRAGMA compile_options")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    println!("FTS5={} TRIGRAM_test_start", opts.iter().any(|o| o.contains("FTS5")));
    conn.execute_batch("CREATE VIRTUAL TABLE t USING fts5(x, tokenize='trigram');")
        .expect("bundled sqlite lacks FTS5 trigram");
    conn.execute("INSERT INTO t(x) VALUES ('这是一张发票请查收')", []).unwrap();
    let three: i64 = conn
        .query_row("SELECT count(*) FROM t WHERE t MATCH '发票请'", [], |r| r.get(0))
        .unwrap();
    let two: i64 = conn
        .query_row("SELECT count(*) FROM t WHERE t MATCH '发票'", [], |r| r.get(0))
        .unwrap();
    println!("trigram 3char={three} 2char={two}");
    assert_eq!(three, 1);
    assert_eq!(two, 0, "trigram 不应命中 2 字查询");
}
