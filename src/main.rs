// Windows release 构建不弹控制台窗口：启动失败靠日志 + 原生弹窗提示
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Context, Result};
use wormail::config::{self, Config};
use wormail::db::queries;
use wormail::instance::{self, Instance};
use wormail::{build_app, AppState};

#[cfg(windows)]
type TrayRequest = wormail::tray::Request;

// 非 Windows 平台没有托盘，但主循环的 match 分支要保持同一套形状
#[cfg(not(windows))]
#[allow(dead_code)]
enum TrayRequest {
    SetBind {
        bind: String,
        reply: std::sync::mpsc::Sender<Result<String, String>>,
    },
    ResetPassword {
        reply: std::sync::mpsc::Sender<Result<(), String>>,
    },
}

/// 日志实际写入的位置（主日志打不开时会退到临时目录）。
struct LogTarget {
    path: PathBuf,
    fallback: bool,
}

/// 日志同时写到 stdout 和 `<数据目录>/server.log`（打包后双击启动没有控制台，
/// 必须落盘才可能排查问题）。
#[derive(Clone)]
struct TeeWriter {
    file: Option<Arc<Mutex<std::fs::File>>>,
}

impl TeeWriter {
    fn new(path: &Path) -> Option<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok()?;
        }
        // 简单滚动：超过 5MB 就留一份上一版日志
        if let Ok(meta) = std::fs::metadata(path) {
            if meta.len() > 5 * 1024 * 1024 {
                let rotated = path.with_extension("log.1");
                let _ = std::fs::remove_file(&rotated);
                let _ = std::fs::rename(path, &rotated);
            }
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok()?;
        Some(Self {
            file: Some(Arc::new(Mutex::new(file))),
        })
    }

    fn stdout_only() -> Self {
        Self { file: None }
    }
}

struct TeeGuard {
    file: Option<Arc<Mutex<std::fs::File>>>,
}

impl Write for TeeGuard {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        {
            let mut stdout = std::io::stdout();
            let _ = stdout.write_all(buf);
            let _ = stdout.flush();
        }
        if let Some(file) = &self.file {
            if let Ok(mut file) = file.lock() {
                let _ = file.write_all(buf);
                let _ = file.flush();
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let _ = std::io::stdout().flush();
        if let Some(file) = &self.file {
            if let Ok(mut file) = file.lock() {
                let _ = file.flush();
            }
        }
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for TeeWriter {
    type Writer = TeeGuard;

    fn make_writer(&'a self) -> TeeGuard {
        TeeGuard {
            file: self.file.clone(),
        }
    }
}

fn init_logging(data_dir: &Path) -> LogTarget {
    let primary = config::log_path(data_dir);
    let (writer, target) = match TeeWriter::new(&primary) {
        Some(writer) => (
            writer,
            LogTarget {
                path: primary.clone(),
                fallback: false,
            },
        ),
        None => {
            // 数据目录不可写（打包后最常见的启动失败原因）：日志退到临时目录，
            // 至少留下可排查的痕迹。
            let fallback = std::env::temp_dir().join("wormail-server.log");
            let writer = TeeWriter::new(&fallback).unwrap_or_else(TeeWriter::stdout_only);
            (
                writer,
                LogTarget {
                    path: fallback,
                    fallback: true,
                },
            )
        }
    };

    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "wormail=info,tower_http=info".into());
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(std::io::stdout().is_terminal())
        .with_writer(writer)
        .init();

    if target.fallback {
        tracing::warn!(
            "无法写入 {}（数据目录不可写？），日志改写到 {}",
            primary.display(),
            target.path.display()
        );
    }
    target
}

/// 安装器/卸载器调用的命令行子命令。返回 Some(退出码) 表示处理完直接退出。
///
/// 打包后是 windows_subsystem = "windows"，没有控制台，println/eprintln 可能不可用，
/// 因此输出优先写到 `--out <文件>`，控制台输出只做 best-effort。
fn handle_cli() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        return None;
    }

    let value_after = |flag: &str| -> Option<String> {
        args.iter()
            .position(|arg| arg == flag)
            .and_then(|index| args.get(index + 1).cloned())
    };
    let out_file = value_after("--out");
    let emit = |text: &str| {
        if let Some(path) = &out_file {
            let _ = std::fs::write(path, text);
        } else {
            let _ = writeln!(std::io::stderr(), "{text}");
        }
    };

