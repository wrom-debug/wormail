PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS accounts (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    email_address   TEXT NOT NULL UNIQUE,
    display_name    TEXT,
    protocol        TEXT NOT NULL CHECK(protocol IN ('imap','pop3','local')),
    incoming_host   TEXT,
    incoming_port   INTEGER,
    incoming_ssl    INTEGER NOT NULL DEFAULT 1,
    outgoing_host   TEXT,
    outgoing_port   INTEGER,
    outgoing_ssl    INTEGER NOT NULL DEFAULT 1,
    username        TEXT,
    password_enc    TEXT,
    is_active       INTEGER NOT NULL DEFAULT 1,
    -- 最近一次连接健康检查：成功时间 / 失败原因与分类
    last_ok_at      INTEGER,
    last_error      TEXT,
    last_error_at   INTEGER,
    last_error_kind TEXT,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS folders (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id      INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    parent_id       INTEGER REFERENCES folders(id) ON DELETE CASCADE,
    name            TEXT NOT NULL,
    remote_path     TEXT,
    type            TEXT NOT NULL CHECK(type IN ('inbox','sent','drafts','trash','junk','custom','local_import')),
    unread_count    INTEGER NOT NULL DEFAULT 0,
    total_count     INTEGER NOT NULL DEFAULT 0,
    sort_order      INTEGER NOT NULL DEFAULT 0,
    UNIQUE(account_id, remote_path)
);
CREATE INDEX IF NOT EXISTS idx_folders_account ON folders(account_id);

CREATE TABLE IF NOT EXISTS messages (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id      INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    folder_id       INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    message_id      TEXT,
    uid             INTEGER,
    subject         TEXT,
    from_addr       TEXT,
    from_name       TEXT,
    to_addrs        TEXT,
    cc_addrs        TEXT,
    bcc_addrs       TEXT,
    date_sent       INTEGER,
    date_received   INTEGER,
    body_text       TEXT,
    body_html       TEXT,
    raw_content     BLOB NOT NULL,
    size_bytes      INTEGER NOT NULL,
    has_attachments INTEGER NOT NULL DEFAULT 0,
    is_read         INTEGER NOT NULL DEFAULT 0,
    is_starred      INTEGER NOT NULL DEFAULT 0,
    is_draft        INTEGER NOT NULL DEFAULT 0,
    is_deleted      INTEGER NOT NULL DEFAULT 0,
    source          TEXT NOT NULL CHECK(source IN ('imap','pop3','local_import')),
    UNIQUE(account_id, message_id),
    UNIQUE(account_id, folder_id, uid)
);
CREATE INDEX IF NOT EXISTS idx_messages_folder_date ON messages(account_id, folder_id, date_sent DESC);
CREATE INDEX IF NOT EXISTS idx_messages_account_date ON messages(account_id, date_sent DESC);
CREATE INDEX IF NOT EXISTS idx_messages_from ON messages(account_id, from_addr);
CREATE INDEX IF NOT EXISTS idx_messages_folder_list ON messages(folder_id, is_deleted, date_sent DESC, id DESC);

CREATE TABLE IF NOT EXISTS attachments (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    message_id      INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    filename        TEXT,
    content_type    TEXT,
    size_bytes      INTEGER,
    content_id      TEXT,
    part_index      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_attachments_message ON attachments(message_id);

CREATE TABLE IF NOT EXISTS sync_state (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id      INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    folder_id       INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    last_uid        INTEGER,
    last_sync_at    INTEGER,
    uid_validity    INTEGER,
    UNIQUE(account_id, folder_id)
);

CREATE TABLE IF NOT EXISTS pop3_uids (
    account_id      INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    uid             TEXT NOT NULL,
    message_id      TEXT NOT NULL,
    PRIMARY KEY (account_id, uid)
);

CREATE TABLE IF NOT EXISTS pop3_seen (
    account_id      INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    uid             TEXT NOT NULL,
    PRIMARY KEY (account_id, uid)
);

CREATE TABLE IF NOT EXISTS contact_groups (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    name            TEXT NOT NULL UNIQUE COLLATE NOCASE,
    sort_order      INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS contacts (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    email           TEXT NOT NULL UNIQUE COLLATE NOCASE,
    name            TEXT,
    -- 1 = 从收发邮件自动收集，0 = 用户手工创建/编辑过
    is_auto         INTEGER NOT NULL DEFAULT 0,
    group_id        INTEGER REFERENCES contact_groups(id) ON DELETE SET NULL,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_contacts_name ON contacts(name);

CREATE TABLE IF NOT EXISTS settings (
    key             TEXT PRIMARY KEY,
    value           TEXT
);

CREATE TABLE IF NOT EXISTS auth_sessions (
    token           TEXT PRIMARY KEY,
    created_at      INTEGER NOT NULL,
    expires_at      INTEGER NOT NULL,
    user_agent      TEXT
);
CREATE INDEX IF NOT EXISTS idx_auth_sessions_expire ON auth_sessions(expires_at);

-- ------------------------------- 全文搜索（本地 FTS5） -------------------------------
-- 外部内容表：只建索引，不重复存正文；trigram 让中英文都能做子串匹配。
CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
    subject, from_addr, from_name, body_text,
    content='messages', content_rowid='id', tokenize='trigram'
);

CREATE TRIGGER IF NOT EXISTS messages_fts_ai AFTER INSERT ON messages BEGIN
    INSERT INTO messages_fts(rowid, subject, from_addr, from_name, body_text)
    VALUES (new.id, new.subject, new.from_addr, new.from_name, new.body_text);
END;

CREATE TRIGGER IF NOT EXISTS messages_fts_ad AFTER DELETE ON messages BEGIN
    INSERT INTO messages_fts(messages_fts, rowid, subject, from_addr, from_name, body_text)
    VALUES ('delete', old.id, old.subject, old.from_addr, old.from_name, old.body_text);
END;

CREATE TRIGGER IF NOT EXISTS messages_fts_au
AFTER UPDATE OF subject, from_addr, from_name, body_text ON messages BEGIN
    INSERT INTO messages_fts(messages_fts, rowid, subject, from_addr, from_name, body_text)
    VALUES ('delete', old.id, old.subject, old.from_addr, old.from_name, old.body_text);
    INSERT INTO messages_fts(rowid, subject, from_addr, from_name, body_text)
    VALUES (new.id, new.subject, new.from_addr, new.from_name, new.body_text);
END;
