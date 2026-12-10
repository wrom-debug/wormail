//! 应用内登录鉴权：密码哈希（Argon2）+ 会话 Cookie。
//!
//! 设计要点：
//! - **未设置密码时保持原有开放行为**（本机单用户、兼容老数据与测试）
//! - 一旦设置了密码，除登录页/登录接口外的所有请求（含静态资源）都必须带有效会话
//! - 会话存 SQLite，应用重启不掉登录；Cookie 为 HttpOnly + SameSite=Strict
//! - 预留 HTTPS：`WORMAIL_COOKIE_SECURE=1` 时给 Cookie 加 `Secure`（配合反向代理）

use std::sync::Mutex;
use std::time::{Duration, Instant};

use argon2::password_hash::{PasswordHash, SaltString};
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::db::queries;
use crate::AppState;

use super::error::{ApiError, ApiResult};
use super::tasks::SharedState;

const PASSWORD_KEY: &str = "auth_password_hash";
const SESSION_COOKIE: &str = "wormail_session";
const SESSION_DAYS: i64 = 30;

/// 连续失败次数 / 锁定截止时间（单用户应用，全局计数即可）
static FAILURES: Mutex<(u32, Option<Instant>)> = Mutex::new((0, None));

/// 是否已经设置过访问密码（托盘菜单据此决定「重置访问密码」是否可用）。
pub fn password_is_set(state: &AppState) -> bool {
    match state.db.lock() {
        Ok(conn) => queries::get_setting(&conn, PASSWORD_KEY)
            .ok()
            .flatten()
            .is_some(),
        Err(_) => false,
    }
}

/// 托盘「重置访问密码」：删除密码与全部会话，并解除失败锁定。
/// 之后打开界面会回到「设置访问密码」流程。
pub fn reset_password(state: &AppState) -> anyhow::Result<()> {
    {
        let conn = state.db.lock().unwrap();
        queries::delete_setting(&conn, PASSWORD_KEY)?;
        queries::delete_all_auth_sessions(&conn)?;
    }
    *FAILURES.lock().unwrap() = (0, None);
    Ok(())
}

const MAX_FAILURES: u32 = 5;
const LOCK_SECS: u64 = 60;

#[derive(Debug, Deserialize)]
pub struct LoginInput {
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct SetPasswordInput {
    #[serde(default)]
    pub old_password: Option<String>,
    pub password: String,
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn bind_info(state: &AppState) -> (String, bool) {
    (state.bind_string(), state.is_loopback())
}

fn cookie_secure() -> bool {
    matches!(
        std::env::var("WORMAIL_COOKIE_SECURE").as_deref(),
        Ok("1") | Ok("true") | Ok("yes")
    )
}

fn password_hash(conn: &rusqlite::Connection) -> ApiResult<Option<String>> {
    Ok(queries::get_setting(conn, PASSWORD_KEY)?)
}

fn verify_password(hash: &str, password: &str) -> bool {
    match PasswordHash::new(hash) {
        Ok(parsed) => Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok(),
        Err(_) => false,
    }
}

fn hash_password(password: &str) -> ApiResult<String> {
    let mut salt_bytes = [0u8; 16];
    getrandom::fill(&mut salt_bytes)
        .map_err(|e| ApiError::internal(format!("生成盐失败: {e}")))?;
    let salt = SaltString::encode_b64(&salt_bytes)
        .map_err(|e| ApiError::internal(format!("盐编码失败: {e}")))?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|e| ApiError::internal(format!("密码哈希失败: {e}")))
}

fn random_token() -> String {
    let mut bytes = [0u8; 32];
    if getrandom::fill(&mut bytes).is_err() {
        // 极端情况下退化为时间戳 + 进程号，至少不会为 None
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        return format!("fallback-{nanos}-{}", std::process::id());
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn token_from_headers(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    raw.split(';')
        .filter_map(|part| part.trim().split_once('='))
        .find(|(name, _)| *name == SESSION_COOKIE)
        .map(|(_, value)| value.to_string())
}

fn session_cookie(token: &str) -> String {
    let secure = if cookie_secure() { "; Secure" } else { "" };
    format!(
        "{SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}{secure}",
        SESSION_DAYS * 24 * 60 * 60
    )
}

fn clear_cookie() -> String {
    format!("{SESSION_COOKIE}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0")
}

fn guard_allows() -> bool {
    let mut guard = FAILURES.lock().unwrap();
    if let Some(until) = guard.1 {
        if Instant::now() < until {
            return false;
        }
        *guard = (0, None);
    }
    true
}

fn record_failure() {
    let mut guard = FAILURES.lock().unwrap();
    guard.0 += 1;
    if guard.0 >= MAX_FAILURES {
        guard.0 = 0;
        guard.1 = Some(Instant::now() + Duration::from_secs(LOCK_SECS));
    }
}

fn record_success() {
    *FAILURES.lock().unwrap() = (0, None);
}

fn start_session(state: &SharedState, user_agent: Option<&str>) -> ApiResult<String> {
    let token = random_token();
    let conn = state.db.lock().unwrap();
    queries::purge_expired_auth_sessions(&conn)?;
    queries::create_auth_session(
        &conn,
        &token,
        now_secs() + SESSION_DAYS * 24 * 60 * 60,
        user_agent,
    )?;
    Ok(token)
}

// ------------------------------- 页面 -------------------------------

pub async fn login_page() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store, max-age=0"),
            (header::PRAGMA, "no-cache"),
        ],
        include_str!("../../frontend/login.html"),
    )
        .into_response()
}