    if args.iter().any(|arg| arg == "--check-data-dir") {
        let Some(dir) = value_after("--check-data-dir") else {
            emit("用法: wormail --check-data-dir <绝对路径>");
            return Some(2);
        };
        return Some(match config::validate_data_dir(Path::new(&dir)) {
            Ok(()) => {
                emit("");
                0
            }
            Err(err) => {
                emit(&err);
                1
            }
        });
    }

    if args.iter().any(|arg| arg == "--print-data-dir") {
        let cfg = Config::load();
        let path = cfg.data_dir.to_string_lossy().to_string();
        if let Some(out) = &out_file {
            let _ = std::fs::write(out, &path);
        } else {
            let _ = writeln!(std::io::stdout(), "{path}");
        }
        return Some(0);
    }

    if args.iter().any(|arg| arg == "--init-config") {
        let Some(data_dir) = value_after("--data-dir") else {
            emit("用法: wormail --init-config --data-dir <绝对路径> [--install-dir <绝对路径>]");
            return Some(2);
        };
        let data_dir = PathBuf::from(data_dir);
        if let Err(err) = config::validate_data_dir(&data_dir) {
            emit(&err);
            return Some(1);
        }
        let install_dir = value_after("--install-dir")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|exe| exe.parent().map(Path::to_path_buf))
            })
            .unwrap_or_else(|| PathBuf::from("."));
        let config_path = config::platform_config_dir().join(config::CONFIG_FILE);
        return Some(
            match config::write_initial_config(&config_path, &data_dir, &install_dir) {
                Ok(()) => {
                    emit("");
                    0
                }
                Err(err) => {
                    emit(&format!("写入配置失败: {err:#}"));
                    1
                }
            },
        );
    }

    None
}

#[tokio::main]
async fn main() {
    if let Some(code) = handle_cli() {
        std::process::exit(code);
    }
    // 开机自启动（托盘勾选后由注册表拉起）时不自动打开浏览器
    let autostart = std::env::args().any(|arg| arg == "--autostart");
    let config = Config::load();
    let log = init_logging(&config.data_dir);
    let data_dir = config.data_dir.clone();

    if let Err(err) = run(config, autostart, &log).await {
        let message = format!(
            "wormail 启动失败：{err:#}\n\n数据目录：{}\n日志：{}\n\n\
             可以尝试：\n\
             1) 把数据目录换成可写位置（环境变量 WORMAIL_DATA 或 config.json 的 data_dir）\n\
             2) 换个端口（WORMAIL_BIND 或 config.json 的 bind）\n\
             3) 把上面的日志文件发给开发者",
            data_dir.display(),
            log.path.display(),
        );
        tracing::error!("{message}");
        eprintln!("{message}");
        show_fatal_dialog(&message);
        std::process::exit(1);
    }
}

