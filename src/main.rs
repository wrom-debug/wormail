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

#[tokio::main]
async fn main() {
    let config = Config::load();
    let log = init_logging(&config.data_dir);
    let data_dir = config.data_dir.clone();

    if let Err(err) = run(config, &log).await {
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

async fn run(config: Config, log: &LogTarget) -> Result<()> {
    tracing::info!(
        "配置文件: {}（{}）",
        config.config_path.display(),
        if config.config_path.exists() {
            "已找到"
        } else {
            "不存在，使用默认值"
        }
    );
    if config.legacy_data_dir {
        tracing::info!("检测到旧版 ./data 目录，继续使用它以保留原有数据");
    }
    tracing::info!(
        "数据目录: {}（监听: {}，日志: {}）",
        config.data_dir.display(),
        config.bind,
        log.path.display()
    );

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
            if config.open_browser {
                if let Err(err) = open::that(&url) {
                    tracing::info!("无法自动打开浏览器（{err}），请手动访问 {url}");
                }
            }
            return Ok(());
        }
    };

    let state = AppState::with_bind(&config.data_dir, &config.bind)
        .with_context(|| format!("初始化数据目录 {} 失败", config.data_dir.display()))?;
    let app = build_app(state.clone());

    // 定时 POP3 收取：间隔读设置项 pop3_interval_minutes（0 = 关闭）
    {
        let scheduler_state = state.clone();
        tokio::spawn(async move {
            let mut last_run = std::time::Instant::now();
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;

                let interval_minutes = {
                    let conn = scheduler_state.db.lock().unwrap();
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
                    let conn = scheduler_state.db.lock().unwrap();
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
                    let st = scheduler_state.clone();
                    let result = tokio::task::spawn_blocking(move || {
                        let protocol = {
                            let conn = st.db.lock().unwrap();
                            queries::get_account(&conn, account_id)
                                .ok()
                                .flatten()
                                .map(|account| account.protocol)
                        };
                        match protocol.as_deref() {
                            Some("imap") => wormail::mail::imap_sync::sync_account(&st, account_id)
                                .map(|report| report.inserted),
                            _ => wormail::mail::pop3_sync::sync_account(&st, account_id)
                                .map(|report| report.inserted),
                        }
                    })
                    .await;
                    let health = match &result {
                        Ok(Ok(_)) => Ok(()),
                        Ok(Err(err)) => Err(format!("{err:#}")),
                        Err(err) => Err(format!("定时收取任务异常: {err}")),
                    };
                    match result {
                        Ok(Ok(inserted)) => {
                            tracing::info!("定时收取账户 {account_id}：新增 {inserted} 封")
                        }
                        Ok(Err(err)) => tracing::warn!("定时收取账户 {account_id} 失败: {err:#}"),
                        Err(err) => tracing::warn!("定时收取任务异常: {err}"),
                    }
                    // 记录连接健康状态，供界面提示
                    {
                        let conn = scheduler_state.db.lock().unwrap();
                        let _ = match health {
                            Ok(()) => queries::record_account_ok(&conn, account_id),
                            Err(message) => {
                                queries::record_account_error(&conn, account_id, &message)
                            }
                        };
                    }
                }
            }
        });
    }

    let (listener, port_fallback) = bind_listener(&config.bind).await?;
    let addr = listener.local_addr()?;
    if port_fallback {
        tracing::warn!("端口被占用，已改用系统分配的端口 {addr}");
    }
    let url = browse_url(&config.bind, Some(addr));
    // 记下真实地址，供「再次双击」时打开正确的页面
    instance::write_url(&config.data_dir, &url);

    let loopback = config::bind_is_loopback(&config.bind);
    tracing::info!(
        "wormail 已启动: {url} （数据目录: {}，日志: {}）",
        config.data_dir.display(),
        log.path.display()
    );

    if !loopback {
        // 绑定到局域网但没设密码：界面上会提示，日志里也留一条明确的警告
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
                config.bind
            );
        }
    }

    if config.open_browser {
        let url = url.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            if let Err(err) = open::that(&url) {
                tracing::info!("无法自动打开浏览器（{err}），请手动访问 {url}");
            }
        });
    }

    axum::serve(listener, app).await?;
    Ok(())
}

/// 浏览器用的地址：绑定 0.0.0.0 / :: 时改用 127.0.0.1 更可靠。
fn browse_url(bind: &str, actual: Option<std::net::SocketAddr>) -> String {
    match actual {
        Some(addr) if addr.ip().is_unspecified() => format!("http://127.0.0.1:{}", addr.port()),
        Some(addr) => format!("http://{addr}"),
        None => {
            let port = bind
                .rsplit_once(':')
                .map(|(_, port)| port.to_string())
                .unwrap_or_else(|| "8765".to_string());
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
