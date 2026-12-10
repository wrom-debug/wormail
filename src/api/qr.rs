//! 手机访问二维码：`/api/qr.svg` 返回 SVG 二维码，`/qr` 返回一个直接扫码的小页面。
//!
//! 二维码里编码的是「手机要访问的地址」：绑定局域网时是 `http://<局域网IP>:端口`，
//! 仅本机时是 `http://127.0.0.1:端口`（页面会提示先切到局域网）。

use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};

use std::collections::HashMap;

use super::auth;
use super::tasks::SharedState;
use crate::config;

fn port_of(state: &SharedState) -> u16 {
    state
        .bind_string()
        .rsplit_once(':')
        .and_then(|(_, port)| port.parse::<u16>().ok())
        .unwrap_or(8765)
}

/// 当前实例对外/对手机使用的地址。
///
/// 多网卡时可以用 `?ip=` 指定用哪一块网卡的地址（设置页里让用户选）；
/// 只接受本机真实拥有的局域网 IP，避免被拿来生成任意 URL 的二维码。
fn share_target(state: &SharedState, requested: Option<&str>) -> (String, bool) {
    let port = port_of(state);
    let loopback = state.is_loopback();
    if loopback {
        return (config::share_url(&state.bind_string(), port), true);
    }
    if let Some(ip) = requested {
        let known = config::lan_addresses()
            .into_iter()
            .any(|(_, local)| local.to_string() == ip);
        if known {
            return (format!("http://{ip}:{port}"), false);
        }
    }
    (config::share_url(&state.bind_string(), port), false)
}

fn render_svg(text: &str, size: u32) -> Result<String, String> {
    let code = qrcode::QrCode::new(text.as_bytes()).map_err(|err| format!("生成二维码失败: {err}"))?;
    Ok(code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(size, size)
        .quiet_zone(true)
        .dark_color(qrcode::render::svg::Color("#111827"))
        .light_color(qrcode::render::svg::Color("#ffffff"))
        .build())
}

/// GET /api/qr.svg —— 返回二维码图片（SVG）。
pub async fn svg(
    State(state): State<SharedState>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let (url, _) = share_target(&state, query.get("ip").map(String::as_str));
    match render_svg(&url, 512) {
        Ok(svg) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "image/svg+xml; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store, max-age=0"),
            ],
            svg,
        )
            .into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "二维码生成失败").into_response(),
    }
}

/// GET /qr —— 给托盘「显示局域网二维码」用的独立页面。
pub async fn page(
    State(state): State<SharedState>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let (url, loopback) = share_target(&state, query.get("ip").map(String::as_str));
    let has_password = auth::password_is_set(&state);

    let svg = render_svg(&url, 320).unwrap_or_default();
    let hint = if loopback {
        "当前是「仅本机访问」模式，手机扫码打不开。请右键点击右下角托盘图标 → 「局域网可访问」，再回来看这个二维码。"
    } else if !has_password {
        "还没有设置访问密码：手机扫码后会直接进入，建议先在「设置 → 访问密码」里设置。"
    } else {
        "手机需要和这台电脑连同一个 Wi-Fi；打开后会要求输入访问密码。<br>如果电脑有多块网卡，可在「设置 → 手机访问」里换一个 IP 再打开。"
    };

    let html = format!(
        r#"<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>wormail · 手机访问</title>
<style>
  :root {{ color-scheme: light dark; }}
  body {{ margin: 0; min-height: 100dvh; display: flex; align-items: center; justify-content: center;
         font: 15px/1.6 -apple-system, "Segoe UI", "Microsoft YaHei", sans-serif;
         background: #f5f6f8; color: #111827; }}
  .card {{ background: #fff; border-radius: 16px; padding: 28px 32px; max-width: 460px;
           box-shadow: 0 10px 40px rgba(15, 23, 42, .12); text-align: center; }}
  h1 {{ font-size: 18px; margin: 0 0 6px; }}
  .sub {{ color: #6b7280; font-size: 13px; margin: 0 0 18px; }}
  .qr svg {{ width: 280px; height: 280px; display: block; margin: 0 auto; }}
  .url {{ font-family: ui-monospace, Consolas, monospace; font-size: 15px; margin: 16px 0 6px;
          word-break: break-all; }}
  .hint {{ color: #6b7280; font-size: 13px; margin: 12px 0 0; text-align: left; }}
  @media (prefers-color-scheme: dark) {{
    body {{ background: #0b1220; color: #e5e7eb; }}
    .card {{ background: #131a2a; box-shadow: none; }}
    .sub, .hint {{ color: #9ca3af; }}
  }}
</style>
</head>
<body>
  <div class="card">
    <h1>用手机扫码打开 wormail</h1>
    <p class="sub">扫描后会在手机上打开邮件界面</p>
    <div class="qr">{svg}</div>
    <p class="url">{url}</p>
    <p class="hint">{hint}</p>
  </div>
</body>
</html>"#
    );

    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store, max-age=0"),
        ],
        html,
    )
        .into_response()
}