async fn run(config: Config, autostart: bool, log: &LogTarget) -> Result<()> {
    tracing::info!(
        "配置文件: {}（{}）",
        config.config_path.display(),
        if config.config_path.exists() {
            "已找到"
        } else {
            "不存在，使用默认值"
        }
    );
    if autostart {
        tracing::info!("由开机自启动拉起，不自动打开浏览器");
    }
    if config.portable_data_dir {
        tracing::info!("便携模式：配置与数据都在程序目录（{}）", config.install_dir.display());
    }
    tracing::info!(
        "数据目录: {}（监听: {}，日志: {}）",
        config.data_dir.display(),
        config.bind,
        log.path.display()
    );

    if let Err(err) = config::ensure_initial_config(&config) {
        tracing::warn!("初始化配置文件失败（数据仍可正常使用）: {err:#}");
    }

    // 双保险的另一半：安装器校验过，运行时再校验一次（权限可能被改/盘可能只读）。
    if let Err(reason) = config::validate_data_dir(&config.data_dir) {
        let mode_hint = if config.portable_data_dir {
            "（便携版）"
        } else {
            ""
        };
        let message = format!(
            "{reason}\n\n请编辑配置文件{mode_hint}：\n{}\n\n把 \"data_dir\" 改成一个可写目录（或删除该字段使用默认目录），保存后重启 wormail。",
            config.config_path.display()
        );
        return Err(anyhow!(message));
    }

    if !config::config_dir_writable(&config.config_path) {
        tracing::warn!(
            "配置目录不可写（{}）：托盘修改监听地址等设置将无法保存",
            config.config_path.display()
        );
    }

    std::fs::create_dir_all(&config.data_dir)
        .with_context(|| format!("无法创建数据目录 {}", config.data_dir.display()))?;

    // 单实例：第二个实例不碰数据库，直接打开已有实例的页面
    let _instance_guard = match Instance::acquire(&config.data_dir)
        .with_context(|| format!("无法在 {} 上加单实例锁", config.data_dir.display()))?
    {
        Instance::Acquired(guard) => guard,
        Instance::AlreadyRunning(url) => {
            let url = url.unwrap_or_else(|| browse_url(&config.bind, None));
            tracing::info!("wormail 已在运行：{url}（本次启动只打开页面）");
            if config.open_browser && !autostart {
                if let Err(err) = open::that(&url) {
                    tracing::info!("无法自动打开浏览器（{err}），请手动访问 {url}");
                }
            }
            return Ok(());
        }
    };

    let state = AppState::from_config(&config)
        .with_context(|| format!("初始化数据目录 {} 失败", config.data_dir.display()))?;
    let app = build_app(state.clone());

    spawn_scheduler(state.clone());

    let (quit_tx, mut quit_rx) = tokio::sync::oneshot::channel::<()>();
    #[allow(unused_mut)]
    let mut quit_tx = Some(quit_tx);
    // 非 Windows 没有托盘：把 sender 留着，让 quit_rx 永远不触发
    #[cfg(not(windows))]
    let _keep_quit = quit_tx.take();
    let (request_tx, mut request_rx) = tokio::sync::mpsc::unbounded_channel::<TrayRequest>();
    let _keep_requests = request_tx.clone();

    let mut current_bind = config.bind.clone();
    let mut pending_reply: Option<std::sync::mpsc::Sender<Result<String, String>>> = None;
    let mut tray_started = false;
    let mut first_run = true;

    'outer: loop {
        let (listener, port_fallback) = match bind_listener(&current_bind).await {
            Ok(value) => value,
            Err(err) => {
                if let Some(reply) = pending_reply.take() {
                    let _ = reply.send(Err(format!("{err:#}")));
                }
                // 切到局域网失败时退回本机，保证应用还能用
                if !config::bind_is_loopback(&current_bind) {
                    let port = port_of(&current_bind);
                    current_bind = format!("127.0.0.1:{port}");
                    tracing::warn!("绑定 {current_bind} 失败（{err:#}），已退回仅本机访问");
                    continue 'outer;
                }
                return Err(err);
            }
        };

        let addr = listener.local_addr()?;
        if port_fallback {
            tracing::warn!("端口被占用，已改用系统分配的端口 {addr}");
        }
        let url = browse_url(&current_bind, Some(addr));
        let actual_bind = actual_bind_string(&current_bind, addr);
        state.set_bind(&actual_bind);
        instance::write_url(&config.data_dir, &url);
        tracing::info!(
            "wormail 已启动: {url} （监听: {}，数据目录: {}，日志: {}）",
            state.bind_string(),
            config.data_dir.display(),
            log.path.display()
        );

        warn_if_lan_without_password(&state, &url);

        if let Some(reply) = pending_reply.take() {
            let _ = reply.send(Ok(url.clone()));
        }

        #[cfg(windows)]
        if !tray_started {
            tray_started = true;
            if let Some(tx) = quit_tx.take() {
                if let Err(err) = wormail::tray::spawn(
                    url.clone(),
                    tx,
                    state.clone(),
                    request_tx.clone(),
                ) {
                    tracing::warn!("托盘启动失败（{err}），将只在后台运行");
                }
            }
        } else {
            wormail::tray::update_url(&url);
        }
        #[cfg(not(windows))]
        {
            let _ = tray_started;
            tray_started = true;
        }

        if first_run {
            first_run = false;
            if config.open_browser && !autostart {
                let url = url.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                    if let Err(err) = open::that(&url) {
                        tracing::info!("无法自动打开浏览器（{err}），请手动访问 {url}");
                    }
                });
            }
        }

        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let serve_app = app.clone();
        let mut serve_task = tokio::spawn(async move {
            axum::serve(listener, serve_app)
                .with_graceful_shutdown(async move {
                    let mut stop_rx = stop_rx;
                    let _ = stop_rx.wait_for(|stop| *stop).await;
                })
                .await
        });

        loop {
            tokio::select! {
                result = &mut serve_task => {
                    match result {
                        Ok(Ok(())) => return Ok(()),
                        Ok(Err(err)) => return Err(err.into()),
                        Err(err) => return Err(err.into()),
                    }
                }
                _ = &mut quit_rx => {
                    let _ = stop_tx.send(true);
                    let _ = serve_task.await;
                    tracing::info!("收到托盘退出请求，已关闭服务");
                    return Ok(());
                }
                command = request_rx.recv() => {
                    match command {
                        Some(TrayRequest::ResetPassword { reply }) => {
                            let result = wormail::api::auth::reset_password(&state)
                                .map_err(|err| format!("{err:#}"));
                            match &result {
                                Ok(()) => tracing::warn!("已通过托盘重置访问密码，所有会话已失效"),
                                Err(err) => tracing::error!("重置访问密码失败: {err}"),
                            }
                            let _ = reply.send(result);
                        }
                        Some(TrayRequest::SetBind { bind, reply }) => {
                            tracing::info!("收到托盘切换监听地址请求: {bind}");
                            let _ = stop_tx.send(true);
                            let _ = serve_task.await;
                            pending_reply = Some(reply);
                            current_bind = bind;
                            continue 'outer;
                        }
                        None => {}
                    }
                }
            }
        }

    }
}

