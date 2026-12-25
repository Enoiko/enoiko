//! Conditional-request (`If-None-Match` → 304) and `Range` (→ 206/416)
//! helpers shared by the native WebDAV and NextCloud GET handlers.
//!
//! Mount-style WebDAV clients (rclone, davfs2, Finder, video players)
//! read by ranges; without 206 support every seek or resume transfers
//! the whole file. The REST download handler keeps its own richer
//! variant in `file_handler.rs` (Content-Disposition, compression,
//! permission-scoped streams) but follows the same header semantics.

use axum::body::Body;
use axum::http::{HeaderMap, Response, StatusCode, header};
use http_range_header::parse_range_header;
use std::sync::Arc;

use crate::application::dtos::file_dto::FileDto;
use crate::application::ports::file_ports::RangeContent;
use crate::application::services::file_retrieval_service::FileRetrievalService;
use crate::domain::errors::{DomainError, ErrorKind};
use crate::interfaces::errors::AppError;

/// `If-None-Match` short-circuit: returns a `304 Not Modified` response
/// when the client already holds the current representation. `etag` must
/// be the quoted form the GET would emit (same comparison as the REST
/// download endpoint: exact match or `*`).
pub fn not_modified_response(headers: &HeaderMap, etag: &str) -> Option<Response<Body>> {
    let client_etag = headers.get(header::IF_NONE_MATCH)?.to_str().ok()?;
    if client_etag == etag || client_etag == "*" {
        return Some(
            Response::builder()
                .status(StatusCode::NOT_MODIFIED)
                .header(header::ETAG, etag)
                .body(Body::empty())
                .unwrap(),
        );
    }
    None
}

/// `Range` short-circuit for a streaming download.
///
/// Returns `Some(206)` with the requested byte range, `Some(416)` when
/// the range cannot be satisfied, or `None` when no (parseable) range
/// was requested — callers fall through to the full-body response. A
/// range that cannot be read is an error, never a full `200`.
///
/// The caller has already resolved access to the file (path-resolver /
/// ownership), so this uses the unscoped range stream — same contract
/// as the `get_file_stream` call in the surrounding handlers.
pub async fn range_response(
    headers: &HeaderMap,
    file: &FileDto,
    etag: &str,
    retrieval: &Arc<FileRetrievalService>,
) -> Result<Option<Response<Body>>, AppError> {
    let Some(ranges) = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| parse_range_header(v).ok())
    else {
        return Ok(None);
    };

    let valid_ranges = match ranges.validate(file.size) {
        Ok(v) => v,
        Err(_) => {
            return Ok(Some(
                Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{}", file.size))
                    .body(Body::empty())
                    .unwrap(),
            ));
        }
    };

    let Some(range) = valid_ranges.first() else {
        return Ok(None);
    };
    let start = *range.start();
    let end = *range.end();
    let range_length = end - start + 1;

    // Cache-aware: sub-threshold files already in the RAM content cache are
    // answered with a zero-copy Bytes slice — no PG, no disk (benches/RANGE-CACHE.md).
    match retrieval
        .get_file_range_preloaded(file, start, Some(end + 1))
        .await
    {
        Ok(content) => {
            let body = match content {
                RangeContent::Bytes(b) => Body::from(b),
                RangeContent::Stream(s) => Body::from_stream(Box::into_pin(s)),
            };
            let builder = crate::interfaces::user_content::apply_dav_user_content_headers(
                Response::builder()
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(header::CONTENT_TYPE, &*file.mime_type)
                    .header(header::CONTENT_LENGTH, range_length)
                    .header(
                        header::CONTENT_RANGE,
                        format!("bytes {}-{}/{}", start, end, file.size),
                    )
                    .header(header::ACCEPT_RANGES, "bytes")
                    .header(header::ETAG, etag),
                &file.mime_type,
            );
            Ok(Some(builder.body(body).unwrap()))
        }
        Err(err) => {
            tracing::error!("Error creating range stream: {}", err);
            Err(range_read_error(err))
        }
    }
}

/// The file itself was found, so missing content is a server fault: a 404
/// would tell a sync client that the file was deleted.
fn range_read_error(err: DomainError) -> AppError {
    if err.kind == ErrorKind::NotFound {
        return AppError::internal_error("Failed to read file content");
    }
    err.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::repositories::pg::file_blob_read_repository::FileBlobReadRepository;

    /// Replies to `range` on a 100-byte file whose every read fails.
    async fn reply(range: &str) -> Result<Option<Response<Body>>, AppError> {
        let retrieval = Arc::new(FileRetrievalService::new(Arc::new(
            FileBlobReadRepository::new_stub(),
        )));
        let file = FileDto {
            size: 100,
            ..Default::default()
        };
        let mut headers = HeaderMap::new();
        headers.insert(header::RANGE, range.parse().unwrap());
        range_response(&headers, &file, "\"e\"", &retrieval).await
    }

    /// A failed ranged read fell through to a full `200`, so a resuming
    /// client got the whole file, or a second failure, for one chunk.
    #[tokio::test]
    async fn failed_range_read_is_an_error_not_a_full_download() {
        let err = reply("bytes=0-9")
            .await
            .expect_err("a failed range read must not fall through");
        assert_eq!(err.status_code, StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[test]
    fn missing_content_of_an_existing_file_is_not_404() {
        let status = |e| range_read_error(e).status_code;
        assert_eq!(status(DomainError::not_found("Blob", "x")), 500);
        assert_eq!(status(DomainError::transient_backend("Blob", "x")), 503);
    }

    /// RFC 9110 §14.2: an unparsable Range is ignored, not refused.
    #[tokio::test]
    async fn unparsable_range_still_falls_through() {
        assert!(reply("lines=1-2").await.unwrap().is_none());
        let beyond = reply("bytes=500-").await.unwrap().unwrap();
        assert_eq!(beyond.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    }
}
