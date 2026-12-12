# wormail v1.2.6

本地优先的多账户邮件客户端：Rust 后端 + 浏览器前端，单个可执行文件，数据全部存在本地 SQLite。

## v1.2.6 更新摘要

- **安装 / 便携数据路径重构**
  - 安装版：程序默认 `%LOCALAPPDATA%\Programs\wormail`，配置固定 `%APPDATA%\wormail\config.json`（记录绝对 `data_dir`），数据默认 `%LOCALAPPDATA%\wormail`
  - 安装器新增「数据目录」选择页并校验可写；卸载可从配置定位数据目录并安全清理
  - 便携版（portable zip）：程序 / `config.json` / `data` 全在同一目录，拷走即用
  - 运行时数据目录不可写会弹窗明确提示要改的配置文件和 `data_dir` 字段
  - 仅当前用户安装，无需管理员权限
- **IMAP 同步修复**
  - 服务器 UIDVALIDITY 变化时当次即清空并重拉，不再出现“邮件消失”
  - 下载失败不再推进进度，失败邮件下次自动补拉
  - 不再重复下载最后一封；LIST 兼容未加引号的文件夹名；文件夹类型精确匹配
  - 登录支持含非 ASCII / 特殊字符的用户名或密码（IMAP literal）
- **备份上传**：`.db` 备份上传上限放宽到 16GiB（原 64MB 导致大备份提示“无法读取备份”）

## v1.2 更新摘要

- **应用内登录鉴权**：设置访问密码后，除登录页/登录接口外的所有请求（含静态资源）都需要会话
  - 密码用 **Argon2** 哈希，会话存 SQLite（重启不掉登录），Cookie 为 HttpOnly + SameSite=Strict，30 天有效
  - 未设置密码时保持原有本机开放行为；设置后局域网设备需登录
  - 连续 5 次密码错误锁定 60 秒；修改密码会让其他设备退出登录
  - 登录页支持首次"设置访问密码"；`/login` 与鉴权状态接口带 `Cache-Control: no-store`
  - 预留 HTTPS：`WORMAIL_COOKIE_SECURE=1` 时 Cookie 加 `Secure`（配合反向代理）
- **移动端适配**：≤900px 单列 + 「账户 / 列表 / 阅读」三视图切换；触屏可点的操作按钮、弹窗自适应、`100dvh`
  - 列表与阅读区可拖拽分栏；**触屏（平板横屏）用 Pointer Events 拖动**，热区加宽
  - 顶栏 `☰` 仅在列表/阅读界面出现，用于回到账户栏
- **邮件图片**
  - 修复内联图片（`cid:`）不显示：CSP 按当前 origin 生成，iframe 改 `sandbox="allow-same-origin"` 以带上登录 Cookie（脚本仍禁用）
  - 外部图片开关移到「设置 → 邮件图片」，默认拦截（防追踪像素），修改后立即生效、记忆在本机
- **登录体验修复**：表单 `novalidate` + 手动校验、点击立即显示"登录中…"、登录后校验 Cookie 是否生效（无痕模式/禁 Cookie 会明确提示）
- **构建**：新增 `build.rs`，前端资源变化会触发重新编译
- 修复：登录/密码弹窗层级（密码弹窗置顶）；绑定 `0.0.0.0` 时自动打开浏览器用 `127.0.0.1`

开启局域网访问：

```bash
WORMAIL_BIND=0.0.0.0:8765 ./target/debug/wormail
```

首次请在本机打开 `http://127.0.0.1:8765` 设置访问密码，再用手机访问 `http://<局域网IP>:8765`。

## v1.2.5 更新摘要

- **新邮件即时提醒（SSE）**：新增 `GET /api/events`（Server-Sent Events，鉴权走 Cookie）
  - 手动收取与服务器端定时收取完成后都会广播事件（`{kind:"sync", account_id, inserted, skipped, failed, at}`）
  - 前端常驻 `EventSource`，收到事件后：提示「收到 N 封新邮件」、刷新侧栏未读数与标题
  - 正在读信/写信时只更新计数不打断；否则自动刷新当前列表
  - 断线由浏览器自动重连；切回页面超过 30 秒会补拉一次数据
- **桌面通知**：设置 → 通知 可开启「新邮件桌面通知」
  - 仅在**页面处于后台**且收到新邮件时弹系统通知（前台只用页面内提示）
  - 需要安全上下文：`http://127.0.0.1:8765` 可以；用局域网 IP 的 http 页面浏览器不允许通知（设置里会提示原因）
  - 首次开启会请求浏览器通知权限，被拒绝时给出说明
- **标题未读数**：侧栏刷新后同步 `document.title`，有未读时显示 `(3) wormail`
- 测试 52 个（20 单元 + 32 集成，新增 SSE 路由与广播用例）

| 收件场景 | 界面反应 |
|---|---|
| 手动点「收取」 | 进度浮层 → 完成提示 → 刷新（原有行为） |
| 定时收取 / 另一端触发收取 | SSE 推送 → 「收到 N 封新邮件」提示 → 未读数/标题更新 → 空闲时自动刷新列表 |
| 页面在后台 | 系统通知（需在设置里开启并授权） |

