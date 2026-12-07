//! 静态前端资源：编译时嵌入二进制（rust-embed）。

use axum::http::{header, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "frontend/"]
struct Assets;

pub async fn serve(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };

    match Assets::get(path) {
        Some(file) => {
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            (
                [(header::CONTENT_TYPE, mime.as_ref().to_string())],
                file.data.into_owned(),
            )
                .into_response()
        }
        None => {
            // SPA fallback：无扩展名的路径回退到 index.html
            if !path.contains('.') {
                if let Some(index) = Assets::get("index.html") {
                    return (
                        [(header::CONTENT_TYPE, "text/html; charset=utf-8".to_string())],
                        index.data.into_owned(),
                    )
                        .into_response();
                }
            }
            (StatusCode::NOT_FOUND, "Not Found").into_response()
        }
    }
}