fn port_of(bind: &str) -> String {
    bind
        .rsplit_once(':')
        .map(|(_, port)| port.to_string())
        .unwrap_or_else(|| "8765".to_string())
}

/// 保留请求里的 host（0.0.0.0 / 127.0.0.1），端口用实际绑定到的端口。
fn actual_bind_string(requested: &str, addr: std::net::SocketAddr) -> String {
    let host = requested
        .rsplit_once(':')
        .map(|(host, _)| host)
        .unwrap_or("127.0.0.1");
    format!("{host}:{}", addr.port())
}

fn warn_if_lan_without_password(state: &AppState, url: &str) {
    if state.is_loopback() {
        return;
    }
    let has_password = {
        let conn = state.db.lock().unwrap();
        queries::get_setting(&conn, "auth_password_hash")
            .ok()
            .flatten()
            .is_some()
    };
    if !has_password {
        tracing::warn!(
            "当前绑定 {}，同网段设备都能访问，但还没有设置访问密码：\
             请在本机打开 {url} → 设置 → 访问密码，设置后再用手机访问",
            state.bind_string()
        );
    }
}

fn spawn_scheduler(state: Arc<AppState>) {
    tokio::spawn(async move {
        let mut last_run = std::time::Instant::now();
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;

            let interval_minutes = {
                let conn = state.db.lock().unwrap();
                queries::get_settings(&conn)
                    .ok()
                    .and_then(|map| map.get("pop3_interval_minutes").cloned())
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or(0)
            };
            if interval_minutes == 0 {
                last_run = std::time::Instant::now();
                continue;
            }
            if last_run.elapsed() < std::time::Duration::from_secs(interval_minutes * 60) {
                continue;
            }
            last_run = std::time::Instant::now();

            let account_ids: Vec<i64> = {
                let conn = state.db.lock().unwrap();
                queries::list_accounts(&conn)
                    .map(|list| {
                        list.into_iter()
                            .filter(|account| {
                                matches!(account.protocol.as_str(), "pop3" | "imap")
                                    && account.is_active
                            })
                            .map(|account| account.id)
                            .collect()
                    })
                    .unwrap_or_default()
            };

            for account_id in account_ids {
                let st = state.clone();
                let result = tokio::task::spawn_blocking(move || {
                    let protocol = {
                        let conn = st.db.lock().unwrap();
                        queries::get_account(&conn, account_id)
                            .ok()
                            .flatten()
                            .map(|account| account.protocol)
                    };
                    match protocol.as_deref() {
                        Some("imap") => {
                            wormail::mail::imap_sync::sync_account(&st, account_id).map(|r| {
                                (r.inserted, r.skipped, r.failed)
                            })
                        }
                        _ => wormail::mail::pop3_sync::sync_account(&st, account_id).map(|r| {
                            (r.inserted, r.skipped, r.failed)
                        }),
                    }
                })
                .await;
                let health = match &result {
                    Ok(Ok(_)) => Ok(()),
                    Ok(Err(err)) => Err(format!("{err:#}")),
                    Err(err) => Err(format!("定时收取任务异常: {err}")),
                };
                match &result {
                    Ok(Ok((inserted, skipped, failed))) => {
                        tracing::info!(
                            "定时收取账户 {account_id}：新增 {inserted} 封（跳过 {skipped}，失败 {failed}）"
                        );
                        if *inserted > 0 {
                            state.publish(wormail::events::MailEvent::synced(
                                account_id,
                                *inserted,
                                *skipped,
                                *failed,
                            ));
                        }
                    }
                    Ok(Err(err)) => tracing::warn!("定时收取账户 {account_id} 失败: {err:#}"),
                    Err(err) => tracing::warn!("定时收取任务异常: {err}"),
                }
                {
                    let conn = state.db.lock().unwrap();
                    let _ = match health {
                        Ok(()) => queries::record_account_ok(&conn, account_id),
                        Err(message) => queries::record_account_error(&conn, account_id, &message),
                    };
                }
            }
        }
    });
}