## v1.2.4 更新摘要

- **大量 .eml 导入修复**（实例：741 个文件 / 1.17GB，旧版报 `Failed to fetch`）
  - 服务端上传改为**分块流式落盘**到 `<数据目录>/upload-tmp/<pid>-<时间戳>/`，不再整包读进内存；单请求上限放宽到 256MB；启动时清理残留目录
  - 临时文件名截断为「序号 + 40 字符以内的原名」，修复长文件名导致的 `File name too long (os error 36)`——实测 254 字符文件名可正常导入（此前这批 741 封里有 38 封因此失败）
  - 前端按「最多 25 个文件 / 16MB」分批上传，某批失败会**自动对半拆分重试**，最终单文件仍失败才计入失败
  - 进度改为**总序号**显示：`正在导入第 51 个（共 741 个）`、`已处理 50/741 个 · 成功/跳过/失败`；失败提示写明「第 N 个文件失败：原因」
  - 日志新增：收到上传（数量 + 体积）、导入完成统计、失败 WARN
  - 实测：741 个 / 1146MB / 75 批 → **71.6 秒**导入完成，峰值内存 228MB，0 失败；数据库约 3.4GB（原始邮件 + 解析正文，约 3 倍膨胀）
- **设置页重排**：数据 → 安全副本 → 访问密码 → 手机访问 → 当前配置（折叠）→ 配色 → 邮件图片 → 通讯录 → 定时收邮件
  - 手机访问的网卡地址改为**下拉选择**（记住上次选择）
  - 当前配置改为**默认折叠**的 `<details>`，点标题才展开
- **读信区更省空间**
  - 新增「详情」开关：默认收起收件人 / 抄送 / 时间 / 大小，**附件列表也一起收起**（不再把正文挤下去）
  - 收起时若有附件，发件人后显示「📎 N 个附件」按钮（图标 19px），点一下直接展开
  - 正文字号：HTML 正文 15px、纯文本 14px

## v1.2.3 更新摘要

- **设置 → 当前配置**：完整展示「实际在用」的配置，不用再猜
  - 数据目录 + **来源**（环境变量 / 配置文件 / 旧版 `./data` / 用户目录旧库 / 便携 / 平台默认）+ 回退原因
  - 程序位置、配置文件路径（是否存在）、日志路径、监听地址（是否仅本机、是否来自环境变量）、版本与平台
  - 每行都可「复制」；新增只读接口 `GET /api/config`
- **手机访问二维码支持多网卡**：设置页列出本机所有局域网 IPv4（附网卡名，优先 Wi-Fi/有线，docker/虚拟网卡排后），选一个再生成二维码；`/api/qr.svg?ip=` 与 `/qr?ip=` 只接受本机真实 IP
  - 设置页不再内嵌二维码图片，避免拉长页面；改为「显示二维码」按钮打开扫码页
  - 仅本机访问时直接提示先切到局域网，不再展示无用的 loopback 地址
- **托盘「开机自启动」**：勾选写当前用户 `HKCU\...\Run`（免管理员），带 `--autostart` 启动时不自动开浏览器
- **卸载流程重做**：两个自定义界面，都支持取消
  1. 「确定要卸载 wormail 吗？」→ 取消即关闭卸载程序
  2. 「本地数据怎么处理？」→ 保留（默认）/ 删除全部，确定后才真正删除，取消同样放弃卸载
  - 静默卸载按默认「保留数据」处理
- 测试 51 个（20 单元 + 31 集成）

## v1.2.2 更新摘要

- **手机访问二维码**：托盘右键「显示局域网二维码…」，或访问 `/qr`；界面「设置 → 手机访问」里也有同一个二维码 + 当前访问地址
  - 二维码里编码的是 `http://<局域网IP>:端口`（用 UDP connect 查路由表取本机 IP，不发实际流量）
  - 仅本机访问时页面会提示先切到「局域网可访问」；托盘点击时会先问要不要切换
  - `/api/auth/state` 增加 `share_url` 字段，前端据此展示地址
- **卸载选项改成勾选框**（不再弹窗）：卸载进度窗口上有「卸载后同时删除本地数据（邮件、账户、密码、日志）」，默认不勾；勾选后才删 `<安装目录>\data`、`%LOCALAPPDATA%\wormail`、`%APPDATA%\wormail`
  - 只有删除失败时才弹提示；静默卸载（`/SILENT`）不会勾选，即保留数据
- **修复**卸载时报 `内部错误：Unknown constant "appdata"`：Inno 里正确的常量是 `{userappdata}`（`%APPDATA%`）
- 测试 50 个（20 单元 + 30 集成）

## v1.2.1 更新摘要

- **Windows 托盘**：右下角托盘图标常驻，左键双击打开界面，右键菜单
  - 打开 wormail / **仅本机访问（127.0.0.1）** / **局域网可访问（0.0.0.0）**（打勾显示当前状态，切换后立即重绑监听器，不需要重启）
  - **显示局域网二维码…**：打开扫码页面，手机扫一下就能访问（仅本机模式会先提示切换）
  - **重置访问密码…**：清空密码与所有会话（含失败锁定计数），确认框在「局域网可访问」时会额外警告
  - 退出：真正关闭程序（关浏览器不会退出，定时收信仍在跑）
  - 切换绑定会写回 `config.json`；若绑定来自环境变量 `WORMAIL_BIND`，会提示「本次有效，下次以环境变量为准」
