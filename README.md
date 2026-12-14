# wormail

<p align="center">
  <img src="packaging/windows/wormail-preview.png" alt="wormail 图标" width="160">
</p>

**wormail 是一个本地优先的多账户邮件客户端**：Rust 后端 + 浏览器前端，单个可执行文件即可运行，所有邮件、账户、通讯录和配置都保存在本机 SQLite 数据库里。

- 无需安装数据库或运行时，双击/运行即用
- 支持 **IMAP / POP3 收信**、**SMTP 发信**，也支持作为虚拟账户批量导入 `.eml`
- 界面是一个本地 Web 应用（默认 `http://127.0.0.1:8765`），也可切换为局域网可访问，用手机扫描二维码使用
- 数据默认跟着程序目录走（便携），也可通过配置指定数据目录
- 网络请求只发生在你配置的邮件服务器之间，没有第三方云服务依赖

> 更详细的更新日志、功能说明与开发约定见 [`README.1.2.0.md`](README.1.2.0.md)。

---

## 主要功能

### 账户与同步

- 多账户管理：`local`（虚拟账户，仅导入 `.eml`）/ `POP3` / `IMAP`
- 常见邮箱（QQ、Foxmail、163、126、Gmail、Outlook、腾讯企业邮等）自动填充服务器与端口
- 账户密码使用 **AES-256-GCM** 加密存储，接口永不返回明文
- 保存后自动测试连接；记录账户健康状态（成功时间 / 错误原因分类 / 侧栏警告图标）
- **POP3**：UIDL 增量收取、并行下载、最新邮件优先、进度提示
- **IMAP**：自研精简客户端，文件夹自动映射、`UIDVALIDITY` 校验、`last_uid` 增量、保留 `\Seen` / `\Flagged` 状态
- 定时收取：关闭 / 1 / 5 / 15 / 30 / 60 分钟
- 新邮件 **SSE 实时推送** 与浏览器桌面通知（页面位于后台时）

### 邮件

- 列表分页、未读/标星、独立滚动
- 阅读器：HTML 沙箱 iframe（禁用脚本）、纯文本、内联图片正常显示
- 外部图片默认拦截（防追踪像素），可在设置中开启
- 回复 / 转发（自动引用原文、转发自动带附件）
- 附件在线预览（图片 / PDF / 文本 / 音视频，超过 20MB 仅下载）
- 写邮件：富文本区域、拖拽附件、保存草稿、SMTP 真实发送并存入发件箱
- 删除规则：普通文件夹移入废件箱，废件箱内彻底删除

### 全文搜索

- 基于 SQLite **FTS5**（trigram 分词），支持中英文子串匹配
- 搜索主题 / 发件人地址 / 发件人显示名 / 纯文本正文
- 短词（如 2 字中文）自动回退 `LIKE`，结果仍然正确
- 搜索范围：当前文件夹 / 当前账户 / 全部账户（记忆选择）
- 结果按「账户 → 文件夹」分组，组内按邮件时间从新到旧排序，分组可折叠
- `WORMAIL_DISABLE_FTS=1` 可关闭 FTS

### 通讯录

- 跨账户全局通讯录，分组管理、搜索、右键编辑
- 收发信/导入 `.eml` 时自动收集联系人，支持从历史邮件补收
- 写信收件人/抄送/密送自动补全（键盘上下选择、回车采用）
- 手工修改的联系人名字不会被自动收集覆盖

### 导入、导出与备份

- 批量导入 `.eml`（多文件或整个文件夹），按 `message_id` / 内容哈希去重，支持大文件分批流式上传
- **全量备份**：`VACUUM INTO` 快照 + 流式下载（账户、文件夹、邮件、附件、通讯录、设置、同步状态）
- **全量恢复**：流式上传预览 + 自动生成恢复前安全副本 + 一键撤销
- 文件夹右键可导出本级邮件为 zip

### 安全与访问

