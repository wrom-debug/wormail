//! `GET /api/events`：Server-Sent Events，收取到新邮件时推给浏览器。
//!
//! - 连接建立先发一个 `hello` 事件（前端据此知道通道通了）
//! - 之后每次收取完成发 `mail` 事件（JSON，见 [`crate::events::MailEvent`]）
//! - 20 秒一个 keepalive 注释，避免中间代理把空闲连接掐掉
//! - 鉴权走全局中间件（Cookie），EventSource 同源请求会自动带上

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

use super::tasks::SharedState;

pub async fn stream(
    State(state): State<SharedState>,
) -> Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>> {
    let receiver = state.events.subscribe();
    let hello = tokio_stream::once(Ok(Event::default().event("hello").data(r#"{"ok":true}"#)));
    let updates = BroadcastStream::new(receiver).filter_map(|item| match item {
        Ok(event) => {
            let data = serde_json::to_string(&event).unwrap_or_else(|_| "{}".to_string());
            Some(Ok(Event::default().event("mail").data(data)))
        }
        // 接收端落后（Lagged）时跳过：前端收到下一条会重新拉取，不会丢状态
        Err(_) => None,
    });
    Sse::new(hello.chain(updates)).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(20))
            .text("keepalive"),
    )
}