- **数据放在安装目录**：默认 `<安装目录>\data`，整个安装目录可以直接拷走/U 盘携带
  - 安装目录不可写时（如装在 `C:\Program Files` 且非管理员）自动退到 `%LOCALAPPDATA%\wormail`，日志写明原因
  - 从 1.2.0 升级：用户目录里已有旧库就继续用，不会另起空库
  - 卸载窗口里的勾选项「卸载后同时删除本地数据」会处理 `<安装目录>\data`、`%LOCALAPPDATA%\wormail`、`%APPDATA%\wormail`（默认不勾）
- **安装包中文化 + 图标**：安装向导改为简体中文（内置 `ChineseSimplified.isl`）；新增信封图标，同时用于 exe、开始菜单/桌面快捷方式、安装包本身和托盘
- **清理历史软删除残留**：`is_deleted = 1` 的老数据在界面上看不见但一直占着库和备份，现在会在以下时机自动 `DELETE` 掉：
  - 启动/重开数据库时（升级老库自动生效）
  - 全量导出 / 生成安全副本前（备份包里不再带残留）
  - 恢复备份后（老备份里的残留不会被带回来）
  - 同时移除已废弃的 `soft_delete()` / `clear_folder_messages()`，删除只有「移入废件箱」和「彻底删除」两条路
  - 新增 `PRAGMA secure_delete = ON`：彻底删除时把旧内容清零，而不是只标成空闲页
- **打包友好（不再依赖开发环境的环境变量）**：所有环境变量都有默认值，目标机器不设也能直接跑
  - 数据目录改为「环境变量 → config.json → 旧版 `./data` → 用户目录旧库 → 安装目录 `data` → 平台默认目录」，不再假设当前工作目录可写（双击启动时 CWD 常常是 `System32` / `/`）
  - 新增可选配置文件 `config.json`（平台配置目录），支持 `bind` / `data_dir` / `open_browser`
  - 端口被占用时自动改用系统分配的端口，不再启动即失败
  - 日志同时写 `<数据目录>/server.log`（>5MB 自动轮转），解决打包后没有控制台的问题
  - 登录页的绑定地址改从 `AppState` 读取，不再重复读环境变量
- **启动失败可见化**：
  - 数据目录不可写时，日志退到系统临时目录 `wormail-server.log`（否则连日志都没有）
  - 启动失败会弹**原生对话框**（Windows `MessageBoxW` / macOS `osascript` / Linux `zenity|kdialog|xmessage`），内容为原因 + 数据目录 + 日志路径 + 可尝试的修复方式；无图形环境时自动跳过（stderr 与日志仍然完整）
  - Windows release 构建不再弹出黑窗口（`windows_subsystem = "windows"`），因此日志与弹窗是唯一的错误出口
- **单实例**：数据目录里用 `wormail.lock` 加排他锁（Unix `flock` / Windows `LockFileEx`），进程崩溃自动释放
  - 第二个实例发现锁被持有，就读取 `server.url` 把已有页面重新打开一次然后退出（退出码 0），不会争抢同一个数据库；与「端口降级」也能正确配合
- **局域网未设密码的警示**：绑定非 loopback 且没设访问密码时，启动日志出一条明确 WARN，前端顶栏出现**常驻红色横幅**（带「立即设置密码」按钮），不再只有 12 秒就消失的提示
- **打包脚本**：`scripts/package.sh`
  - Linux → `dist/wormail-<ver>-linux-<arch>.tar.gz`（含二进制、README、`config.example.json`、`wormail.desktop`、如何运行说明）
  - macOS → `.app` 包 + 便携版目录 zip；Windows → zip
  - `--vendored-openssl`：把 OpenSSL 静态编进二进制（已验证 `ldd` 不再依赖 `libssl.so`），适合发给不确定发行版的目标机；Windows/macOS 本来就用系统 TLS（SChannel / Security.framework）
- **Windows 安装包**（GitHub Actions + Inno Setup 6）
  - `.github/workflows/windows-installer.yml`：windows-latest 构建 + 单元测试 + 打 `setup.exe`，支持 tag 触发与手动触发
  - `packaging/windows/wormail.iss`：per-user 安装（免管理员）、开始菜单/桌面快捷方式、覆盖安装与卸载前终止运行实例、卸载时可选择删除全部本地数据（默认保留）
  - `scripts/package-windows.ps1`：本地 Windows 一键出包
  - 静态 CRT（`+crt-static`），目标机不需要 VC++ 运行库；共用文案抽到 `packaging/common/`

## v1.1.1 修复摘要（无新功能，仅修 bug 与逻辑）

