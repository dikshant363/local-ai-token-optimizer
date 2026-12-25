//! SSE streaming passthrough helper for the Axum gateway.

use axum::body::Body;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use futures_util::StreamExt;
use lato_providers::ProviderByteStream;
use std::io;

/// Convert a [`ProviderByteStream`] into a streaming `text/event-stream` Axum response
/// without buffering chunks in memory.
pub fn sse_passthrough_response(
    stream: ProviderByteStream,
    cache_header: &'static str,
) -> Response {
    let mapped = stream.map(|chunk| chunk.map_err(|e| io::Error::other(e.to_string())));
    let mut resp = Response::new(Body::from_stream(mapped));
    *resp.status_mut() = StatusCode::OK;
    let headers = resp.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    headers.insert("x-lato-cache", HeaderValue::from_static(cache_header));
    resp
}