// ------------------------------- 接口 -------------------------------

/// 公开接口：登录页用它判断"是否启用了密码 / 当前是否已登录 / 绑定地址"。
pub async fn state(State(state): State<SharedState>, headers: HeaderMap) -> ApiResult<Response> {
    let (bind, loopback) = bind_info(&state);
    let port = bind
        .rsplit_once(':')
        .and_then(|(_, port)| port.parse::<u16>().ok())
        .unwrap_or(8765);
    let share_url = crate::config::share_url(&bind, port);
    let (enabled, authenticated) = {
        let conn = state.db.lock().unwrap();
        let enabled = password_hash(&conn)?.is_some();
        let authenticated = match token_from_headers(&headers) {
            Some(token) => queries::auth_session_valid(&conn, &token)?,
            None => false,
        };
        (enabled, authenticated)
    };
    Ok((
        [(header::CACHE_CONTROL, "no-store, max-age=0")],
        Json(json!({
            "enabled": enabled,
            "authenticated": authenticated,
            "bind": bind,
            "loopback": loopback,
            "share_url": share_url,
            "cookie_secure": cookie_secure(),
        })),
    )
        .into_response())
}

pub async fn login(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Json(input): Json<LoginInput>,
) -> ApiResult<Response> {
    let stored = {
        let conn = state.db.lock().unwrap();
        password_hash(&conn)?
    };
    let Some(stored) = stored else {
        return Err(ApiError::bad_request("当前还没有设置访问密码"));
    };
    if !guard_allows() {
        return Err(ApiError::too_many_requests(format!(
            "尝试次数过多，请 {LOCK_SECS} 秒后再试"
        )));
    }
    if !verify_password(&stored, &input.password) {
        record_failure();
        tracing::warn!("访问密码登录失败：密码不正确");
        return Err(ApiError::unauthorized("密码不正确"));
    }
    record_success();
    tracing::info!("访问密码登录成功");
    let user_agent = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok());
    let token = start_session(&state, user_agent)?;
    Ok((
        [(header::SET_COOKIE, session_cookie(&token))],
        Json(json!({ "ok": true })),
    )
        .into_response())
}

pub async fn logout(State(state): State<SharedState>, headers: HeaderMap) -> ApiResult<Response> {
    if let Some(token) = token_from_headers(&headers) {
        let conn = state.db.lock().unwrap();
        queries::delete_auth_session(&conn, &token)?;
    }
    Ok((
        [(header::SET_COOKIE, clear_cookie())],
        Json(json!({ "ok": true })),
    )
        .into_response())
}

