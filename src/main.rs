use wormail::config::Config;
use wormail::db::queries;
use wormail::{build_app, AppState};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "wormail=info,tower_http=info".into()),
        )
        .init();

    let config = Config::from_env();
    let state = AppState::new(&config.data_dir)?;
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

    let listener = tokio::net::TcpListener::bind(&config.bind).await?;
    let addr = listener.local_addr()?;
    // 绑定 0.0.0.0 时，浏览器用 127.0.0.1 打开更可靠
    let browse_addr = if addr.ip().is_unspecified() {
        format!("127.0.0.1:{}", addr.port())
    } else {
        addr.to_string()
    };
    let url = format!("http://{browse_addr}");
    tracing::info!(
        "wormail 已启动: {url} （数据目录: {}）",
        config.data_dir.display()
    );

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