/// 浏览器用的地址：绑定 0.0.0.0 / :: 时改用 127.0.0.1 更可靠。
fn browse_url(bind: &str, actual: Option<std::net::SocketAddr>) -> String {
    match actual {
        Some(addr) if addr.ip().is_unspecified() => format!("http://127.0.0.1:{}", addr.port()),
        Some(addr) => format!("http://{addr}"),
        None => {
            let port = port_of(bind);
            format!("http://127.0.0.1:{port}")
        }
    }
}

/// 绑定监听地址；首选端口被占用时退让到系统分配的端口，避免打包后直接启动失败。
async fn bind_listener(bind: &str) -> Result<(tokio::net::TcpListener, bool)> {
    match tokio::net::TcpListener::bind(bind).await {
        Ok(listener) => Ok((listener, false)),
        Err(first) => {
            let Some(fallback) = fallback_bind(bind) else {
                return Err(anyhow!("监听 {bind} 失败：{first}"));
            };
            match tokio::net::TcpListener::bind(&fallback).await {
                Ok(listener) => Ok((listener, true)),
                Err(second) => Err(anyhow!(
                    "监听 {bind} 失败：{first}；改用 {fallback} 也失败：{second}"
                )),
            }
        }
    }
}

fn fallback_bind(bind: &str) -> Option<String> {
    if let Ok(addr) = bind.parse::<std::net::SocketAddr>() {
        let mut addr = addr;
        addr.set_port(0);
        return Some(addr.to_string());
    }
    let (host, _) = bind.rsplit_once(':')?;
    if host.contains(':') {
        Some(format!("[{host}]:0"))
    } else {
        Some(format!("{host}:0"))
    }
}

// ------------------------------- 启动失败弹窗 -------------------------------

/// 尽量弹一个原生对话框，让「双击启动」的用户也能看到失败原因。
/// 没有图形环境时静默跳过（stderr 与日志仍然保留了完整信息）。
#[allow(unused_variables)]
fn show_fatal_dialog(message: &str) {
    let title = "wormail 启动失败";

    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn MessageBoxW(
                hwnd: *mut std::ffi::c_void,
                text: *const u16,
                caption: *const u16,
                utype: u32,
            ) -> i32;
        }

        fn wide(text: &str) -> Vec<u16> {
            std::ffi::OsStr::new(text)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect()
        }

        const MB_OK: u32 = 0x0000_0000;
        const MB_ICONERROR: u32 = 0x0000_0010;
        let text = wide(message);
        let caption = wide(title);
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                caption.as_ptr(),
                MB_OK | MB_ICONERROR,
            );
        }
    }

    #[cfg(target_os = "macos")]
    {
        fn apple_quote(text: &str) -> String {
            text.replace('\\', "\\\\").replace('"', "\\\"")
        }
        let script = format!(
            "display dialog \"{}\" with title \"{}\" buttons {{\"好\"}} default button \"好\" with icon stop",
            apple_quote(message),
            apple_quote(title)
        );
        let _ = std::process::Command::new("osascript")
            .args(["-e", &script])
            .status();
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::process::Command;

        if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return;
        }
        let attempts: [(&str, Vec<&str>); 3] = [
            (
                "zenity",
                vec!["--error", "--no-wrap", "--title", title, "--text", message],
            ),
            ("kdialog", vec!["--title", title, "--error", message]),
            (
                "xmessage",
                vec!["-center", "-title", title, "-buttons", "好:0", message],
            ),
        ];
        for (program, args) in attempts {
            if Command::new(program).args(&args).status().is_ok() {
                return;
            }
        }
    }
}
