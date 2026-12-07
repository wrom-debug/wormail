邮件客户端开发手册（Agent 版）
0. 总则
产品形态：Rust 后端 + 浏览器前端。运行一个可执行文件，后端绑定 127.0.0.1 的固定端口，自动打开浏览器访问。无需桌面 GUI 框架。

核心目标：本地优先、单 SQLite 数据库、多账户、支持 IMAP/POP3/SMTP、支持 .eml 批量导入、支持全量与选择性导出、导出文件可在另一台机器合并恢复。

开发语言：后端纯 Rust；前端用原生 HTML/CSS/JS 或轻量框架均可，不强制构建工具链。

数据库：SQLite，启用 WAL 和外键。所有账户共用一个数据库文件。

1. 技术栈固定选型
层次	选型	说明
HTTP 服务	axum	轻量、异步、与 tokio 集成好
异步运行时	tokio	axum 依赖
SQLite	rusqlite	同步 API，直接写 SQL，不用 ORM
邮件解析	mail-parser	处理 MIME、中文编码、畸形邮件容错
IMAP	async-imap	支持 IDLE、增量同步
SMTP	lettre	发送邮件、附件
POP3	pop3 crate	拉取收件箱
密码加密	aes-gcm 或 ring	加密存储账户密码
序列化	serde + serde_json	API 请求/响应
前端资源嵌入	rust-embed	把 HTML/JS/CSS 嵌入二进制
日志	tracing + tracing-subscriber	后端日志
前端不强制框架。若用构建工具，产物输出到 frontend/dist，由 rust-embed 嵌入。

