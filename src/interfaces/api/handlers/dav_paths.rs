use std::sync::Arc;

use uuid::Uuid;

use crate::application::ports::file_ports::FileRetrievalUseCase;
use crate::application::ports::folder_ports::FolderUseCase;
use crate::common::di::AppState;
use crate::domain::errors::{DomainError, ErrorKind, found};
use crate::domain::services::path_service::normalize_storage_name;
use crate::infrastructure::services::path_resolver_service::ResolvedResource;
use crate::interfaces::errors::AppError;

/// Percent-decode a DAV path segment by segment (#315).
///
/// Decoding the whole path before splitting turned `a%2Fb` into the nested
/// path `a/b`. Names cannot contain `/` or `\` anyway
/// (`path_service::validate_storage_name`), so a segment that decodes to
/// either is refused; callers map the error to 400. Invalid UTF-8 is
/// refused too instead of being decoded lossily.
pub(crate) fn decode_and_validate_path(encoded_path: &str) -> Result<String, &'static str> {
    encoded_path
        .split('/')
        .map(|seg| {
            let d = percent_encoding::percent_decode_str(seg)
                .decode_utf8()
                .map_err(|_| "invalid UTF-8 in path")?;
            // PostgreSQL refuses a NUL, and a failed lookup is a 500.
            if d.contains(['/', '\\', '\0']) {
                return Err("path segment decodes to '/', '\\' or NUL");
            }
            Ok(d.into_owned())
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|v| v.join("/"))
}

/// What is at `path` in the drive, for both DAV doors. `None` only if nothing
/// is there: a lookup that failed is an error, or a client takes it for a
/// deletion and a PUT for a free name (Enoiko #159).
///
/// The single-query resolver knows only database rows and exact names; the
/// `get_*_by_path` pair also covers external mounts and NFD file names. No
/// permission is checked here, callers `authz.require` on the result.
pub(crate) async fn find_resource(
    state: &Arc<AppState>,
    path: &str,
    drive_id: Uuid,
) -> Result<Option<ResolvedResource>, DomainError> {
    if let Some(resolver) = &state.path_resolver
        && let Some(hit) = found(resolver.resolve_path_in_drive(path, drive_id).await)?
    {
        return Ok(Some(hit));
    }
    let apps = &state.applications;
    if let Some(folder) = found(apps.folder_service.get_folder_by_path(path, drive_id).await)? {
        return Ok(Some(ResolvedResource::Folder(folder)));
    }
    let file = apps.file_retrieval_service.get_file_by_path(path, drive_id);
    Ok(found(file.await)?.map(ResolvedResource::File))
}

/// [`find_resource`] for a request that creates `path` if it is free, with the
/// path to go on with. New names are stored NFC, so a name that is taken in that
/// spelling is not free, and its lock and its parent are found by it too.
pub(crate) async fn find_create_target(
    state: &Arc<AppState>,
    path: String,
    drive_id: Uuid,
) -> Result<(String, Option<ResolvedResource>), DomainError> {
    let stored = normalize_storage_name(&path);
    if stored != path
        && let Some(hit) = find_resource(state, &stored, drive_id).await?
    {
        return Ok((stored, Some(hit)));
    }
    if let Some(hit) = find_resource(state, &path, drive_id).await? {
        return Ok((path, Some(hit)));
    }
    // Free: only the new name itself will be normalized.
    let path = match path.rsplit_once('/') {
        Some((parent, name)) => format!("{parent}/{}", normalize_storage_name(name)),
        None => stored,
    };
    Ok((path, None))
}

/// No right to see the parent looks like no parent; a check that failed does not.
pub(crate) fn hidden_parent(err: DomainError, parent_path: &str) -> AppError {
    match err.kind {
        ErrorKind::NotFound | ErrorKind::AccessDenied => {
            AppError::conflict(format!("Parent folder not found: {parent_path}"))
        }
        _ => err.into(),
    }
}