/// 设置或修改访问密码。
/// 首次设置不需要旧密码（此时应用本来就没有保护）；之后必须有旧密码。
pub async fn set_password(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Json(input): Json<SetPasswordInput>,
) -> ApiResult<Response> {
    if input.password.trim().len() < 6 {
        return Err(ApiError::bad_request("密码至少 6 位"));
    }
    let verified = {
        let conn = state.db.lock().unwrap();
        match password_hash(&conn)? {
            Some(hash) => match input.old_password.as_deref() {
                Some(old) if verify_password(&hash, old) => true,
                Some(_) => return Err(ApiError::unauthorized("当前密码不正确")),
                None => return Err(ApiError::bad_request("请先输入当前密码")),
            },
            None => false,
        }
    };
    if !guard_allows() {
        return Err(ApiError::too_many_requests(format!(
            "尝试次数过多，请 {LOCK_SECS} 秒后再试"
        )));
    }
    if verified {
        record_success();
    }

    let hash = hash_password(&input.password)?;
    {
        let conn = state.db.lock().unwrap();
        queries::put_setting(&conn, PASSWORD_KEY, &hash)?;
        // 换密码后，旧设备的会话全部失效，只保留当前这台
        queries::delete_all_auth_sessions(&conn)?;
    }
    let user_agent = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok());
    let token = start_session(&state, user_agent)?;
    Ok((
        [(header::SET_COOKIE, session_cookie(&token))],
        Json(json!({ "ok": true })),
    )
        .into_response())
}

#[derive(Debug, Deserialize)]
pub struct DisableInput {
    pub password: String,
}

/// 关闭访问密码（需要当前密码）。
pub async fn disable_password(
    State(state): State<SharedState>,
    Json(input): Json<DisableInput>,
) -> ApiResult<Response> {
    let stored = {
        let conn = state.db.lock().unwrap();
        password_hash(&conn)?
    };
    let Some(stored) = stored else {
        return Err(ApiError::bad_request("当前没有启用访问密码"));
    };
    if !guard_allows() {
        return Err(ApiError::too_many_requests(format!(
            "尝试次数过多，请 {LOCK_SECS} 秒后再试"
        )));
    }
    if !verify_password(&stored, &input.password) {
        record_failure();
        return Err(ApiError::unauthorized("密码不正确"));
    }
    record_success();
    {
        let conn = state.db.lock().unwrap();
        queries::delete_setting(&conn, PASSWORD_KEY)?;
        queries::delete_all_auth_sessions(&conn)?;
    }
    Ok((
        [(header::SET_COOKIE, clear_cookie())],
        Json(json!({ "ok": true })),
    )
        .into_response())
}

// ------------------------------- 中间件 -------------------------------

/// 未设置密码 → 全部放行（兼容本机老用法）；设置后 → 受保护。
pub async fn require_auth(
    State(state): State<SharedState>,
    req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path().to_string();

    // 登录页与登录/状态接口永远公开
    if matches!(
        path.as_str(),
        "/login" | "/api/auth/login" | "/api/auth/state" | "/favicon.ico"
    ) {
        return next.run(req).await;
    }

    let enabled = {
        let conn = state.db.lock().unwrap();
        match queries::get_setting(&conn, PASSWORD_KEY) {
            Ok(value) => value.is_some(),
            Err(_) => false,
        }
    };
    if !enabled {
        return next.run(req).await;
    }

    let authenticated = match token_from_headers(req.headers()) {
        Some(token) => {
            let conn = state.db.lock().unwrap();
            queries::auth_session_valid(&conn, &token).unwrap_or(false)
        }
        None => false,
    };
    if authenticated {
        return next.run(req).await;
    }

    if path.starts_with("/api/") {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "未登录或登录已过期" })),
        )
            .into_response();
    }
    Redirect::to("/login").into_response()
}