- **备份/恢复重做**：移除选择性导出与合并(merge)恢复，只保留「全量备份 / 整库替换」，消除同名文件夹误合并、悬空父文件夹、统计口径不一致等问题
- **恢复安全**：替换前自动生成安全副本（单槽）、设置里一键撤销；空库备份默认拒绝覆盖；恢复后自动清空本机密钥解不开的密码并提示重填；侧栏显示红钥匙
- **流式传输**：导出/上传边传边处理，整库不再读进内存
- **文件夹导出**：右键改为打包当前文件夹本级邮件为 zip（`账户-父目录-文件夹.zip`），不再逐个写 .eml
- **账户健康**：保存后自动测试连接；测试/收取/发送结果记入账户（`last_ok_at` / `last_error`），失败显示红色警告图标，右下角长提示按 auth/key/network 给建议
- **文件夹双计数**：灰圈=已读数，红圈=未读数，悬停看「共 N / 已读 X / 未读 Y」
- **通讯录**：分页数字修正；联系人弹窗说明排版修复
- 修复：老库 `contacts.group_id` 迁移顺序导致启动失败；`/api/export/*` 路径式接口移除

## v1.1 更新摘要

- 新增**通讯录**：收发信自动收集、分组管理（右键重命名/删除）、写信收件人自动补全、历史邮件补收
- 阅读器新增**回复 / 转发**：自动带 `Re:`/`Fwd:` 主题、引用原文，转发自动带上原邮件附件
- 左侧栏改为「账户 / 通讯录」分页并支持拖拽调宽；邮件列表与阅读区之间的分栏也可拖拽
- 滚动条统一为跟随主题的细样式
- 修复：老库升级时先建索引导致 `no such column: group_id` 的启动失败

---

## 一、已完成的功能

### 1. 账户

- 多账户管理：`local`（虚拟账户，仅用于导入 .eml）/ `pop3` / `imap`
- 新建 / 编辑 / 删除账户，密码使用 **AES-256-GCM** 加密存储，接口永不返回明文
- 常见邮箱服务器自动填充：QQ / Foxmail / 163 / 126 / yeah.net / sina / Gmail / Outlook / 腾讯企业邮
  - 按邮箱域名自动填收发服务器、端口
  - SSL 按端口自动推断（993/995/465 开启，143/110/25/587 关闭），也可手动修改
- 「测试连接」走真实网络：
  - 收件：POP3 登录 + STAT / IMAP 登录 + SELECT INBOX
  - 发件：SMTP 连接 + 认证（465 隐式 TLS，587 STARTTLS）
- **保存后自动测试**：新建/编辑非 local 账户后自动跑一次连接测试；失败只提示，不阻止保存
- **账户健康状态**：每次测试 / 收取 / 发送都会记录结果
  - 成功：记录 `last_ok_at`，清空错误
  - 失败：保存原因与分类（`key` 密钥不匹配 / `auth` 认证失败 / `network` 网络）
  - 失败时侧栏账户前显示**红色警告图标**，悬停看原因，点击重新测试
  - 错误提示在右下角，与普通提示同款但停留 10 秒，并按分类给出建议：
    - 密码错 → 提示 QQ/163 要填授权码
    - 网络错 → 提示检查服务器/端口/SSL
    - 密钥错 → 提示重新填写密码

### 2. 文件夹

- 每个账户默认自带 4 个系统文件夹，**不可删除**：收件箱 / 草稿箱 / 发件箱 / 废件箱
- 自定义文件夹、无限层级子文件夹、账户可折叠（折叠状态记忆在 localStorage）
- 文件夹右键（或 `⋯`）菜单：
  - 新建子文件夹
  - 重命名
  - 全部标记已读（含子文件夹）
  - 导出 .eml…（浏览器选择目录，逐个写出）
  - 删除所有邮件（普通文件夹 → 移入废件箱；废件箱 → 彻底删除）
  - 删除文件夹（系统文件夹禁用）
- 文件夹图标（Lucide 风格内联 SVG）
- 右侧两个计数互不干扰：**灰底圆圈 = 已读数**，**红色圆圈 = 未读数**；悬停显示「共 N 封 · 已读 X · 未读 Y」

### 3. 邮件

- 列表：分页、搜索（主题/发件人/正文）、未读主题蓝色、选中背景加深、列表独立滚动
- 阅读器：HTML 沙箱 iframe（禁脚本）、纯文本，正文自动撑满可用高度
- **图片策略**：
  - 内联图片（`cid:`）自动改写为鉴权附件接口，正常显示（iframe 需要同源才能带上登录 Cookie）
  - 外部图片默认拦截（防追踪像素），可在「设置 → 邮件图片」开启，修改后立即生效并记忆在本机
  - 拦截时工具栏显示「外部图片已拦截」
- 阅读器顶部按钮：**回复**（填好收件人与 `Re:` 主题，正文顶部引用原文）/ **转发**（`Fwd:` 主题、原文引用，并自动带上原邮件附件）；HTML 正文引用时自动转纯文本
- 附件：图片 / PDF / 文本 / 音视频在线预览（>20MB 仅下载），中文文件名兼容
- 邮件操作（列表中右键或 `⋯`，不再放在阅读器顶部）：
  - 标星 / 取消标星
  - 标记为已读 / 未读
  - 移动到任意文件夹（仅排除当前文件夹）
  - 下载 .eml
  - 删除