/// Refuse a same-drive MOVE/COPY whose source and destination overlap
/// (#906): to itself → 403 (RFC 4918 §9.8.5), into its own subtree or onto
/// its own ancestor → 409. Must run before any `Overwrite: T` delete.
pub(crate) fn move_copy_overlap_error(
    src: &str,
    dst: &str,
) -> Option<crate::interfaces::errors::AppError> {
    use crate::interfaces::errors::AppError;
    // The resolvers ignore empty segments, so `a//b` and `a/b` are one resource.
    let segments = |p| str::split(p, '/').filter(|s| !s.is_empty()).collect();
    let (src, dst): (Vec<_>, Vec<_>) = (segments(src), segments(dst));
    if src == dst {
        Some(AppError::forbidden(
            "Source and destination are the same resource",
        ))
    } else if dst.starts_with(&src) || src.starts_with(&dst) {
        Some(AppError::conflict("Source and destination overlap"))
    } else {
        None
    }
}

/// Keep collection/member hrefs in the alias the client used. Discovery may
/// lead clients through `/{username}/{collection_id}/`; dropping that prefix
/// makes a successfully uploaded member disappear from a URL-based sync view.
/// `path` is the original encoded URI path and `collection_id` is the collection
/// already resolved by the handler, including for member requests. Retain the
/// requested encoding as well: `user%40example.com` must not become another URL.
pub(super) fn collection_href(protocol: &str, path: &str, collection_id: &str) -> String {
    collection_href_with_base(
        crate::common::config::server_base_path(),
        protocol,
        path,
        collection_id,
    )
}

fn collection_href_with_base(
    base: &str,
    protocol: &str,
    path: &str,
    collection_id: &str,
) -> String {
    let prefix = format!("/{protocol}/");
    // The protocol router and path parser have already accepted this path.
    // Axum may have stripped a deployment prefix; the configured base below
    // supplies it once in either case.
    let relative = path.split_once(&prefix).map_or(path, |(_, rest)| rest);
    let mut segments = relative.split('/');
    let first = segments.next().unwrap_or(relative);
    let collection_path =
        if percent_encoding::percent_decode_str(first).decode_utf8_lossy() == collection_id {
            first.to_string()
        } else {
            format!("{first}/{}", segments.next().unwrap_or(collection_id))
        };
    format!("{base}/{protocol}/{collection_path}/")
}

#[cfg(test)]
mod move_copy_overlap_tests {
    //! #906: `MOVE /f/sub → /f` with `Overwrite: T` wiped `/f` before failing.
    use super::move_copy_overlap_error;
    use axum::http::StatusCode;

    fn status(src: &str, dst: &str) -> Option<StatusCode> {
        move_copy_overlap_error(src, dst).map(|e| e.status_code)
    }

    #[test]
    fn same_resource_is_forbidden_even_with_trailing_slash() {
        assert_eq!(
            status("Personal/f", "Personal/f"),
            Some(StatusCode::FORBIDDEN)
        );
        assert_eq!(
            status("Personal/f/", "Personal/f"),
            Some(StatusCode::FORBIDDEN)
        );
    }

    #[test]
    fn destination_inside_source_conflicts() {
        assert_eq!(
            status("Personal/a", "Personal/a/b"),
            Some(StatusCode::CONFLICT)
        );
    }

    #[test]
    fn destination_is_ancestor_of_source_conflicts() {
        assert_eq!(
            status("Personal/f/sub", "Personal/f"),
            Some(StatusCode::CONFLICT)
        );
        assert_eq!(
            status("Personal/f/sub", "Personal"),
            Some(StatusCode::CONFLICT)
        );
    }

    /// `COPY /a//b -> /a/b` with `Depth: 0` slipped past a string compare and
    /// replaced the folder with an empty one.
    #[test]
    fn repeated_slashes_do_not_hide_an_overlap() {
        assert_eq!(status("P/a//b", "P/a/b"), Some(StatusCode::FORBIDDEN));
        assert_eq!(status("P/a//b/c", "P/a/b"), Some(StatusCode::CONFLICT));
        assert_eq!(status("P/a/b", "P/a//b/c"), Some(StatusCode::CONFLICT));
    }

