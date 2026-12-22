use axum::http::{StatusCode, Uri, header};
use axum::response::{Html, IntoResponse, Response};
use rust_embed::Embed;

#[derive(Embed)]
#[folder = "../../web/dist"]
#[allow_missing = true]
struct WebAssets;

const NOT_BUILT: &str = "<!doctype html><meta charset=utf-8><title>Crop Steering</title>\
<body style=\"font-family:sans-serif;max-width:40rem;margin:3rem auto\">\
<h1>Dashboard not built</h1>\
<p>The controller and its API are running, but this program was compiled without the dashboard.</p>\
<p>Run <code>npm ci</code> and <code>npm run build</code> in <code>web/</code>, then compile the server again.</p>";

fn file(path: &str) -> Option<Response> {
    let content = WebAssets::get(path)?;
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    Some(
        (
            [(header::CONTENT_TYPE, mime.as_ref())],
            content.data.into_owned(),
        )
            .into_response(),
    )
}

pub async fn static_handler(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path.starts_with("api/") {
        return (
            StatusCode::NOT_FOUND,
            axum::Json(serde_json::json!({ "error": "No such API route" })),
        )
            .into_response();
    }
    file(path)
        .or_else(|| file("index.html"))
        .unwrap_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, Html(NOT_BUILT)).into_response())
}