- **删除规则**：
  - 普通文件夹删除 → 移入废件箱
  - 废件箱内删除 → 彻底删除，并清除该邮件的 POP3 UIDL 记录
    → 下次 POP3 收取会把邮件重新下载回来（等同恢复）
- 写邮件：占满主区域的整页编辑（仿 QQ 邮箱）
  - 发件账户 / 收件人 / 抄送 / 密送 / 主题 / 正文
  - 附件：点「添加附件」或直接拖拽文件到写信区域
  - **SMTP 真实发送**，成功后自动把发出的原文（含附件）存入发件箱
  - 也可保存草稿（含附件，附件写入 attachments 表并可下载）

### 4. 数据导入 / 导出 / 恢复

- **导入 .eml**：浏览器选择文件（多选）或整个文件夹（含子目录），上传解析
  - 账户内按 `message_id`（无则内容 SHA-256）去重，同批重复也跳过
  - 后台任务 + 进度条
- **导出（仅全量）**：
  - 一个备份包含全部：账户、文件夹、邮件、附件、通讯录、分组、同步状态、POP3 去重记录、设置
  - 服务端 `VACUUM INTO` 生成快照，**流式**回传（不把整库读进内存），带 `Content-Length` 进度
  - 浏览器选择保存位置（File System Access API，不支持时降级下载）
- **恢复备份（仅全量替换）**：
  - 上传**流式落盘**，先预览：账户列表 + 文件夹树 + 每夹邮件数 + 附件数 + 联系人/分组数 + 文件大小
  - 恢复前**自动生成安全副本**（`data/backups/pre-restore.db`），替换失败不会破坏旧库
  - 恢复后逐个试解密账户密码：本机密钥解不开的**自动清空**，提示需要重填的邮箱；侧栏对应账户显示**红色钥匙**
- **一键撤销**：设置 → 安全副本，显示副本时间/大小，点「一键撤销上次恢复」即可换回；撤销前的数据会成为新的安全副本，可来回切换
- **按文件夹导出压缩包**：文件夹右键「导出为压缩包…」→ 只打包**本级**邮件（不含子文件夹），下载 `账户-父文件夹-文件夹.zip`
  - 备份为本项目完整 SQLite，可跨机迁移；密码密文依赖本机 `crypto.key`，恢复后需重新填写

### 5. 邮件同步

- **POP3**
  - UIDL 增量：已收过的邮件不再下载，第二次起基本秒回
  - 3 条连接并行下载，最新邮件优先
  - 进度浮层：已处理/总数、新增/跳过/失败
  - 时间还原：优先 `Date`，缺失时用最后一个 `Received` 头，两者都没有则留空（显示 `—`），不再伪造成当前时间
- **IMAP**
  - 自研精简 IMAP 客户端（LOGIN / LIST / SELECT / UID SEARCH / UID FETCH）
    - 兼容 139 / 163 要求的 `ID` 命令（否则 `SELECT` 报 Unsafe Login）
    - 容错解析，不再依赖第三方库的严格 tag 校验
  - 服务器文件夹自动映射（INBOX/已发送/草稿箱/已删除/垃圾邮件；modified-UTF7 名称自动解码）
  - 与本地默认系统文件夹合并，不产生「收件箱 + INBOX」重复
  - `UIDVALIDITY` 校验 + `last_uid` 增量
  - 保留服务器 `\Seen` / `\Flagged` 状态
  - 每个文件夹独立连接，单个文件夹异常不影响其它文件夹
- **定时收取**：POP3 / IMAP，间隔 0（关闭）/ 1 / 5 / 15 / 30 / 60 分钟，服务端调度

### 6. 设置

- 顶栏「设置」集中入口：
  - 数据：导入 .eml / 导出备份 / 恢复备份
  - 通讯录：自动收集开关 / 从历史邮件补收联系人
  - 配色：默认浅色、夜间、暖阳、薄荷、玫瑰（背景、面板、边框、**文字颜色**、提示条全部随主题）
  - 定时收邮件：POP3/IMAP 自动收取间隔

### 7. 通讯录

- **左侧栏**：顶部固定「写邮件」+ 「账户 / 通讯录」两个分页（内容独立滚动），右边缘可拖拽调宽（双击恢复默认，宽度记忆在 localStorage）
- **邮件列表宽度可调**：列表与阅读区之间的分割线可左右拖动（双击恢复默认），宽度记忆在 localStorage
- **滚动条**跟随主题配色（细滚动条，悬停加深）
- **全局通讯录**（跨账户共用），位于左侧栏的「通讯录」分页
  - 搜索姓名 / 邮箱（即时过滤）
  - **分组**：顶部 chips 为「全部 / 未分组 / 各分组 / ＋分组」，右键分组可重命名、删除（删除分组只把成员变回未分组，不删联系人）
  - 「＋」手动新建（自动归入当前分组），点击联系人直接写信并填成 `名字 <邮箱>`
  - **右键菜单**：写邮件 / 编辑 / 移动到分组… / 删除（行内不再放小图标）