2. 项目目录结构
text
mail-client/
├── Cargo.toml
├── src/
│   ├── main.rs              # 入口：初始化 DB、起 axum 服务、打开浏览器
│   ├── config.rs            # 端口、数据目录、常量
│   ├── db/
│   │   ├── mod.rs           # 连接池/连接管理、初始化 schema
│   │   ├── schema.sql       # 建表语句（见第 3 节）
│   │   └── queries.rs       # 所有 SQL 操作函数
│   ├── models/              # 数据结构（Account, Folder, Message, Attachment...）
│   ├── api/                 # axum 路由与 handler
│   │   ├── mod.rs
│   │   ├── accounts.rs
│   │   ├── folders.rs
│   │   ├── messages.rs
│   │   ├── import_export.rs
│   │   └── settings.rs
│   ├── mail/
│   │   ├── parser.rs        # .eml 解析，提取元信息 + 原始字节
│   │   ├── imap_sync.rs     # IMAP 同步逻辑
│   │   ├── pop3_sync.rs     # POP3 拉取
│   │   └── smtp_send.rs     # 发送邮件
│   ├── import.rs            # 导入流程编排
│   ├── export.rs            # 全量/选择性导出与合并恢复
│   └── crypto.rs            # 密码加解密
├── frontend/
│   ├── index.html
│   ├── app.js
│   └── style.css
└── data/                    # 运行时生成：onemail.db 等
3. 数据库 Schema（固定）
sql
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
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS folders (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id      INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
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

CREATE TABLE IF NOT EXISTS settings (
    key             TEXT PRIMARY KEY,
    value           TEXT
);
4. 后端 API 约定
所有接口返回 JSON。错误统一格式：{"error": "描述"}。服务默认监听 127.0.0.1:8765，端口可在 config.rs 修改。

4.1 账户
GET /api/accounts — 列出账户（不含密码）

POST /api/accounts — 新建账户，body 含协议、服务器、用户名、密码

PUT /api/accounts/:id — 编辑账户

DELETE /api/accounts/:id — 删除账户（级联）

POST /api/accounts/:id/test — 测试收件/发件连接

4.2 文件夹
GET /api/accounts/:id/folders — 账户下文件夹列表

POST /api/folders — 新建文件夹，body 含 account_id、name

PUT /api/folders/:id — 重命名

DELETE /api/folders/:id?mode=cascade|move_trash — 删除，指定邮件去向

PUT /api/folders/:id/order — 调整排序

4.3 邮件
GET /api/messages?account_id=&folder_id=&page=&page_size=&search= — 分页列表

GET /api/messages/:id — 邮件详情（元信息 + 正文）

GET /api/messages/:id/raw — 返回原始 .eml 字节（application/octet-stream）

PUT /api/messages/:id/read — 标记已读

PUT /api/messages/:id/star — 星标

PUT /api/messages/:id/move — 移动邮件，body 含目标 folder_id

DELETE /api/messages/:id — 软删除

GET /api/messages/:id/attachments — 附件列表

GET /api/messages/:id/attachments/:att_id — 下载附件（从 raw_content 提取）

4.4 导入
POST /api/import/files — body 含 account_id、folder_id、paths[]（本地文件路径）

POST /api/import/folder — body 含 account_id、folder_id、path（目录路径）、recursive（bool）

导入为长任务，接口立即返回 task_id，进度通过 GET /api/tasks/:id 轮询，返回 {processed, total, success, skipped, failed, status}。

4.5 导出与恢复
POST /api/export/full — body 含 output_path，生成全量数据库快照

POST /api/export/selective — body 含 output_path、selection（账户/文件夹 ID 列表），生成子集库

POST /api/import/backup — body 含 path、mode（replace / merge），恢复备份

4.6 设置
GET /api/settings / PUT /api/settings — 键值对读写

5. 核心模块实现要求
5.1 邮件解析（mail/parser.rs）
输入 .eml 文件路径或字节，输出结构化对象：subject、from_addr、from_name、to_addrs、cc_addrs、date_sent、body_text、body_html、attachments[]（filename、content_type、size、content_id、part_index）。

必须保留原始字节，写入 raw_content。

编码容错：中文 GBK/GB2312 邮件由 mail-parser 处理，解析失败时记录错误但不 panic。

无 Message-ID 时，用原始字节的 SHA-256 作为去重辅助键。

5.2 导入流程（import.rs）
接收文件路径列表（单文件多选或目录扫描结果）。

对每个文件：解析 → 去重（同 account_id 下查 message_id，无则查哈希）→ 写入 messages + attachments。

每 50 封提交一次事务。

更新目标文件夹 total_count / unread_count。

通过任务进度接口上报进度，单文件失败不中断。

5.3 IMAP 同步（mail/imap_sync.rs）
连接后读取文件夹列表，与本地 folders 按 remote_path 匹配，缺失则创建。

读 sync_state 的 last_uid 和 uid_validity；若 uid_validity 与服务器不符，清空该文件夹本地邮件并全量重同步。

增量拉取 UID > last_uid 的邮件，用 BODY[] 取完整原始字节，解析后写库。

状态回写：已读/星标/删除操作调用对应 IMAP 命令。

MVP 用定时轮询（默认 5 分钟），不做 IDLE。

5.4 POP3 同步（mail/pop3_sync.rs）
拉取收件箱全部邮件，存本地 inbox，uid 存 POP3 的消息号。

不做状态回写，UI 提示 POP3 局限。

5.5 SMTP 发送（mail/smtp_send.rs）
用 lettre 构建 MIME 邮件（纯文本/HTML、附件），通过账户 SMTP 配置发送。

成功后把发出的邮件原始字节存入 sent 文件夹。

5.6 导出（export.rs）
全量：用 VACUUM INTO 'output_path' 生成快照（WAL 已合并）。

选择性：新建临时 SQLite 库，执行相同 schema，按勾选的 account_id/folder_id 复制 accounts、folders、messages、attachments、sync_state 记录，导出该临时库。

恢复 replace：校验文件完整性后关闭当前连接、替换数据库文件、重新初始化。

恢复 merge：逐表读取源库，按 email_address 匹配账户、按 name 匹配文件夹、按 account_id + message_id 去重邮件；ID 重映射后插入当前库。

5.7 密码加密（crypto.rs）
用 AES-256-GCM，密钥从机器特征或用户主密码派生（MVP 可用固定本地密钥文件，存于数据目录，权限限制）。

数据库中只存密文，API 返回账户信息时不含密码字段。

5.8 前端（frontend/）
页面结构：左侧账户/文件夹树，中间邮件列表，右侧阅读器，顶部搜索框与导入导出入口。

导入弹窗：选择来源（文件/文件夹）→ 选目标账户 → 选目标文件夹（可新建）→ 确认 → 轮询进度。

导出弹窗：全量/选择性切换；选择性时渲染账户-文件夹勾选树。

HTML 正文渲染：禁用脚本、默认不加载外链图片，cid 图片通过 /api/messages/:id/attachments/:att_id 加载。

前端只通过上述 API 通信，不直接碰数据库。

6. 开发顺序（Agent 按此顺序推进）
项目骨架：Cargo 项目、axum 起服务、rust-embed 托管静态页、自动打开浏览器、SQLite 初始化执行 schema.sql。

账户 CRUD：accounts 表 + API + 前端账户列表与新建表单。密码加解密接入。

文件夹 CRUD：folders 表 + API + 前端文件夹树。

.eml 解析器：mail/parser.rs，用样例 .eml 写单元测试，覆盖中文编码、多附件、HTML 正文。

导入功能：import.rs + API + 前端导入弹窗 + 进度轮询。

邮件列表与阅读器：列表 API、详情 API、原始字节下载、附件列表与下载、前端三栏布局。

导出与恢复：全量快照、选择性导出、replace/merge 恢复。

IMAP 同步：文件夹同步、增量拉取、状态回写、定时轮询。

SMTP 发送与草稿：撰写、发送、存入 sent、草稿保存。

POP3 同步。

收尾：错误处理、日志、单文件打包验证（cargo build --release 后运行 exe，浏览器访问）。

7. 验收标准
新建两个账户（含一个 local 虚拟账户），各建文件夹，删除账户后其文件夹和邮件级联消失。

从 Foxmail 导出的 .eml 目录导入到指定文件夹，列表可见，正文和附件可查看/下载，重复导入不产生重复记录。

导出的全量快照在另一台机器 replace 恢复后，账户、文件夹、邮件、附件完整可用。

选择性导出 A 账户收件箱 + B 账户收件箱，merge 恢复后不覆盖现有数据，重复邮件不重复插入。

IMAP 账户同步后新邮件出现在收件箱，已读/星标状态能回写服务器。

SMTP 发送带附件邮件成功，且出现在 sent 文件夹。