    #[test]
    fn sibling_with_common_prefix_is_allowed() {
        assert_eq!(status("Personal/a", "Personal/ab"), None);
        assert_eq!(status("Personal/ab", "Personal/a"), None);
        assert_eq!(status("Personal/a.txt", "Personal/b.txt"), None);
    }
}

#[cfg(test)]
mod tests {
    use super::{collection_href_with_base, decode_and_validate_path};

    #[test]
    fn collection_alias_survives_subpath_and_member_requests() {
        let id = "7c1341b2-e785-42b9-b2bd-919d87a539c2";
        for protocol in ["caldav", "carddav"] {
            for suffix in ["", "/", "/object.ics", "/object.vcf"] {
                assert_eq!(
                    collection_href_with_base(
                        "/cloud",
                        protocol,
                        &format!("/{protocol}/{id}{suffix}"),
                        id
                    ),
                    format!("/cloud/{protocol}/{id}/")
                );
                assert_eq!(
                    collection_href_with_base(
                        "/cloud",
                        protocol,
                        &format!("/cloud/{protocol}/admin/{id}{suffix}"),
                        id
                    ),
                    format!("/cloud/{protocol}/admin/{id}/")
                );
            }
        }
    }

    #[test]
    fn request_path_encoding_is_preserved() {
        let id = "7c1341b2-e785-42b9-b2bd-919d87a539c2";
        assert_eq!(
            collection_href_with_base(
                "",
                "caldav",
                &format!("/caldav/user%40example.com/{id}/event.ics"),
                id
            ),
            format!("/caldav/user%40example.com/{id}/")
        );
    }

    // ── Issue #315: WebDAV percent-decoding security tests ──
    // Regression pin: a%2Fb must NOT silently become a nested path a/b.
    // Paths containing / are NOT allowed in storage (path_service::validate_storage_name).

    #[test]
    fn plain_path_unchanged() {
        assert_eq!(decode_and_validate_path("simple").unwrap(), "simple");
        assert_eq!(
            decode_and_validate_path("folder/file.txt").unwrap(),
            "folder/file.txt"
        );
    }

    #[test]
    fn space_and_unicode_decoded() {
        assert_eq!(
            decode_and_validate_path("hello%20world").unwrap(),
            "hello world"
        );
        assert_eq!(
            decode_and_validate_path("caf%C3%A9").unwrap(), // UTF-8 for é
            "café"
        );
    }

    #[test]
    fn percent_2f_uppercase_rejected() {
        // %2F is the uppercase encoding of /
        assert!(decode_and_validate_path("a%2Fb").is_err());
    }

    #[test]
    fn percent_2f_lowercase_rejected() {
        // %2f is the lowercase encoding of / — both must be rejected
        assert!(decode_and_validate_path("a%2fb").is_err());
    }

    #[test]
    fn percent_5c_uppercase_rejected() {
        // %5C is the uppercase encoding of \
        assert!(decode_and_validate_path("a%5Cb").is_err());
    }

    #[test]
    fn percent_5c_lowercase_rejected() {
        // %5c is the lowercase encoding of \
        assert!(decode_and_validate_path("a%5cb").is_err());
    }

    #[test]
    fn percent_00_rejected() {
        assert!(decode_and_validate_path("folder/a%00b").is_err());
    }

    #[test]
    fn real_slash_still_splits() {
        // A real slash in the input is preserved (it's not encoded)
        assert_eq!(
            decode_and_validate_path("folder/file").unwrap(),
            "folder/file"
        );
    }

    #[test]
    fn destination_header_with_percent_2f_rejected() {
        // Simulate a Destination header like /webdav/folder/a%2Fb (should become a/b on decode, fail)
        assert!(decode_and_validate_path("folder/a%2Fb").is_err());
    }

    #[test]
    fn traversal_still_rejected_by_caller() {
        // . and .. are handled by the caller (reject_path_traversal), not here
        // but the helper itself doesn't decode them specially
        assert_eq!(decode_and_validate_path("..").unwrap(), "..");
        assert_eq!(decode_and_validate_path(".").unwrap(), ".");
    }
}

#[cfg(test)]
#[cfg(feature = "integration_tests")]
#[allow(dead_code)]
mod failed_lookup_tests {
    use std::path::Path;
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use sqlx::PgPool;
    use tower::ServiceExt;