- **自动收集**（设置里可开关，默认开启）
  - 收信 / 发信 / 导入 .eml 时，把发件人与收件人（含抄送）加入通讯录
  - 有 `From` 显示名时用它；没有时从邮箱本地部分取名（`zhang.san@x.com` → `zhang san`）
  - 自动跳过本机账户自己的地址；草稿不收集
  - 邮件头里的可信显示名会替换之前从邮箱猜出来的名字；**用户手工改过的名字绝不覆盖**（手工新建/编辑的 `is_auto=0`）
  - 老库可用「从历史邮件补收联系人」一次性回填
- **写信自动补全**：收件人 / 抄送 / 密送输入框内按姓名或邮箱搜索，弹出推荐列表，支持 `↑ ↓` 选择、`Enter` / `Tab` 采用、`Esc` 关闭，逗号后的新地址独立匹配

接口：`GET/POST /api/contacts`、`GET /api/contacts/suggest`、`PUT/DELETE /api/contacts/{id}`、`PUT /api/contacts/{id}/group`、`POST /api/contacts/backfill`、`GET/POST /api/contact-groups`、`PUT/DELETE /api/contact-groups/{id}`

数据：`contacts` 表（`email` 大小写不敏感唯一 + `name` + `is_auto` + `group_id`）、`contact_groups` 表（名称不区分大小写唯一），分组删除时联系人自动回到未分组（`ON DELETE SET NULL`）

---

## 二、技术栈

| 层 | 选型 |
|---|---|
| HTTP | axum 0.8 |
| 运行时 | tokio 1 |
| 数据库 | rusqlite 0.43（bundled SQLite，WAL + 外键） |
| 邮件解析 | mail-parser 1.0（GBK/GB2312 等完整编码） |
| 发信 | lettre 0.11 + native-tls |
| 收信 | POP3 自研客户端 / IMAP 自研客户端（native-tls） |
| 加密 | aes-gcm（AES-256-GCM） |
| 前端 | 原生 HTML/CSS/JS，rust-embed 内嵌进二进制 |
| 日志 | tracing + tracing-subscriber |

---

## 三、目录结构

```
src/
├── main.rs            # 启动：初始化、axum、定时收取调度
├── lib.rs             # AppState、build_app
├── config.rs          # 端口/数据目录
├── crypto.rs          # AES-256-GCM 密码加密
├── models.rs          # 数据结构
├── db/
│   ├── schema.sql     # 表结构（含 contacts / contact_groups / pop3_seen / pop3_uids）
│   ├── mod.rs         # 连接、迁移、默认文件夹
│   └── queries.rs     # 全部 SQL
├── api/               # accounts / contacts / folders / messages / import_export / settings / config / qr
├── mail/
│   ├── parser.rs      # .eml 解析（Date 缺失用 Received 兜底）
│   ├── pop3_sync.rs   # POP3 收取（UIDL 增量 + 并行）
│   ├── imap_sync.rs   # IMAP 同步（自研客户端）
│   └── smtp_send.rs   # SMTP 发送
├── import.rs          # 导入流程
├── instance.rs        # 单实例文件锁 / server.url
├── autostart.rs       # Windows 开机自启动（HKCU Run，仅 cfg(windows)）
├── tray.rs            # Windows 托盘（图标 / 右键菜单，仅 cfg(windows)）
└── export.rs          # 导出 / 备份 / 恢复 / 预览
frontend/              # index.html / style.css / app.js
tests/api_tests.rs     # 端到端测试
scripts/gen_fixtures.py# 生成样例 .eml
scripts/package.sh     # 打包成可直接运行的 tar.gz / zip / .app
scripts/package-windows.ps1         # 本地 Windows 出安装包
packaging/windows/wormail.iss       # Inno Setup 安装包脚本（简体中文）
packaging/windows/wormail.ico       # 程序/快捷方式/安装包图标
packaging/windows/wormail-preview.png  # 图标预览
packaging/windows/ChineseSimplified.isl  # 安装向导中文
scripts/gen_icon.py                 # 生成 .ico（无第三方依赖）
packaging/common/                   # 安装包共用文案（如何运行 / config 示例）
.github/workflows/                  # CI：Windows 安装包 + 单元测试
Dockerfile / compose.yaml / dev.sh  # 开发环境
```

---

## 四、运行

```bash
# 构建并启动开发容器
./dev.sh build
./dev.sh up

# 启动服务（后台，日志 data/server.log）
./dev.sh serve
./dev.sh logs
./dev.sh stop
```

- 访问地址：<http://127.0.0.1:8765>
- 环境变量（优先级最高，没设也有默认值，不影响打包后直接运行）：
  - `WORMAIL_BIND`（默认 `127.0.0.1:8765`）：首选端口被占用时自动改用系统分配的端口
  - `WORMAIL_DATA`（未设置时见下方「数据目录」）
  - `WORMAIL_OPEN_BROWSER=0` 可关闭自动开浏览器
  - `WORMAIL_COOKIE_SECURE=1`：反向代理 HTTPS 场景给 Cookie 加 `Secure`
  - `RUST_LOG`：日志级别（默认 `wormail=info,tower_http=info`）