- 可选访问密码（**Argon2** 哈希），登录会话存 SQLite、HttpOnly + SameSite Cookie
- 连续 5 次密码错误锁定 60 秒
- 局域网访问：托盘或设置页生成二维码，手机扫码即用
- 移动端适配：窄屏三视图（账户 / 列表 / 阅读）切换、触屏可拖拽分栏
- 主题配色：浅色、夜间、暖阳、薄荷、玫瑰

### Windows 体验

- 系统托盘：打开界面、切换仅本机/局域网监听、显示二维码、重置密码、退出
- 开机自启动（写入当前用户 `HKCU\...\Run`，免管理员）
- 单实例运行：重复启动只会重新打开已有页面
- 安装版 / 便携版两种分发形式，安装向导为简体中文

---

## 快速开始

### 下载现成版本（推荐）

前往 [GitHub Releases](https://github.com/wrom-debug/wormail/releases) 下载：

| 平台 | 文件 |
|---|---|
| Windows 安装版 | `wormail-<版本>-windows-x64-setup.exe`（免管理员，仅当前用户安装） |
| Windows 便携版 | `wormail-<版本>-windows-x64-portable.zip`（解压即用，程序/配置/数据同目录） |
| 源码归档 | `wormail-<版本>-src.tar.gz` |

启动后浏览器会自动打开 <http://127.0.0.1:8765>。

> Windows 安装包未做代码签名，首次运行可能出现 SmartScreen 提示，选择「更多信息 → 仍要运行」即可。

### 从源码运行

开发环境使用 Docker（推荐）：

```bash
./dev.sh build     # 构建开发镜像
./dev.sh up        # 启动常驻开发容器
./dev.sh serve     # 后台启动服务（日志在 data/server.log）
./dev.sh logs      # 查看日志
./dev.sh stop      # 停止服务
```

也可以直接使用本机 Rust 工具链（需要 OpenSSL 开发包与 `pkg-config`）：

```bash
cargo run --release
```

访问地址：<http://127.0.0.1:8765>

---

## 配置

所有配置都有默认值，打包后的程序不设置任何环境变量也能直接运行。

### 环境变量（优先级最高）

| 变量 | 说明 |
|---|---|
| `WORMAIL_BIND` | 监听地址，默认 `127.0.0.1:8765`；端口被占用时自动改用系统分配端口 |
| `WORMAIL_DATA` | 数据目录（数据库、`crypto.key`、日志） |
| `WORMAIL_OPEN_BROWSER` | 设为 `0` 可关闭启动时自动打开浏览器 |
| `WORMAIL_COOKIE_SECURE` | 设为 `1` 时给登录 Cookie 加 `Secure`（反向代理 HTTPS 场景） |
| `WORMAIL_DISABLE_FTS` | 设为 `1` 时关闭全文搜索索引 |
| `RUST_LOG` | 日志级别，默认 `wormail=info,tower_http=info` |

### 配置文件（可选）

- Linux：`~/.config/wormail/config.json`（或 `$XDG_CONFIG_HOME/wormail/config.json`）
- macOS：`~/Library/Application Support/wormail/config.json`
- Windows：`%APPDATA%\wormail\config.json`

```json
{
  "bind": "127.0.0.1:8765",
  "data_dir": "/path/to/data",
  "open_browser": true
}
```

### 数据目录查找顺序

1. 环境变量 `WORMAIL_DATA`
2. 配置文件里的 `data_dir`
3. 旧版工作目录下的 `./data`（存在则继续使用）
4. 用户目录下已有旧库 `%LOCALAPPDATA%\wormail\wormail.db`
5. **程序所在目录下的 `data`**（便携模式，Windows 默认）
6. 平台默认目录：Linux `~/.local/share/wormail`、macOS `~/Library/Application Support/wormail`、Windows `%LOCALAPPDATA%\wormail`

数据目录包含：`wormail.db`（SQLite）、`crypto.key`（本机加密密钥）、`server.log`（日志）、`backups/`（安全副本）。

> 注意：账户密码密文依赖本机 `crypto.key`，把备份迁移到另一台机器后需要重新填写邮箱密码。

---

## 技术栈

| 层 | 选型 |
|---|---|
| HTTP 服务 | axum 0.8 |
| 异步运行时 | tokio 1 |
| 数据库 | rusqlite 0.43（bundled SQLite，WAL + 外键） |
| 邮件解析 | mail-parser 1.0（完整编码支持） |
| 发信 | lettre 0.11 + native-tls |
| 收信 | 自研 POP3 / IMAP 客户端（native-tls） |
| 加密 | aes-gcm（AES-256-GCM） |
| 前端 | 原生 HTML/CSS/JS，rust-embed 内嵌进二进制 |
| 日志 | tracing + tracing-subscriber |

## 项目结构

```text
src/
├── main.rs            # 启动：初始化、axum、定时收取调度
├── lib.rs             # AppState、build_app
├── config.rs          # 端口 / 数据目录 / 配置文件
├── crypto.rs          # AES-256-GCM 密码加密
├── models.rs          # 数据结构
├── db/
│   ├── schema.sql     # 表结构
│   ├── mod.rs         # 连接、迁移、默认文件夹
│   └── queries.rs     # 全部 SQL 与搜索
├── api/               # accounts / contacts / folders / messages / import_export / settings / config / qr / auth / events
├── mail/
│   ├── parser.rs      # .eml 解析
│   ├── pop3_sync.rs   # POP3 收取
│   ├── imap_sync.rs   # IMAP 同步
│   └── smtp_send.rs   # SMTP 发送
├── import.rs          # 导入流程
├── instance.rs        # 单实例文件锁
├── autostart.rs       # Windows 开机自启动
├── tray.rs            # Windows 托盘
└── export.rs          # 导出 / 备份 / 恢复
frontend/              # index.html / style.css / app.js / login.html
tests/                 # 集成测试（API / 搜索 / FTS）
scripts/               # 打包与图标/样例生成脚本
packaging/             # Windows 安装包脚本、图标、共用文案
.github/workflows/     # CI：Windows 安装包构建
Dockerfile / compose.yaml / dev.sh  # 开发环境
```

---

## 测试与打包

```bash
# 运行全部测试（Docker 开发容器内）
./dev.sh run cargo test

# 打包当前平台产物到 dist/
./scripts/package.sh
./scripts/package.sh --vendored-openssl   # Linux 静态链接 OpenSSL
```

### Windows 安装包

推荐通过 GitHub Actions 构建（不需要本地 Windows）：推送 `v*` 标签，或在 Actions 页面手动运行 `Windows 安装包` 工作流，产物为 `setup.exe` 与便携版 `zip`。

本地 Windows 构建：

```powershell
powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1
```

需要 Rust（MSVC 工具链）与 [Inno Setup 6](https://jrsoftware.org/isdl.php)。

### 发版流程

1. 修改根目录 `VERSION` 与 `packaging/windows/wormail.iss` 的默认版本号（`Cargo.toml` 保持合法三段 semver）
2. 提交并打标签：`git tag vX.Y.Z`，推送 `main` 与标签
3. 等待 `Windows 安装包` 工作流完成，下载 artifact
4. `gh release create vX.Y.Z` 附上安装包、便携 zip 与源码归档

---

## 已知限制

- Windows 安装包仅支持 Windows 10/11 x64（当前 Rust 工具链不再支持 Win7/8）
- 安装包未做代码签名，首次运行会有 SmartScreen 提示
- 配置文件中的 `data_dir` 若为自定义路径，卸载程序无法自动识别，需要手动处理
- 搜索目前一次返回全部结果，不进行分页

---

## 许可证

本项目使用 [GNU General Public License v3.0](LICENSE)（GPL-3.0）开源许可证。

你可以自由使用、修改和分发本项目，但分发衍生作品时需同样以 GPL-3.0 开源，并保留许可证与版权声明。