    use crate::application::dtos::folder_dto::FolderDto;
    use crate::application::dtos::user_dto::CurrentCaller;
    use crate::application::ports::folder_ports::FolderUseCase;
    use crate::application::ports::scope_ports::ScopeSet;
    use crate::common::config::AppConfig;
    use crate::common::di::{AppServiceFactory, AppState, Bootstrap};
    use crate::domain::entities::user::{CallerKind, UserRole};
    use crate::infrastructure::db::DbPools;
    use crate::infrastructure::services::path_resolver_service::PathResolverService;
    use crate::integration_test_support::{drop_private_database, private_database};
    use crate::interfaces::api::handlers::webdav_handler::webdav_routes;
    use crate::interfaces::nextcloud::session::{NcSession, SharedNcSession};
    use crate::interfaces::nextcloud::webdav_handler::handle_nc_webdav;

    /// Method, path, extra headers, body.
    type Case<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)], &'a str);

    struct Fixture {
        state: Arc<AppState>,
        pool: PgPool,
        url: String,
        caller: Arc<CurrentCaller>,
        root: Arc<FolderDto>,
        _storage: tempfile::TempDir,
    }

    impl Fixture {
        /// A real service graph on its own database. The user's drive holds
        /// `a.txt`, `b.txt` and the folder `docs`.
        async fn new(tag: &str) -> Self {
            let (url, pool) = private_database(tag).await;
            let storage = tempfile::tempdir().unwrap();
            let config = AppConfig {
                storage_path: storage.path().to_path_buf(),
                ..AppConfig::default()
            };
            let locales = Path::new(env!("CARGO_MANIFEST_DIR")).join("frontend/static/locales");
            let state = AppServiceFactory::with_config(storage.path().into(), locales, config)
                .build_app_state(
                    Some(DbPools {
                        primary: pool.clone(),
                        maintenance: pool.clone(),
                    }),
                    Bootstrap::SpecOnly,
                )
                .await
                .expect("build the service graph");
            let p = crate::mount_it_support::provision_folder(
                &Arc::new(pool.clone()),
                "lookup",
                "docs",
            )
            .await;
            let docs = state
                .applications
                .folder_service
                .get_folder(&p.mount_folder_id.to_string())
                .await
                .unwrap();
            let root = state
                .applications
                .folder_service
                .get_folder(docs.parent_id.as_deref().unwrap())
                .await
                .unwrap();
            let caller = CurrentCaller {
                id: p.owner_id,
                username: "lookup".into(),
                email: "lookup@example.test".into(),
                kind: CallerKind::Internal(UserRole::User),
                dpop_jkt: None,
                token: Default::default(),
                scopes: ScopeSet::full(),
            };
            let f = Self {
                state: Arc::new(state),
                pool,
                url,
                caller: Arc::new(caller),
                root: Arc::new(root),
                _storage: storage,
            };
            for name in ["a.txt", "b.txt"] {
                let put = f.native(&f.state, "PUT", name, &[], name).await;
                assert_eq!(put, StatusCode::CREATED);
            }
            f
        }

        /// The same server, except that the path resolver cannot reach the database.
        fn without_resolver(&self) -> Arc<AppState> {
            let closed = sqlx::postgres::PgPoolOptions::new()
                .acquire_timeout(std::time::Duration::from_millis(50))
                .connect_lazy("postgres://nobody@127.0.0.1:1/none")
                .unwrap();
            let mut state = (*self.state).clone();
            state.path_resolver = Some(Arc::new(PathResolverService::new(Arc::new(closed))));
            Arc::new(state)
        }

        /// Reading this one row fails, everything else works.
        async fn break_row(&self, table: &str, name: &str) {
            let sql = format!("UPDATE storage.{table} SET created_at = 'infinity' WHERE name = $1");
            let done = sqlx::query(&sql).bind(name).execute(&self.pool).await;
            assert_eq!(done.unwrap().rows_affected(), 1);
        }

        /// Every live file (with its content hash) and folder.
        async fn rows(&self) -> Vec<String> {
            sqlx::query_scalar(
                "SELECT 'file ' || name || ' ' || blob_hash FROM storage.files WHERE NOT is_trashed
                 UNION ALL SELECT 'folder ' || path FROM storage.folders WHERE NOT is_trashed
                 ORDER BY 1",
            )
            .fetch_all(&self.pool)
            .await
            .unwrap()
        }

        async fn native(
            &self,
            state: &Arc<AppState>,
            method: &str,
            path: &str,
            headers: &[(&str, &str)],
            body: &str,
        ) -> StatusCode {
            let mut req = Request::builder()
                .method(method)
                .uri(format!("/webdav/{path}"));
            for (k, v) in headers {
                req = req.header(*k, *v);
            }
            let mut req = req.body(Body::from(body.to_owned())).unwrap();
            req.extensions_mut().insert(self.caller.clone());
            let app = webdav_routes().with_state(state.clone());
            app.oneshot(req).await.unwrap().status()
        }

        async fn nc(
            &self,
            state: &Arc<AppState>,
            method: &str,
            path: &str,
            headers: &[(&str, &str)],
            body: &str,
        ) -> StatusCode {
            let mut req = Request::builder()
                .method(method)
                .uri("/remote.php/dav/files/lookup/x");
            for (k, v) in headers {
                req = req.header(*k, *v);
            }
            let session = SharedNcSession::from_arc(Arc::new(NcSession {
                user: self.caller.clone(),
                raw_username: "lookup".into(),
                chroot: Some(self.root.clone()),
            }));
            let req = req.body(Body::from(body.to_owned())).unwrap();
            match handle_nc_webdav(state.clone(), req, session, path.to_owned()).await {
                Ok(res) => res.status(),
                Err(e) => e.status_code,
            }
        }

        async fn done(self) {
            drop_private_database(&self.pool, &self.url).await;
        }
    }

    const LOCK: &str = r#"<?xml version="1.0"?><D:lockinfo xmlns:D="DAV:"><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockinfo>"#;
    const PATCH: &[(&str, &str)] = &[
        ("Content-Type", "application/x-sabredav-partialupdate"),
        ("X-Update-Range", "append"),
    ];

    /// Enoiko #159: a lookup that failed was read as "nothing there". A PUT
    /// with `If-None-Match: *` then replaced the file it was meant to spare.
    #[tokio::test]
    async fn a_lookup_that_fails_is_a_server_error_on_every_door() {
        let f = Fixture::new("lookup_all").await;
        let broken = f.without_resolver();
        let before = f.rows().await;
        let mut wrong = Vec::new();
        for nc in [false, true] {
            let to = if nc {
                "/remote.php/dav/files/lookup/b.txt"
            } else {
                "/webdav/b.txt"
            };
            let keep: &[(&str, &str)] = &[("Destination", to), ("Overwrite", "F")];
            let replace: &[(&str, &str)] = &[("Destination", to), ("Overwrite", "T")];
            let mut requests: Vec<Case<'_>> = vec![
                ("PUT", "a.txt", &[("If-None-Match", "*")], "changed"),
                ("PUT", "new.txt", &[], "new"),
                ("PATCH", "a.txt", PATCH, "more"),
                ("MOVE", "a.txt", keep, ""),
                ("MOVE", "a.txt", replace, ""),
                ("DELETE", "a.txt", &[], ""),
                ("PROPFIND", "a.txt", &[("Depth", "0")], ""),
                ("GET", "a.txt", &[], ""),
                ("HEAD", "a.txt", &[], ""),
            ];
            if !nc {
                requests.push(("COPY", "a.txt", replace, ""));
                requests.push(("MKCOL", "new", &[], ""));
                requests.push(("LOCK", "new.txt", &[], LOCK));
            }
            for (method, path, headers, body) in requests {
                let status = if nc {
                    f.nc(&broken, method, path, headers, body).await
                } else {
                    f.native(&broken, method, path, headers, body).await
                };
                if !status.is_server_error() {
                    wrong.push(format!("nc={nc} {method} {path}: {status}"));
                }
            }
        }
        assert_eq!(f.rows().await, before, "{wrong:#?}");
        assert!(wrong.is_empty(), "{wrong:#?}");
        f.done().await;
    }

    /// The same with a database that is back for the next query: the PUT that
    /// asked for a new file replaced the existing one.
    #[tokio::test]
    async fn one_failed_lookup_does_not_let_a_put_overwrite() {
        let f = Fixture::new("lookup_once").await;
        let before = f.rows().await;
        let one = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(std::time::Duration::from_millis(500))
            .connect(&f.url)
            .await
            .unwrap();
        // Taken for 700 ms: the first lookup times out, the second one waits.
        let held = one.acquire().await.unwrap();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            drop(held);
        });
        let mut state = (*f.state).clone();
        state.path_resolver = Some(Arc::new(PathResolverService::new(Arc::new(one.clone()))));
        let new_only: &[(&str, &str)] = &[("If-None-Match", "*")];
        let state = Arc::new(state);
        let put = f.native(&state, "PUT", "a.txt", new_only, "changed");
        let status = put.await;
        assert_eq!(f.rows().await, before, "{status}");
        assert!(status.is_server_error(), "{status}");
        one.close().await;
        f.done().await;
    }

    /// The same with one unreadable row: the destination of a MOVE, the target
    /// of a LOCK or MKCOL, the parent of a PUT.
    #[tokio::test]
    async fn an_unreadable_row_is_not_a_free_name() {
        let f = Fixture::new("lookup_row").await;
        f.break_row("files", "b.txt").await;
        f.break_row("folders", "docs").await;
        let before = f.rows().await;
        let mut wrong = Vec::new();
        let native: &[Case<'_>] = &[
            ("LOCK", "docs", &[], LOCK),
            ("LOCK", "b.txt", &[], LOCK),
            ("PUT", "docs/x.txt", &[], "x"),
            ("MKCOL", "docs/x", &[], ""),
            ("MOVE", "a.txt", &[("Destination", "/webdav/b.txt")], ""),
            ("COPY", "a.txt", &[("Destination", "/webdav/b.txt")], ""),
            (
                "MOVE",
                "a.txt",
                &[("Destination", "/webdav/docs/a.txt")],
                "",
            ),
            (
                "COPY",
                "a.txt",
                &[("Destination", "/webdav/docs/a.txt")],
                "",
            ),
        ];
        for (method, path, headers, body) in native {
            let status = f.native(&f.state, method, path, headers, body).await;
            if !status.is_server_error() {
                wrong.push(format!("native {method} {path}: {status}"));
            }
        }
        let files = "/remote.php/dav/files/lookup";
        let (to_b, to_docs) = (format!("{files}/b.txt"), format!("{files}/docs/a.txt"));
        let nc: &[Case<'_>] = &[
            ("MKCOL", "docs", &[], ""),
            ("MKCOL", "docs/x", &[], ""),
            ("PUT", "docs/x.txt", &[], "x"),
            ("MOVE", "a.txt", &[("Destination", &to_b)], ""),
            ("MOVE", "a.txt", &[("Destination", &to_docs)], ""),
        ];
        for (method, path, headers, body) in nc {
            let status = f.nc(&f.state, method, path, headers, body).await;
            if !status.is_server_error() {
                wrong.push(format!("nc {method} {path}: {status}"));
            }
        }
        assert_eq!(f.rows().await, before, "{wrong:#?}");
        assert!(wrong.is_empty(), "{wrong:#?}");
        f.done().await;
    }

    /// Enoiko #159: macOS sends NFD. A LOCK on the folder `à` found nothing and
    /// put a file next to it; a PUT took the name for free.
    #[tokio::test]
    async fn the_nfd_spelling_finds_the_nfc_name() {
        let f = Fixture::new("lookup_nfd").await;
        assert_eq!(f.native(&f.state, "MKCOL", "%C3%A0", &[], "").await, 201);
        assert_eq!(f.native(&f.state, "PUT", "%C3%A8", &[], "e").await, 201);
        assert_eq!(f.native(&f.state, "PUT", "%C3%A0/x", &[], "x").await, 201);
        // Below an NFD folder name: refused after the whole upload.
        let put = f.native(&f.state, "PUT", "a%CC%80/x", &[], "x").await;
        let nc = f.nc(&f.state, "PUT", "a\u{300}/x", &[], "x").await;
        assert!(put.is_success() && nc.is_success(), "{put} {nc}");
        let before = f.rows().await;
        let lock = f.native(&f.state, "LOCK", "a%CC%80", &[], LOCK).await;
        assert_eq!((lock.as_u16(), f.rows().await), (200, before.clone()));
        let once: &[(&str, &str)] = &[("If-None-Match", "*")];
        let put = f.native(&f.state, "PUT", "e%CC%80", once, "x").await;
        assert_eq!((put.as_u16(), f.rows().await), (412, before.clone()));
        let put = f.nc(&f.state, "PUT", "e\u{300}", once, "x").await;
        assert_eq!((put.as_u16(), f.rows().await), (412, before));
        f.done().await;
    }

    /// The lock was kept under the spelling of the request, so a PUT with the
    /// other one overwrote the locked file.
    #[tokio::test]
    async fn a_lock_holds_for_both_spellings() {
        let f = Fixture::new("lookup_lock").await;
        assert_eq!(f.native(&f.state, "PUT", "%C3%A8", &[], "e").await, 201);
        let before = f.rows().await;
        assert_eq!(f.native(&f.state, "LOCK", "e%CC%80", &[], LOCK).await, 200);
        for name in ["%C3%A8", "e%CC%80"] {
            assert_eq!(
                f.native(&f.state, "PUT", name, &[], "x").await,
                423,
                "{name}"
            );
        }
        assert_eq!(f.rows().await, before);
        f.done().await;
    }

    /// The NextCloud MKCOL looked for folders only. A folder with the name of a
    /// file won every lookup after that, so the file was out of reach.
    #[tokio::test]
    async fn mkcol_does_not_take_the_name_of_a_file() {
        let f = Fixture::new("lookup_mkcol").await;
        assert_eq!(f.native(&f.state, "PUT", "%C3%A8", &[], "e").await, 201);
        let before = f.rows().await;
        let nc = ["a.txt", "docs", "\u{e8}", "e\u{300}"];
        for name in nc {
            assert_eq!(f.nc(&f.state, "MKCOL", name, &[], "").await, 405, "{name}");
        }
        for name in ["a.txt", "docs", "%C3%A8", "e%CC%80"] {
            let made = f.native(&f.state, "MKCOL", name, &[], "").await;
            assert_eq!(made, 405, "{name}");
        }
        assert_eq!(f.rows().await, before);
        f.done().await;
    }

    /// Enoiko #159: LOCK on a free name creates an empty file of unknown type,
    /// and the PUT that brought the content left it `application/octet-stream`.
    #[tokio::test]
    async fn a_put_after_lock_sets_the_type() {
        let f = Fixture::new("lookup_type").await;
        let text: &[(&str, &str)] = &[("Content-Type", "text/plain")];
        for name in ["notes", "memo"] {
            assert_eq!(f.native(&f.state, "LOCK", name, &[], LOCK).await, 201);
            // The lock would refuse the PUT; only the type matters here.
            let locks = &f.state.webdav_lock_store;
            let path = format!("{}/{name}", f.root.path.trim_matches('/'));
            let lock = locks.get_by_path(f.root.drive_id, &path).unwrap();
            assert!(locks.release(&lock.info.token));
        }
        let native = f.native(&f.state, "PUT", "notes", text, "hello").await;
        let nc = f.nc(&f.state, "PUT", "memo", text, "hello").await;
        assert!(native.is_success() && nc.is_success(), "{native} {nc}");
        let types: Vec<(String, i16)> = sqlx::query_as(
            "SELECT mime_type, category_order FROM storage.files WHERE name IN ('notes', 'memo')",
        )
        .fetch_all(&f.pool)
        .await
        .unwrap();
        let want = crate::application::dtos::display_helpers::category_order_for("x", "text/plain");
        assert_eq!(types, vec![("text/plain".to_string(), want); 2]);
        f.done().await;
    }
}