- 配置文件（可选）：`<平台配置目录>/config.json`
  - Linux `~/.config/wormail/config.json`（或 `$XDG_CONFIG_HOME/wormail/config.json`）
  - macOS `~/Library/Application Support/wormail/config.json`
  - Windows `%APPDATA%\wormail\config.json`
  - 内容示例：`{ "bind": "127.0.0.1:8765", "data_dir": "/path/to/data", "open_browser": true }`
- 数据目录（决定数据库、`crypto.key`、`server.log` 的位置）依次尝试：
  1. 环境变量 `WORMAIL_DATA`
  2. 配置文件里的 `data_dir`（相对路径按配置文件所在目录解析）
  3. 旧版工作目录下的 `./data`（存在就继续用，保证开发/升级不丢数据）
  4. 用户目录下已有旧库 `%LOCALAPPDATA%\wormail\wormail.db`（1.2.0 及更早的位置，继续用）
  5. **程序所在目录下的 `data`**（便携模式：数据跟着安装目录走，Windows 默认就是这里）
  6. 平台默认目录：Linux `~/.local/share/wormail`、macOS `~/Library/Application Support/wormail`、Windows `%LOCALAPPDATA%\wormail`
  - 步骤 5 会先做一次「建目录 + 写探针文件」的可写性检查：装在 `C:\Program Files` 又不以管理员运行时自动跳到步骤 6，日志里写明原因
- 日志：同时写 stdout 与 `<数据目录>/server.log`（超过 5MB 自动留一份 `.log.1`；数据目录不可写时退到系统临时目录的 `wormail-server.log`）
- 单实例：同一个数据目录同时只能跑一个进程；再次双击/启动只会把已有页面重新打开

打包（目标机不需要 Rust，也不需要设置环境变量）：

```bash
./scripts/package.sh                    # 产物在 dist/
./scripts/package.sh --vendored-openssl # Linux：OpenSSL 静态链接，免装 libssl
```

### Windows 安装包（GitHub Actions）

用 GitHub 的 Windows 机器构建，不需要本地 Windows：

1. 仓库推到 GitHub（当前仓库没有 remote）
2. 触发：推一个 `v*` 开头的 tag，或在 Actions 页面手动 **Run workflow**
3. 产物（artifact `wormail-windows-installer`）：
   - `wormail-<版本>-windows-x64-setup.exe` —— 安装包
   - `wormail-<版本>-windows-x64-portable.zip` —— 便携版

安装包行为（`packaging/windows/wormail.iss`）：

- 装到 `%LOCALAPPDATA%\Programs\wormail`，**不需要管理员权限、不弹 UAC**；安装目录可自选，数据默认在该目录下的 `data`
- 安装向导为**简体中文**，含程序图标
- 开始菜单快捷方式；桌面快捷方式为可选项
- 覆盖安装 / 卸载前自动 `taskkill` 掉正在运行的实例（否则 exe 被占用）
- 卸载分两个界面：确认卸载 → 选择「保留/删除本地数据」，两步都能取消；只有选「删除」并确定才删
  `<安装目录>\data`、`%LOCALAPPDATA%\wormail`、`%APPDATA%\wormail`（config.json）；
  在 `config.json` 里自定义过 `data_dir` 的目录无法自动识别，需手动删除
- `RUSTFLAGS=-C target-feature=+crt-static`：VC++ 运行时静态链接，目标机不用装 VC++ 运行库
- 仅支持 Windows 10/11 x64（Rust 1.98 不再支持 Win7/8）

本地构建（有 Windows 电脑时）：

```powershell
powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1
```

