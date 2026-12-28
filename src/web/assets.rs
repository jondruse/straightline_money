//! Styles, scripts, fonts and pictures, all built into the binary.

use axum::{
    extract::Path,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};

macro_rules! assets {
    ($($path:literal $kind:literal),* $(,)?) => {
        fn find(path: &str) -> Option<(&'static str, &'static [u8])> {
            match path {
                $($path => Some(($kind, include_bytes!(concat!("../../assets/", $path)))),)*
                _ => None,
            }
        }
    };
}

assets! {
    "app.css" "text/css; charset=utf-8",
    "app.js" "text/javascript; charset=utf-8",
    "htmx.min.js" "text/javascript; charset=utf-8",
    "app.webmanifest" "application/manifest+json",
    "icons/icon-192.png" "image/png",
    "icons/icon-512.png" "image/png",
    "icons/maskable-512.png" "image/png",
    "icons/apple-touch-icon.png" "image/png",
    "icons/favicon.svg" "image/svg+xml",
    "home-preview.webp" "image/webp",
    "fonts/hanken-grotesk.woff2" "font/woff2",
    "fonts/geist-mono.woff2" "font/woff2",
}

/// Changes with the styles and the script, so that an open page notices an update.
pub fn build() -> String {
    static BUILD: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let files = ["app.css", "app.js", "htmx.min.js"].into_iter();
        let sums = files.filter_map(find).map(|(_, bytes)| checksum(bytes));
        format!("{:x}", sums.fold(0, |all, sum| all ^ sum))
    });
    BUILD.clone()
}

pub async fn serve(Path(path): Path<String>, request: HeaderMap) -> Response {
    let Some((kind, bytes)) = find(&path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // The browser asks each time, and gets a short answer if nothing changed.
    let tag = format!("\"{:x}\"", checksum(bytes));
    let headers = [
        (header::CONTENT_TYPE, kind.to_owned()),
        (header::CACHE_CONTROL, "no-cache".to_owned()),
        (header::ETAG, tag.clone()),
    ];
    let known = request
        .get(header::IF_NONE_MATCH)
        .is_some_and(|v| v.as_bytes() == tag.as_bytes());
    if known {
        (StatusCode::NOT_MODIFIED, headers).into_response()
    } else {
        (headers, bytes).into_response()
    }
}

/// FNV-1a: enough to notice that a file changed.
fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}
