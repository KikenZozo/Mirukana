//! The loopback HTTP server the player reads from: `GET /torrents/{hash}/stream/{file}`.
//!
//! It serves the bytes of one file while the engine downloads it (the read blocks until the needed pieces have arrived)
//! and implements `Range` the way media elements need it: `bytes=a-b`, `bytes=a-`, `bytes=-n`. WebKit (WebKitGTK, WKWebView)
//! opens media with a *closed* probe such as `bytes=0-1` and expects `206` + `Content-Range`; `librqbit`'s own route
//! answers that with a `200` and the whole file, hence this handler.

use std::io::SeekFrom;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use librqbit::api::TorrentIdOrHash;
use librqbit::dht::Id20;
use librqbit::{Api, Session};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use crate::normalize_info_hash;

pub(crate) struct ServerState {
    pub session: Arc<Session>,
    pub api: Api,
    pub addr: SocketAddr,
}

pub(crate) fn router(state: Arc<ServerState>) -> Router {
    Router::new().route("/torrents/{hash}/stream/{file}", get(stream_file)).with_state(state)
}

/// What a `Range` header asks for, given the file length.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RangeSpec {
    /// No usable range: answer `200` with the whole file (also what RFC 9110 allows for multi-range requests).
    Whole,
    /// First and last byte, both inclusive and inside the file: answer `206`.
    Bytes(u64, u64),
    /// Starts past the end of the file: answer `416`.
    Unsatisfiable,
}

pub(crate) fn parse_range(header: Option<&str>, len: u64) -> RangeSpec {
    let Some(spec) = header.and_then(|h| h.trim().strip_prefix("bytes=")) else {
        return RangeSpec::Whole;
    };
    if spec.contains(',') {
        return RangeSpec::Whole;
    }
    let Some((a, b)) = spec.split_once('-') else { return RangeSpec::Whole };
    let (a, b) = (a.trim(), b.trim());
    if a.is_empty() {
        // suffix: the last `n` bytes
        return match b.parse::<u64>() {
            Ok(0) => RangeSpec::Unsatisfiable,
            Ok(n) if len > 0 => RangeSpec::Bytes(len.saturating_sub(n), len - 1),
            Ok(_) => RangeSpec::Unsatisfiable,
            Err(_) => RangeSpec::Whole,
        };
    }
    let Ok(start) = a.parse::<u64>() else { return RangeSpec::Whole };
    let end = if b.is_empty() {
        u64::MAX
    } else {
        match b.parse::<u64>() {
            Ok(e) => e,
            Err(_) => return RangeSpec::Whole,
        }
    };
    if end < start {
        return RangeSpec::Whole; // invalid per RFC 9110: ignored
    }
    if start >= len {
        return RangeSpec::Unsatisfiable;
    }
    RangeSpec::Bytes(start, end.min(len - 1))
}

fn plain(status: StatusCode, msg: &'static str) -> Response {
    (status, msg).into_response()
}

/// Refuses requests whose `Host` is not our loopback address: a hostile page that points its own DNS name at 127.0.0.1
/// (DNS rebinding) would otherwise be able to read the stream as same-origin.
fn host_is_ours(headers: &HeaderMap, addr: SocketAddr) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|h| h.to_str().ok()) else { return false };
    host == format!("127.0.0.1:{}", addr.port()) || host == format!("localhost:{}", addr.port())
}

async fn stream_file(
    State(st): State<Arc<ServerState>>,
    Path((hash, file)): Path<(String, usize)>,
    headers: HeaderMap,
) -> Response {
    if !host_is_ours(&headers, st.addr) {
        return plain(StatusCode::FORBIDDEN, "forbidden host");
    }
    let Ok(hash) = normalize_info_hash(&hash) else { return plain(StatusCode::BAD_REQUEST, "invalid info-hash") };
    let Ok(id) = hash.parse::<Id20>() else { return plain(StatusCode::BAD_REQUEST, "invalid info-hash") };
    let Some(handle) = st.session.get(TorrentIdOrHash::Hash(id)) else { return plain(StatusCode::NOT_FOUND, "unknown torrent") };
    match handle.with_metadata(|m| m.file_infos.len()) {
        Ok(n) if file < n => {}
        _ => return plain(StatusCode::NOT_FOUND, "unknown file"),
    }
    let mime = st.api.torrent_file_mime_type(TorrentIdOrHash::Hash(id), file).unwrap_or("application/octet-stream");
    // Fails while the torrent is not running (it is started by `get_stream_url`).
    let Ok(mut stream) = handle.stream(file) else { return plain(StatusCode::SERVICE_UNAVAILABLE, "torrent not started") };

    let len = stream.len();
    let range = parse_range(headers.get(header::RANGE).and_then(|v| v.to_str().ok()), len);
    let mut res = Response::builder().header(header::ACCEPT_RANGES, "bytes").header(header::CONTENT_TYPE, mime);
    let (status, start, count) = match range {
        RangeSpec::Whole => (StatusCode::OK, 0, len),
        RangeSpec::Bytes(a, b) => {
            res = res.header(header::CONTENT_RANGE, format!("bytes {a}-{b}/{len}"));
            (StatusCode::PARTIAL_CONTENT, a, b - a + 1)
        }
        RangeSpec::Unsatisfiable => {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, HeaderValue::from_str(&format!("bytes */{len}")).unwrap_or(HeaderValue::from_static("bytes */0")))
                .body(Body::empty())
                .unwrap_or_default();
        }
    };
    if stream.seek(SeekFrom::Start(start)).await.is_err() {
        return plain(StatusCode::INTERNAL_SERVER_ERROR, "seek failed");
    }
    let body = Body::from_stream(ReaderStream::with_capacity(stream.take(count), 64 * 1024));
    res.status(status).header(header::CONTENT_LENGTH, count).body(body).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_headers() {
        use RangeSpec::*;
        let l = 1000;
        assert_eq!(parse_range(None, l), Whole);
        assert_eq!(parse_range(Some("bytes=0-1"), l), Bytes(0, 1)); // the WebKit probe
        assert_eq!(parse_range(Some("bytes=100-"), l), Bytes(100, 999));
        assert_eq!(parse_range(Some("bytes=100-199"), l), Bytes(100, 199));
        assert_eq!(parse_range(Some("bytes=990-5000"), l), Bytes(990, 999), "end is clamped");
        assert_eq!(parse_range(Some("bytes=-10"), l), Bytes(990, 999));
        assert_eq!(parse_range(Some("bytes=-5000"), l), Bytes(0, 999));
        assert_eq!(parse_range(Some("bytes=-0"), l), Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=1000-"), l), Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=5-3"), l), Whole, "inverted range is ignored");
        assert_eq!(parse_range(Some("bytes=0-1,5-6"), l), Whole, "multi-range: whole file");
        assert_eq!(parse_range(Some("items=0-1"), l), Whole);
        assert_eq!(parse_range(Some("bytes=a-b"), l), Whole);
        assert_eq!(parse_range(Some("bytes=0-0"), 0), Unsatisfiable, "empty file");
    }
}