需要 Rust(MSVC) + [Inno Setup 6](https://jrsoftware.org/isdl.php)。

已知限制：安装向导界面为英文（Inno Setup 官方不带简体中文翻译）；exe 未做代码签名，首次运行会出 SmartScreen「Windows 已保护你的电脑」，需点「更多信息 → 仍要运行」。

---

## 五、测试

```bash
./dev.sh run cargo test
```

当前：**51 个测试全部通过**（20 个单元 + 31 个集成），覆盖：

- 密码加解密、hex、SHA-256 兜底
- .eml 解析：GBK 中文、HTML、附件、无 Message-ID、Received 时间兜底、损坏输入
- 账户/文件夹 CRUD、默认文件夹、系统文件夹删除保护、子文件夹、级联删除
- 导入去重（跨批次 + 同批次）、目录递归、上传接口、非 .eml 忽略
- 邮件列表/详情/raw/附件下载/已读/星标/搜索
- 删除流向（普通文件夹 → 废件箱；废件箱 → 永久删除 + 清 UIDL）
- 账户健康状态：错误分类（auth/key/network）、测试结果记录、成功后清空
- 访问密码：首次设置、登录、错误密码、会话校验、改密后旧会话失效、登出、关闭密码保护
- 全量快照导出（流式 + Content-Length）、备份预览（含通讯录/分组计数）、整库替换恢复
- 安全副本生成、一键撤销（可来回切换）、跨机恢复时清空解不开的密码
- 文件夹导出 zip（仅本级、不含子文件夹、文件名含账户与文件夹）
- 草稿（含附件）、发送参数校验、连接测试
- IMAP 文件夹类型识别、modified-UTF7 解码、LIST 引号解析
- POP3 UIDL 解析
- 通讯录：CRUD、大小写不敏感去重、从邮箱猜名字、自动补全排序、导入自动收集、自己地址不入库、关闭开关后不再收集、可信显示名覆盖猜名、不覆盖用户改名、历史补收
- 通讯录分组：创建/重命名/删除、重名拒绝、分组计数、联系人移入/移出、删除分组保留联系人、外键校验
- 软删除清理：启动时清除老库残留、导出快照不含残留、恢复老备份后不残留、删除流程不产生软删除
- 打包友好配置：监听地址 loopback 判断、平台目录可用性
- 单实例：同一数据目录第二次获取锁被拒、`server.url` 读写与非法内容忽略
- 托盘「重置访问密码」：清空密码与会话、可重新设置密码；`config.json` 写回 bind 时保留其它字段
- 手机访问二维码：SVG 接口与 `/qr` 页面、`share_url` 字段、`/api/config` 的路径/来源字段、指定不存在网卡 IP 时回落

---

## 六、已知问题（v1.2.0）

1. 备份只支持**整库导出 / 整库替换**：不再支持选择性导出与合并恢复；部分归档请用「文件夹右键 → 导出为压缩包」[已完成]
2. 恢复是破坏性操作，依赖安全副本兜底；安全副本只保留 1 份（最近一次替换前）[已完成]
3. IMAP 首次全量同步较慢（约 1 封/秒，取决于服务器），尚未做多连接并行 
4. IMAP 状态回写未实现：本地标已读/星标不会同步回服务器 [不打算做]
5. 历史软删除数据（`is_deleted = 1`）仍残留在库中，界面上不可见 [已完成：启动、导出、恢复时自动彻底清除]
6. POP3 采用「全量 UIDL 对比 + 本地去重」，首次收取大邮箱耗时较长
7. 通讯录为全局单本（分组是全局的），暂不支持按账户隔离；自动收集只在入库时触发，关闭期间错过的地址需手动「从历史邮件补收」 [已完成]
8. HTTPS 尚未内置：局域网/VPN 下走 HTTP；需要 HTTPS 时请置于反向代理后，并设置 `WORMAIL_COOKIE_SECURE=1`
10. 一次性导入大量 .eml 曾报 `Failed to fetch` / `File name too long`：分别由「单请求超过 64MB body limit」和「临时文件名过长」引起 [已完成：v1.2.4 改为分批上传 + 流式落盘 + 临时名截断]
11. 邮件正文中的**相对路径图片**（如 `src="/x.png"`）仍无法显示，属邮件本身问题 [已完成]
12. IMAP 按 `(account_id, message_id)` 去重：139 / 163 / QQ 这类「一封邮件只属于一个文件夹」的普通收件箱无影响；但 **Gmail** 等「同一封邮件会同时出现在多个文件夹（所有邮件 / 标签 / 星标）」的邮箱，本地只会把它放进**最先同步到的那个文件夹**，其它文件夹的列表与未读数会缺少这封。暂未改为按文件夹去重。

---

## 七、后续计划

1. **邮件标签**：自定义标签、多标签归档、按标签筛选
2. IMAP 状态回写（`UID STORE \Seen / \Flagged`）与多连接并行同步
3. 邮件规则 / 过滤器（自动归档、标记）
4. 通讯录 vCard 导入导出 【暂无计划做】
5. 备份加密口令（导出时设密码，带钥匙加密备份）【不计划做】
6. **待办：所有配置强制放到安装目录**（用户 2026-12 决定先用便携版，暂不实施）
   - 目标：`config.json`、数据、日志全部在 `<安装目录>` 下，设置页「当前配置」收敛成固定几条路径
   - 三种候选方案
     - 1）严格便携：安装目录不可写（如 Program Files 且非管理员）就拒绝启动并提示换目录
     - 2）数据回退用户目录、`config.json` 留安装目录（只读时托盘改绑定会失败并提示）
     - 3）`config.json` 固定、`data_dir` 可另行指定（数据可放别的盘）
   - 老数据迁移：a 移动到安装目录 / b 复制一份并保留旧目录 / c 不迁移（优先 b）
   - 配置文件位置候选：`<安装目录>\config.json` 或 `<安装目录>\data\config.json`
   - 待定：`WORMAIL_DATA` / `WORMAIL_BIND` 环境变量是否保留覆盖能力；多用户共用安装目录是否可接受
   - 落地时要同步：卸载脚本（删数据时连带 `config.json`）、旧位置清理提示、README 与「如何运行.txt」

## 八、开发约定

- 发版走 GitHub Actions，不在本地交叉编译：改 `Cargo.toml` 与 `packaging/windows/wormail.iss` 的版本号 → 提交 → `git tag -f vX.Y.Z` → push main 与 tag（触发 `.github/workflows/windows-installer.yml`）→ `gh run watch` → `gh run download -n wormail-windows-installer` → `gh release create` 附上 setup.exe 与便携 zip
- 未经用户明确同意，不自动提交、不发版、不重新出包（本地 build/test 用于验证除外）
- 本地开发/测试环境：docker 容器 `wormail-dev`，`./dev.sh run cargo test`

---

*文档版本：v1.2.6*
