//! TOML configuration file → environment variables.
//!
//! Every setting Enoiko reads is an `OXICLOUD_*` environment variable, in
//! `AppConfig::from_env()` and in the handful of readers that run before it
//! (`common::runtime`) or alongside it (`cookie_auth`, `trusted_proxy`). A
//! config file therefore does not replace that surface — it fills it: the
//! document is flattened into the same variables before anything reads them,
//! so one loader covers every reader, present and future, without touching
//! a single call site.
//!
//! The mapping needs no translation table: a key is the variable name with
//! the `OXICLOUD_` prefix dropped, lower-cased, and the leading table is the
//! section it belongs to.
//!
//! ```toml
//! [server]
//! server_port = 8085
//! base_path = "/cloud"
//!
//! [auth.rate_limit]      # nested tables join back into the name
//! login_max = 10         # → OXICLOUD_RATE_LIMIT_LOGIN_MAX
//! ```
//!
//! Unlike the environment, a config file can be checked: a key that does not
//! name a real setting fails the boot instead of being silently ignored.
//!
//! Precedence is the conventional one — compiled defaults < config file <
//! environment — so a variable set for the process still wins over the file.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

/// Top-level tables, in the order the example file lists them.
pub const SECTIONS: &[&str] = &[
    "server",
    "database",
    "auth",
    "storage",
    "features",
    "integrations",
];

/// Every setting a config file may carry, as `(section, variable)`.
///
/// Kept honest by `known_table_covers_every_env_var`, which scans the source
/// for `config::var("OXICLOUD_…")` reads and fails on anything missing here.
pub const KNOWN: &[(&str, &str)] = &[
    // ── [server] ─────────────────────────────────────────────────────────
    ("server", "OXICLOUD_BASE_PATH"),
    ("server", "OXICLOUD_THEMES_PATH"),
    ("server", "OXICLOUD_GEOIP_DATABASE_PATH"),
    ("server", "OXICLOUD_GEOIP_STALE_AFTER_DAYS"),
    ("server", "OXICLOUD_FORCE_DEFAULT_THEME"),
    ("server", "OXICLOUD_BASE_URL"),
    ("server", "OXICLOUD_DEFAULT_LOCALE"),
    ("server", "OXICLOUD_MAX_BLOCKING_THREADS"),
    ("server", "OXICLOUD_MESSAGEBUS_ENABLE"),
    ("server", "OXICLOUD_MESSAGEBUS_KEEPALIVE_SECONDS"),
    ("server", "OXICLOUD_METRICS_LISTEN"),
    ("server", "OXICLOUD_NEXTCLOUD_ENABLED"),
    ("server", "OXICLOUD_NEXTCLOUD_INSTANCE_ID"),
    ("server", "OXICLOUD_NEXTCLOUD_VERSION"),
    ("server", "OXICLOUD_REUSE_PORT"),
    ("server", "OXICLOUD_SERVER_HOST"),
    ("server", "OXICLOUD_SERVER_PORT"),
    ("server", "OXICLOUD_JOBS_STARTUP"),
    ("server", "OXICLOUD_JOBS_SCHEDULED"),
    ("server", "OXICLOUD_JOBS_NOTIFY_MIN_SEVERITY"),
    ("server", "OXICLOUD_JOBS_NOTIFY_EMAIL_TO"),
    ("server", "OXICLOUD_WEBHOOK_URL"),
    ("server", "OXICLOUD_WEBHOOK_FORMAT"),
    ("server", "OXICLOUD_WEBHOOK_TARGET"),
    // Deprecated spelling of OXICLOUD_JOBS_STARTUP, still read so an
    // existing deployment keeps working; listed here because this table
    // must cover every variable the code reads, not only the current
    // names.
    ("server", "OXICLOUD_STARTUP_JOBS"),
    ("server", "OXICLOUD_STATIC_PATH"),
    ("server", "OXICLOUD_TEMP_DIR"),
    ("server", "OXICLOUD_TREE_ETAG_FLUSH_MS"),
    ("server", "OXICLOUD_TRUST_PROXY_CIDR"),
    ("server", "OXICLOUD_TRUST_PROXY_HEADERS"),
    ("server", "OXICLOUD_WEBDAV_DRIVE_LISTING_PREFIX"),
    ("server", "OXICLOUD_WORKER_THREADS"),
    // ── [database] ─────────────────────────────────────────────────────────
    ("database", "OXICLOUD_DB_CONNECTION_STRING"),
    ("database", "OXICLOUD_DB_MAINTENANCE_MAX_CONNECTIONS"),
    ("database", "OXICLOUD_DB_MAINTENANCE_MIN_CONNECTIONS"),
    ("database", "OXICLOUD_DB_MAX_CONNECTIONS"),
    ("database", "OXICLOUD_DB_MIN_CONNECTIONS"),
    ("database", "OXICLOUD_DB_POOL_MONITOR_INTERVAL_SECS"),
    ("database", "OXICLOUD_DB_STATEMENT_TIMEOUT_SECS"),
    ("database", "OXICLOUD_GRANT_CLEANUP_ENABLED"),
    ("database", "OXICLOUD_GRANT_CLEANUP_GRACE_DAYS"),
    ("database", "OXICLOUD_GRANT_CLEANUP_INTERVAL_HOURS"),
    // ── [auth] ─────────────────────────────────────────────────────────
    ("auth", "OXICLOUD_ACCESS_TOKEN_EXPIRY_SECS"),
    ("auth", "OXICLOUD_ALLOW_EXTERNAL_USERS"),
    ("auth", "OXICLOUD_APP_PASSWORD_CLEANUP_GRACE_DAYS"),
    ("auth", "OXICLOUD_APP_PASSWORD_CLEANUP_INTERVAL_HOURS"),
    ("auth", "OXICLOUD_APP_PASSWORD_IDLE_EXPIRY_DAYS"),
    ("auth", "OXICLOUD_APP_PASSWORD_UNUSED_EXPIRY_DAYS"),
    ("auth", "OXICLOUD_AUTHZ_ENGINE"),
    ("auth", "OXICLOUD_AUTH_METHODS"),
    ("auth", "OXICLOUD_AUTH_MIN_PASSWORD_LENGTH"),
    ("auth", "OXICLOUD_AUTH_OPAQUE_KSF_ITERATIONS"),
    ("auth", "OXICLOUD_AUTH_OPAQUE_KSF_MEMORY_KIB"),
    ("auth", "OXICLOUD_AUTH_OPAQUE_KSF_PARALLELISM"),
    ("auth", "OXICLOUD_AUTH_OPAQUE_MODE"),
    ("auth", "OXICLOUD_AUTH_OPAQUE_SERVER_SETUP"),
    ("auth", "OXICLOUD_AUTH_POLICIES"),
    ("auth", "OXICLOUD_COOKIE_SECURE"),
    ("auth", "OXICLOUD_DISABLE_REGISTRATION"),
    ("auth", "OXICLOUD_DPOP_MODE"),
    ("auth", "OXICLOUD_EXPOSE_SYSTEM_USERS"),
    ("auth", "OXICLOUD_EXTERNAL_EMAIL_DOMAINS"),
    ("auth", "OXICLOUD_HASH_MEMORY_COST"),
    ("auth", "OXICLOUD_HASH_PARALLELISM"),
    ("auth", "OXICLOUD_HASH_TIME_COST"),
    ("auth", "OXICLOUD_JWT_SECRET"),
    ("auth", "OXICLOUD_LOCKOUT_DURATION_SECS"),
    ("auth", "OXICLOUD_LOCKOUT_MAX_FAILURES"),
    ("auth", "OXICLOUD_MAGIC_LINK_INVITE_PER_CALLER_PER_HOUR"),
    ("auth", "OXICLOUD_MAGIC_LINK_INVITE_TTL_HOURS"),
    ("auth", "OXICLOUD_MAGIC_LINK_LOGIN_TTL_MINUTES"),
    ("auth", "OXICLOUD_MAGIC_LINK_OPEN_TO_PASSWORD_USERS"),
    ("auth", "OXICLOUD_MAGIC_LINK_SEND_PER_EMAIL_PER_HOUR"),
    ("auth", "OXICLOUD_MAGIC_LINK_SEND_PER_IP_PER_HOUR"),
    ("auth", "OXICLOUD_MAGIC_LINK_TTL_HOURS"),
    ("auth", "OXICLOUD_OIDC_ADMIN_GROUPS"),
    ("auth", "OXICLOUD_OIDC_ALLOWED_GROUPS"),
    ("auth", "OXICLOUD_OIDC_AUTO_LINK_EMAIL_MATCH"),
    ("auth", "OXICLOUD_OIDC_AUTO_PROVISION"),
    ("auth", "OXICLOUD_OIDC_CLIENT_ID"),
    ("auth", "OXICLOUD_OIDC_CLIENT_SECRET"),
    ("auth", "OXICLOUD_OIDC_DISABLE_PASSWORD_LOGIN"),
    ("auth", "OXICLOUD_OIDC_ENABLED"),
    ("auth", "OXICLOUD_OIDC_FRONTEND_URL"),
    ("auth", "OXICLOUD_OIDC_GROUPS_CLAIM"),
    ("auth", "OXICLOUD_OIDC_ISSUER_URL"),
    ("auth", "OXICLOUD_OIDC_PROVIDER_NAME"),
    ("auth", "OXICLOUD_OIDC_REDIRECT_URI"),
    ("auth", "OXICLOUD_OIDC_SCOPES"),
    ("auth", "OXICLOUD_RATE_LIMIT_DELTA_UPLOAD_MAX"),
    ("auth", "OXICLOUD_RATE_LIMIT_DELTA_UPLOAD_WINDOW_SECS"),
    ("auth", "OXICLOUD_RATE_LIMIT_LOGIN_MAX"),
    ("auth", "OXICLOUD_RATE_LIMIT_LOGIN_WINDOW_SECS"),
    ("auth", "OXICLOUD_RATE_LIMIT_REFRESH_MAX"),
    ("auth", "OXICLOUD_RATE_LIMIT_REFRESH_WINDOW_SECS"),
    ("auth", "OXICLOUD_RATE_LIMIT_AUTH_FAILURE_MAX"),
    ("auth", "OXICLOUD_RATE_LIMIT_AUTH_FAILURE_WINDOW_SECS"),
    ("auth", "OXICLOUD_RATE_LIMIT_REGISTER_MAX"),
    ("auth", "OXICLOUD_RATE_LIMIT_REGISTER_WINDOW_SECS"),
    ("auth", "OXICLOUD_RATE_LIMIT_USER_PROFILE_MAX"),
    ("auth", "OXICLOUD_RATE_LIMIT_USER_PROFILE_WINDOW_SECS"),
    ("auth", "OXICLOUD_REFRESH_TOKEN_EXPIRY_SECS"),
    ("auth", "OXICLOUD_REFRESH_TOKEN_GRACE_SECS"),
    ("auth", "OXICLOUD_REGISTRATION_ALLOWED_EMAIL_DOMAINS"),
    ("auth", "OXICLOUD_REQUIRE_VERIFIED_EMAIL"),
    ("auth", "OXICLOUD_SHARE_SESSION_EXPIRY_SECS"),
    // ── [storage] ─────────────────────────────────────────────────────────
    ("storage", "OXICLOUD_BACKUP_DESTINATION"),
    ("storage", "OXICLOUD_BACKUP_RESTORE_STORAGE"),
    ("storage", "OXICLOUD_AZURE_ACCOUNT_KEY"),
    ("storage", "OXICLOUD_AZURE_ACCOUNT_NAME"),
    ("storage", "OXICLOUD_AZURE_CONTAINER"),
    ("storage", "OXICLOUD_AZURE_ENDPOINT_URL"),
    ("storage", "OXICLOUD_AZURE_SAS_TOKEN"),
    ("storage", "OXICLOUD_CHUNK_DIR"),
    ("storage", "OXICLOUD_CHUNK_MAX_BYTES"),
    ("storage", "OXICLOUD_DEFAULT_ADMIN_QUOTA_BYTES"),
    ("storage", "OXICLOUD_DEFAULT_SHARED_DRIVE_QUOTA_BYTES"),
    ("storage", "OXICLOUD_DEFAULT_USER_QUOTA_BYTES"),
    ("storage", "OXICLOUD_DIRECT_PUT_MAX_BYTES"),
    ("storage", "OXICLOUD_INGEST_OVERLAP"),
    ("storage", "OXICLOUD_LEGACY_RECHUNK"),
    ("storage", "OXICLOUD_LOCAL_READ_PREFETCH"),
    ("storage", "OXICLOUD_MAX_UPLOAD_SIZE"),
    ("storage", "OXICLOUD_S3_ACCESS_KEY"),
    ("storage", "OXICLOUD_S3_BUCKET"),
    ("storage", "OXICLOUD_S3_ENDPOINT_URL"),
    ("storage", "OXICLOUD_S3_FORCE_PATH_STYLE"),
    ("storage", "OXICLOUD_S3_REGION"),
    ("storage", "OXICLOUD_S3_SECRET_KEY"),
    ("storage", "OXICLOUD_STORAGE_BACKEND"),
    ("storage", "OXICLOUD_STORAGE_CACHE_ENABLED"),
    ("storage", "OXICLOUD_STORAGE_CACHE_MAX_SIZE"),
    ("storage", "OXICLOUD_STORAGE_CACHE_PATH"),
    ("storage", "OXICLOUD_STORAGE_ENCRYPTION_ENABLED"),
    ("storage", "OXICLOUD_STORAGE_ENCRYPTION_KEY"),
    ("storage", "OXICLOUD_STORAGE_ENTRIES"),
    // `off` (or 0) disables the boot-time key probe; a number overrides how
    // many of the OLDEST objects it samples. Default 3 — see
    // `storage_key_probe`.
    ("storage", "OXICLOUD_STORAGE_KEY_PROBE"),
    ("storage", "OXICLOUD_STORAGE_PATH"),
    ("storage", "OXICLOUD_STORAGE_RETRY_BACKOFF_MULTIPLIER"),
    ("storage", "OXICLOUD_STORAGE_RETRY_ENABLED"),
    ("storage", "OXICLOUD_STORAGE_RETRY_INITIAL_BACKOFF_MS"),
    ("storage", "OXICLOUD_STORAGE_RETRY_MAX_BACKOFF_MS"),
    ("storage", "OXICLOUD_STORAGE_RETRY_MAX_RETRIES"),
    ("storage", "OXICLOUD_STORAGE_TIMEOUT_METADATA_MS"),
    ("storage", "OXICLOUD_STORAGE_TIMEOUT_OPEN_MS"),
    ("storage", "OXICLOUD_STORAGE_TIMEOUT_WRITE_MS"),
    ("storage", "OXICLOUD_STORAGE_USAGE_RECONCILE_SECS"),
    ("storage", "OXICLOUD_SYNC_LOG_MAX_ROWS_PER_COLLECTION"),
    ("storage", "OXICLOUD_SYNC_LOG_RETENTION_DAYS"),
    (
        "storage",
        "OXICLOUD_SYNC_LOG_RETENTION_SWEEP_INTERVAL_HOURS",
    ),
    // ── [features] ─────────────────────────────────────────────────────────
    ("features", "OXICLOUD_CONTENT_INDEX_DIR"),
    ("features", "OXICLOUD_CONTENT_INDEX_FLUSH_MS"),
    ("features", "OXICLOUD_CONTENT_INDEX_MAX_FILE_BYTES"),
    ("features", "OXICLOUD_CONTENT_INDEX_MAX_TEXT_BYTES"),
    ("features", "OXICLOUD_ENABLE_CALDAV"),
    ("features", "OXICLOUD_ENABLE_CARDDAV"),
    ("features", "OXICLOUD_ENABLE_CONTACTS"),
    ("features", "OXICLOUD_ENABLE_CALENDARS"),
    ("features", "OXICLOUD_ENABLE_CONTENT_SEARCH"),
    ("features", "OXICLOUD_ENABLE_EXTERNAL_MOUNTS"),
    ("features", "OXICLOUD_ENABLE_FACES"),
    ("features", "OXICLOUD_COLLAB_DEBOUNCE_IDLE_MS"),
    ("features", "OXICLOUD_COLLAB_DEBOUNCE_MAX_MS"),
    ("features", "OXICLOUD_COLLAB_DEBOUNCE_TICK_MS"),
    ("features", "OXICLOUD_COLLAB_IDLE_BATCH_LIMIT"),
    ("features", "OXICLOUD_COLLAB_IDLE_SCAN_INTERVAL_SECS"),
    ("features", "OXICLOUD_COLLAB_IDLE_TTL_MINUTES"),
    ("features", "OXICLOUD_COLLAB_IDLE_TTL_SECONDS"),
    ("features", "OXICLOUD_COLLAB_MAX_DOC_BYTES"),
    ("features", "OXICLOUD_ENABLE_FILE_SHARING"),
    ("features", "OXICLOUD_ENABLE_MARKDOWN_COLLAB"),
    ("features", "OXICLOUD_ENABLE_MUSIC"),
    ("features", "OXICLOUD_ENABLE_NEXTCLOUD"),
    ("features", "OXICLOUD_ENABLE_PHOTOS"),
    ("features", "OXICLOUD_ENABLE_PLACES"),
    ("features", "OXICLOUD_ENABLE_PLUGINS"),
    ("features", "OXICLOUD_ENABLE_RECENT_CHANGES"),
    ("features", "OXICLOUD_ENABLE_SEARCH"),
    ("features", "OXICLOUD_ENABLE_SHARED_WORKER_BUS"),
    ("features", "OXICLOUD_ENABLE_TRASH"),
    ("features", "OXICLOUD_ENABLE_VIDEO_THUMBNAILS"),
    ("features", "OXICLOUD_ENABLE_WEBDAV"),
    ("features", "OXICLOUD_FACES_DETECTOR_MODEL"),
    ("features", "OXICLOUD_FACES_DET_SIZE"),
    ("features", "OXICLOUD_FACES_DET_THRESHOLD"),
    ("features", "OXICLOUD_FACES_EMBEDDER_MODEL"),
    ("features", "OXICLOUD_FACES_INDEX_CONCURRENCY"),
    ("features", "OXICLOUD_FACES_INTRA_THREADS"),
    ("features", "OXICLOUD_FACES_NMS_THRESHOLD"),
    ("features", "OXICLOUD_FACES_ORT_DYLIB"),
    ("features", "OXICLOUD_FFMPEG_PATH"),
    ("features", "OXICLOUD_FILE_TOUCHES_RETENTION_DAYS"),
    ("features", "OXICLOUD_NOTIFICATIONS_RETENTION_DAYS"),
    ("features", "OXICLOUD_NOTIFY_INTERNAL_USERS_ON_SHARE"),
    ("features", "OXICLOUD_PLUGINS_DIR"),
    ("features", "OXICLOUD_PLUGIN_CACHE_IDLE_TTL_SECS"),
    ("features", "OXICLOUD_PLUGIN_LOG_DIR"),
    ("features", "OXICLOUD_PLUGIN_LOG_MAX_FILE_BYTES"),
    ("features", "OXICLOUD_PLUGIN_LOG_MAX_SEGMENTS"),
    ("features", "OXICLOUD_PLUGIN_LOG_QUEUE_CAPACITY"),
    ("features", "OXICLOUD_PLUGIN_LOG_RETENTION_DAYS"),
    ("features", "OXICLOUD_PLUGIN_LOG_TOTAL_MAX_BYTES"),
    ("features", "OXICLOUD_PLUGIN_MAX_BUNDLE_DECOMPRESSED_BYTES"),
    ("features", "OXICLOUD_PLUGIN_MAX_CONCURRENT_INVOCATIONS"),
    ("features", "OXICLOUD_PLUGIN_MAX_INPUT_BYTES"),
    ("features", "OXICLOUD_PLUGIN_MAX_MEMORY_PAGES"),
    ("features", "OXICLOUD_PLUGIN_TIMEOUT_MS"),
    ("features", "OXICLOUD_SEARCH_CACHE_MAX_BYTES"),
    ("features", "OXICLOUD_THUMBNAIL_DECODE_CONCURRENCY"),
    ("features", "OXICLOUD_VIDEO_THUMBNAIL_CONCURRENCY"),
    ("features", "OXICLOUD_VIDEO_THUMBNAIL_MAX_MB"),
    ("features", "OXICLOUD_VIDEO_THUMBNAIL_TIMEOUT_SECS"),
    // ── [integrations] ─────────────────────────────────────────────────────────
    ("integrations", "OXICLOUD_SMTP_FROM"),
    ("integrations", "OXICLOUD_SMTP_HOST"),
    ("integrations", "OXICLOUD_SMTP_MOCK"),
    ("integrations", "OXICLOUD_SMTP_PASS"),
    ("integrations", "OXICLOUD_SMTP_PORT"),
    ("integrations", "OXICLOUD_SMTP_TLS"),
    ("integrations", "OXICLOUD_SMTP_USER"),
    ("integrations", "OXICLOUD_WOPI_BASE_URL"),
    ("integrations", "OXICLOUD_WOPI_DISCOVERY_URL"),
    ("integrations", "OXICLOUD_WOPI_ENABLED"),
    ("integrations", "OXICLOUD_WOPI_LOCK_TTL_SECS"),
    ("integrations", "OXICLOUD_WOPI_PUBLIC_BASE_URL"),
    ("integrations", "OXICLOUD_WOPI_SECRET"),
    ("integrations", "OXICLOUD_WOPI_TOKEN_TTL_SECS"),
];

/// Keys a `[storage.entries.<name>]` table may carry. The entry name is the
/// operator's own label, so these variables are built per entry
/// (`OXICLOUD_STORAGE_<name>_BACKEND`) and cannot be listed in [`KNOWN`].
pub const ENTRY_KEYS: &[&str] = &[
    "AZURE_ACCOUNT_KEY",
    "AZURE_ACCOUNT_NAME",
    "AZURE_CONTAINER",
    "AZURE_ENDPOINT_URL",
    "AZURE_SAS_TOKEN",
    "BACKEND",
    "ENCRYPTION_KEY",
    "ROOT_DIR",
    "S3_ACCESS_KEY",
    "S3_BUCKET",
    "S3_ENDPOINT_URL",
    "S3_FORCE_PATH_STYLE",
    "S3_REGION",
    "S3_SECRET_KEY",
];

/// Whether `name` is a setting: one of [`KNOWN`], or a key of a storage entry.
pub fn is_setting(name: &str) -> bool {
    is_known(name) || split_entry(name).is_some()
}

fn is_known(name: &str) -> bool {
    KNOWN.iter().any(|(_, var)| *var == name)
}

/// `OXICLOUD_STORAGE_<entry>_<KEY>` as `(entry, KEY)`. No key ends with
/// another one, so the entry may contain underscores.
fn split_entry(name: &str) -> Option<(&str, &str)> {
    let rest = name.strip_prefix("OXICLOUD_STORAGE_")?;
    ENTRY_KEYS.iter().find_map(|key| {
        let entry = rest.strip_suffix(key)?.strip_suffix('_')?;
        (!entry.is_empty()).then_some((entry, *key))
    })
}

/// Names with our prefix that are not settings but may be in the environment.
/// `OXICLOUD_CONFIG` names the config file. `build.rs` sets the other two, and
/// `cargo run` passes them on. A list, not a pattern, so that every addition
/// is a visible decision.
const NOT_SETTINGS: &[&str] = &["OXICLOUD_CONFIG", "OXICLOUD_TAG", "OXICLOUD_VERSION"];

/// The `OXICLOUD_*` names among `names` that nothing reads, sorted, each with
/// the setting it was probably meant to be (#136). `entries` are the declared
/// storage entries: the variables of any other entry are not read.
pub fn unrecognised(
    names: impl Iterator<Item = String>,
    entries: &[&str],
) -> Vec<(String, Option<String>)> {
    let is_read = |name: &str| {
        is_known(name) || split_entry(name).is_some_and(|(entry, _)| entries.contains(&entry))
    };
    let mut unknown: Vec<_> = names
        .filter(|name| name.starts_with("OXICLOUD_"))
        .filter(|name| !NOT_SETTINGS.contains(&name.as_str()) && !is_read(setting_of(name)))
        .map(|name| {
            let closest = match split_entry(setting_of(&name)) {
                Some((label, key)) => closest_entry(label, entries)
                    .map(|entry| format!("OXICLOUD_STORAGE_{entry}_{key}{}", file_suffix(&name))),
                None => closest_setting(&name),
            };
            (name, closest)
        })
        .collect();
    unknown.sort();
    unknown
}

/// The declared setting at most two typos away from `name`, in the same form.
fn closest_setting(name: &str) -> Option<String> {
    let base = setting_of(name);
    let (distance, var) = KNOWN
        .iter()
        .map(|(_, var)| (edit_distance(base, var), *var))
        .min()?;
    (distance <= 2).then(|| format!("{var}{}", file_suffix(name)))
}

/// The declared entry whose label is closest. The case does not count, and a
/// short label must be closer: `s4` is no typo of `s3`.
fn closest_entry<'a>(label: &str, entries: &[&'a str]) -> Option<&'a str> {
    let label = label.to_lowercase();
    let (distance, entry) = entries
        .iter()
        .map(|entry| (edit_distance(&label, entry), *entry))
        .min()?;
    (distance <= 2 && distance * 3 <= label.len()).then_some(entry)
}

/// Levenshtein distance.
fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diagonal = i;
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let replace = diagonal + usize::from(x != *y);
            diagonal = row[j + 1];
            row[j + 1] = replace.min(diagonal + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// What went wrong while reading a config file.
#[derive(Debug)]
pub enum ConfigFileError {
    /// The file could not be read.
    Read(String),
    /// The document is not valid TOML.
    Parse(String),
    /// A table, key or value the schema does not allow.
    Schema(String),
}

impl fmt::Display for ConfigFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(m) | Self::Parse(m) | Self::Schema(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for ConfigFileError {}

type Result<T> = std::result::Result<T, ConfigFileError>;

/// The variable a dotted key path maps to: the path minus its section,
/// upper-cased and prefixed.
fn env_name(path: &[String]) -> String {
    let mut name = String::from("OXICLOUD");
    for segment in &path[1..] {
        name.push('_');
        name.push_str(&segment.to_uppercase());
    }
    name
}

/// `X_FILE` is another way to give `X`, not a setting of its own.
pub fn setting_of(name: &str) -> &str {
    name.strip_suffix("_FILE").unwrap_or(name)
}

/// `_FILE` if `name` is in that form, else nothing.
fn file_suffix(name: &str) -> &str {
    &name[setting_of(name).len()..]
}

/// Render a scalar the way the environment would carry it. Arrays join with
/// `,` — the separator every list-valued variable already parses.
fn render(value: &toml::Value, path: &str) -> Result<String> {
    Ok(match value {
        toml::Value::String(s) => s.clone(),
        toml::Value::Integer(i) => i.to_string(),
        toml::Value::Float(x) => x.to_string(),
        toml::Value::Boolean(b) => b.to_string(),
        toml::Value::Array(items) => {
            let mut parts = Vec::with_capacity(items.len());
            for item in items {
                if matches!(item, toml::Value::Array(_) | toml::Value::Table(_)) {
                    return Err(ConfigFileError::Schema(format!(
                        "`{path}`: a list may only hold strings, numbers or booleans"
                    )));
                }
                parts.push(render(item, path)?);
            }
            parts.join(",")
        }
        toml::Value::Datetime(d) => d.to_string(),
        toml::Value::Table(_) => unreachable!("tables are walked, not rendered"),
    })
}

/// Flatten a parsed document into `(variable, value)` pairs.
fn walk(
    table: &toml::Table,
    path: &mut Vec<String>,
    out: &mut BTreeMap<String, String>,
) -> Result<()> {
    for (key, value) in table {
        path.push(key.clone());
        if let toml::Value::Table(inner) = value {
            if path.len() == 1 && !SECTIONS.contains(&key.as_str()) {
                return Err(ConfigFileError::Schema(format!(
                    "`[{key}]` is not a config section — expected one of {}",
                    SECTIONS.join(", ")
                )));
            }
            walk(inner, path, out)?;
        } else {
            if path.len() < 2 {
                return Err(ConfigFileError::Schema(format!(
                    "`{key}` sits outside every section — put it under one of {}",
                    SECTIONS.join(", ")
                )));
            }
            let dotted = path.join(".");
            if path.len() > 2 && path[0] == "storage" && path[1] == "entries" {
                // `[storage.entries.<name>]` — the middle segment is the
                // operator's label and keeps its case; the variables are
                // built per entry, so they are checked against ENTRY_KEYS.
                if path.len() != 4 {
                    return Err(ConfigFileError::Schema(format!(
                        "`{dotted}`: a storage entry is `[storage.entries.<name>]` with plain keys"
                    )));
                }
                let suffix = path[3].to_uppercase();
                if !ENTRY_KEYS.contains(&setting_of(&suffix)) {
                    return Err(ConfigFileError::Schema(format!(
                        "`{dotted}` is not a storage-entry setting — expected one of {}",
                        ENTRY_KEYS.join(", ").to_lowercase()
                    )));
                }
                let entry = &path[2];
                out.insert(
                    format!("OXICLOUD_STORAGE_{entry}_{suffix}"),
                    render(value, &dotted)?,
                );
                path.pop();
                continue;
            }
            let name = env_name(path);
            let section = &path[0];
            match KNOWN.iter().find(|(_, var)| *var == setting_of(&name)) {
                Some((owner, _)) if owner == section => {
                    out.insert(name, render(value, &dotted)?);
                }
                Some((owner, _)) => {
                    return Err(ConfigFileError::Schema(format!(
                        "`{dotted}` names `{name}`, which belongs to `[{owner}]`, not `[{section}]`"
                    )));
                }
                None => {
                    return Err(ConfigFileError::Schema(format!(
                        "`{dotted}` is not a setting (it would be `{name}`)"
                    )));
                }
            }
        }
        path.pop();
    }
    Ok(())
}

/// Parse a TOML document into the environment variables it sets.
pub fn flatten(document: &str) -> Result<BTreeMap<String, String>> {
    let table: toml::Table = document
        .parse()
        .map_err(|e| ConfigFileError::Parse(format!("{e}")))?;
    let mut out = BTreeMap::new();
    walk(&table, &mut Vec::new(), &mut out)?;
    Ok(out)
}

/// How many settings a config file contributed, and how many it yielded to
/// the environment.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Applied {
    /// Settings exported from the file.
    pub set: usize,
    /// Settings the file declares that were already in the environment, which
    /// therefore keeps its value.
    pub overridden: usize,
}

/// Read `path` and export everything it declares that the environment does
/// not already carry.
///
/// The environment wins: defaults < config file < environment. A variable set
/// for the process is the more specific, more immediate instruction — that is
/// what `-e` on a container, a systemd `Environment=` line or a one-off shell
/// export means, and a config file is the baseline it adjusts.
pub fn apply(path: &Path) -> Result<Applied> {
    let document = std::fs::read_to_string(path)
        .map_err(|e| ConfigFileError::Read(format!("failed to read {}: {e}", path.display())))?;
    let settings = flatten(&document)?;
    let mut applied = Applied::default();
    for (name, value) in &settings {
        if std::env::var_os(name).is_some() {
            applied.overridden += 1;
            continue;
        }
        // SAFETY: called once during startup, from `main` before any thread
        // is spawned and before anything reads the configuration.
        unsafe { std::env::set_var(name, value) };
        applied.set += 1;
    }
    Ok(applied)
}

/// Whether a path should be read as TOML rather than as a `.env` file.
pub fn is_toml_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_map_to_the_variable_that_spells_them() {
        let vars = flatten(
            r#"
            [server]
            server_port = 8085
            static_path = "/srv/enoiko/static"

            [auth]
            auth_methods = ["password", "oidc"]
            require_verified_email = true
            "#,
        )
        .unwrap();
        assert_eq!(vars["OXICLOUD_SERVER_PORT"], "8085");
        assert_eq!(vars["OXICLOUD_STATIC_PATH"], "/srv/enoiko/static");
        assert_eq!(vars["OXICLOUD_AUTH_METHODS"], "password,oidc");
        assert_eq!(vars["OXICLOUD_REQUIRE_VERIFIED_EMAIL"], "true");
    }

    /// A nested table is a grouping aid: the segments join back into the same
    /// variable the flat spelling would produce.
    #[test]
    fn nested_tables_join_into_the_variable_name() {
        let nested = flatten(
            r#"
            [auth.rate_limit]
            login_max = 10

            [storage.s3]
            bucket = "oxi"
            "#,
        )
        .unwrap();
        assert_eq!(nested["OXICLOUD_RATE_LIMIT_LOGIN_MAX"], "10");
        assert_eq!(nested["OXICLOUD_S3_BUCKET"], "oxi");

        let flat = flatten(
            r#"
            [auth]
            rate_limit_login_max = 10

            [storage]
            s3_bucket = "oxi"
            "#,
        )
        .unwrap();
        assert_eq!(nested, flat);
    }

    /// Multi-entry storage keeps the operator's own entry label, so those
    /// variables are built per entry rather than listed in KNOWN.
    #[test]
    fn storage_entries_carry_their_label() {
        let vars = flatten(
            r#"
            [storage.entries.local_main]
            backend = "local"
            root_dir = "/srv/enoiko/blobs"

            [storage.entries.s3_cold]
            backend = "s3"
            s3_bucket = "cold"
            "#,
        )
        .unwrap();
        assert_eq!(vars["OXICLOUD_STORAGE_local_main_BACKEND"], "local");
        assert_eq!(
            vars["OXICLOUD_STORAGE_local_main_ROOT_DIR"],
            "/srv/enoiko/blobs"
        );
        assert_eq!(vars["OXICLOUD_STORAGE_s3_cold_S3_BUCKET"], "cold");
        assert!(flatten("[storage.entries.a]\nnope = 1\n").is_err());
    }

    /// The point of a schema: a misspelt setting stops the boot instead of
    /// reverting to its default in silence.
    #[test]
    fn unknown_keys_are_rejected() {
        let err = flatten("[auth]\njwt_secrets = 'x'\n").unwrap_err();
        assert!(
            err.to_string().contains("OXICLOUD_JWT_SECRETS"),
            "unhelpful error: {err}"
        );
    }

    /// A real setting filed under the wrong section names the right one.
    #[test]
    fn misplaced_keys_name_their_section() {
        let err = flatten("[server]\njwt_secret = 'x'\n").unwrap_err();
        assert!(err.to_string().contains("[auth]"), "unhelpful error: {err}");
    }

    #[test]
    fn unknown_sections_and_loose_keys_are_rejected() {
        assert!(flatten("[nope]\nx = 1\n").is_err());
        assert!(flatten("server_port = 8085\n").is_err());
    }

    #[test]
    fn toml_paths_are_recognised_by_extension() {
        assert!(is_toml_path(Path::new("/etc/enoiko/config.TOML")));
        assert!(!is_toml_path(Path::new("/etc/enoiko/prod.env")));
    }

    /// Every section in [`SECTIONS`] owns at least one setting, and every
    /// entry in [`KNOWN`] belongs to a section that exists.
    #[test]
    fn sections_and_table_agree() {
        for (section, var) in KNOWN {
            assert!(
                SECTIONS.contains(section),
                "{var} sits in unknown section {section}"
            );
        }
        for section in SECTIONS {
            assert!(
                KNOWN.iter().any(|(s, _)| s == section),
                "section {section} owns nothing"
            );
        }
    }

    /// `X_FILE` is how an operator gives `X` as a file. A setting with such a
    /// name could not be told apart from that.
    #[test]
    fn no_setting_ends_in_file() {
        for name in KNOWN.iter().map(|(_, var)| var).chain(ENTRY_KEYS) {
            assert!(!name.ends_with("_FILE"), "{name} uses the reserved suffix");
        }
    }

    #[test]
    fn every_key_has_a_file_form() {
        let vars = flatten(
            "[auth]\njwt_secret_file = \"/run/jwt\"\n\
             [storage.entries.prod]\ns3_secret_key_file = \"/run/s3\"\n",
        )
        .expect("both are settings");
        assert_eq!(vars["OXICLOUD_JWT_SECRET_FILE"], "/run/jwt");
        assert_eq!(vars["OXICLOUD_STORAGE_prod_S3_SECRET_KEY_FILE"], "/run/s3");
        for bad in [
            "[auth]\nfoo_file = \"x\"\n",
            "[server]\njwt_secret_file = \"x\"\n",
            "[storage.entries.prod]\nfoo_file = \"x\"\n",
        ] {
            assert!(flatten(bad).is_err(), "{bad}");
        }
    }

    fn unknown(names: &[&str]) -> Vec<(String, Option<String>)> {
        unrecognised(names.iter().map(|name| name.to_string()), &[])
    }

    #[test]
    fn a_typo_is_reported_with_the_setting_it_resembles() {
        let hint = |name: &str, closest: Option<&str>| {
            assert_eq!(
                unknown(&[name]),
                [(name.to_string(), closest.map(str::to_string))]
            );
        };
        hint("OXICLOUD_SERVER_PROT", Some("OXICLOUD_SERVER_PORT"));
        hint("OXICLOUD_BASEURL", Some("OXICLOUD_BASE_URL"));
        hint("OXICLOUD_JWT_SECRT_FILE", Some("OXICLOUD_JWT_SECRET_FILE"));
        hint("OXICLOUD_NON_EXISTING_VARIABLE", None);
        hint("OXICLOUD_NON_EXISTING_VARIABLE_FILE", None);
        // Not the entry form: no entry name between the prefix and the key.
        hint("OXICLOUD_STORAGE_S3_BUCKET", None);
        hint("OXICLOUD_STORAGE_prod_S3_BUKET", None);
    }

    #[test]
    fn what_the_server_knows_is_not_reported() {
        let mut names: Vec<String> = KNOWN.iter().map(|(_, var)| var.to_string()).collect();
        names.extend(
            ENTRY_KEYS
                .iter()
                .map(|key| format!("OXICLOUD_STORAGE_s3_prod_{key}")),
        );
        names.extend(names.clone().iter().map(|name| format!("{name}_FILE")));
        names.extend(NOT_SETTINGS.iter().map(|name| name.to_string()));
        names.extend(["PATH", "DATABASE_URL", "ENOIKO_X", "MY_OXICLOUD_X"].map(String::from));
        assert_eq!(unrecognised(names.into_iter(), &["s3_prod"]), []);
    }

    /// A wrong label is worse than a wrong name: the entry works without the
    /// variable, for ENCRYPTION_KEY that means unencrypted.
    #[test]
    fn a_variable_of_an_undeclared_entry_is_reported() {
        let check = |entries: &[&str], name: &str, expected: Option<Option<&str>>| {
            let found = unrecognised([name.to_string()].into_iter(), entries);
            let expected: Vec<_> = expected
                .map(|closest| (name.to_string(), closest.map(str::to_string)))
                .into_iter()
                .collect();
            assert_eq!(found, expected, "{entries:?}");
        };
        let entries = &["s3", "s3_prod", "cold-1"];
        for read in [
            "OXICLOUD_STORAGE_s3_ENCRYPTION_KEY",
            "OXICLOUD_STORAGE_s3_S3_BUCKET",
            "OXICLOUD_STORAGE_s3_prod_ENCRYPTION_KEY",
            "OXICLOUD_STORAGE_s3_prod_ENCRYPTION_KEY_FILE",
            "OXICLOUD_STORAGE_cold-1_BACKEND",
            // Flat settings, no entry.
            "OXICLOUD_STORAGE_ENCRYPTION_KEY",
            "OXICLOUD_STORAGE_ENCRYPTION_KEY_FILE",
            "OXICLOUD_STORAGE_BACKEND",
        ] {
            check(entries, read, None);
        }
        for (name, closest) in [
            (
                "OXICLOUD_STORAGE_s3prod_ENCRYPTION_KEY",
                Some("OXICLOUD_STORAGE_s3_prod_ENCRYPTION_KEY"),
            ),
            (
                "OXICLOUD_STORAGE_s3prod_ENCRYPTION_KEY_FILE",
                Some("OXICLOUD_STORAGE_s3_prod_ENCRYPTION_KEY_FILE"),
            ),
            (
                "OXICLOUD_STORAGE_S3_PROD_S3_BUCKET",
                Some("OXICLOUD_STORAGE_s3_prod_S3_BUCKET"),
            ),
            // Part of a declared label, and longer than one.
            ("OXICLOUD_STORAGE_prod_BACKEND", None),
            ("OXICLOUD_STORAGE_s3_prod_old_BACKEND", None),
            ("OXICLOUD_STORAGE_s4_BACKEND", None),
            // Not the flat OXICLOUD_STORAGE_BACKEND: with a list it is refused.
            ("OXICLOUD_STORAGE_x_BACKEND", None),
        ] {
            check(entries, name, Some(closest));
        }
        // No list: nothing reads an entry.
        check(&[], "OXICLOUD_STORAGE_s3_prod_BACKEND", Some(None));
    }

    /// Every name in the files we ship or start the server with, also in
    /// comments. A name that ends in `_` is a group, as in `OXICLOUD_SMTP_*`.
    #[test]
    fn shipped_files_name_only_settings() {
        // env.md: a renamed setting, and the examples for unknown variables.
        const NAMED_AS_UNKNOWN: &[&str] = &[
            "OXICLOUD_RT_WS_KEEPALIVE_SECONDS",
            "OXICLOUD_SERVER_PROT",
            "OXICLOUD_PORT",
        ];
        for (file, at_least) in [
            ("example.env", 190),
            ("docs/config/env.md", 160),
            ("charts/enoiko/templates/configmap.yaml", 5),
            ("charts/enoiko/values.yaml", 3),
            ("tools/nix/module.nix", 20),
            ("tests/common/server.env", 40),
        ] {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(file);
            let text = std::fs::read_to_string(&path).expect("file is shipped");
            let names: std::collections::BTreeSet<String> = text
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .filter(|word| word.starts_with("OXICLOUD_") && !word.ends_with('_'))
                .filter(|word| !NAMED_AS_UNKNOWN.contains(word))
                .map(str::to_string)
                .collect();
            assert!(names.len() >= at_least, "{file}: only {}", names.len());
            let entries = [
                "local_main",
                "s3_prod",
                "s3_stub",
                "s3_blackhole",
                "azurite",
                "current",
                "new_disk",
            ];
            assert_eq!(unrecognised(names.into_iter(), &entries), [], "{file}");
        }
    }

    /// The shipped example is the first thing an operator copies, so it must
    /// satisfy the same schema the server enforces.
    ///
    /// It lives in `docs/public/` because that is the only directory VitePress
    /// serves at the site root — `docs/config/toml.md` links it as
    /// `/enoiko.example.toml`, and a `.toml` anywhere else under `docs/` is
    /// not copied into the built site at all. This test is also what keeps the
    /// file from going missing: it was deleted once, and nothing noticed until
    /// the suite was run.
    #[test]
    fn shipped_example_is_valid() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/public/enoiko.example.toml");
        let document = std::fs::read_to_string(&path).expect("example config is shipped");
        let vars = flatten(&document).expect("example config parses against the schema");
        assert_eq!(vars["OXICLOUD_SERVER_PORT"], "8086");
        assert_eq!(vars["OXICLOUD_STORAGE_local_main_BACKEND"], "local");
        // The entry was once shipped without the list, and had no effect.
        let entries = [vars.get("OXICLOUD_STORAGE_ENTRIES").map_or("", |v| v)];
        assert_eq!(unrecognised(vars.keys().cloned(), &entries), []);
    }

    /// The table is only useful while it covers what the code reads. Scan the
    /// tree for `var("OXICLOUD_…")` and fail on anything unlisted — a new knob
    /// must be reachable from a config file, not just from the shell. A direct
    /// `env::var` fails too: it ignores the `_FILE` form of the setting.
    #[test]
    fn known_table_covers_every_env_var() {
        fn scan(dir: &Path, found: &mut Vec<String>, direct: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).expect("readable source dir") {
                let path = entry.expect("readable entry").path();
                if path.is_dir() {
                    scan(&path, found, direct);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let body = std::fs::read_to_string(&path).expect("readable source file");
                    for (idx, _) in body
                        .match_indices("var(")
                        .chain(body.match_indices("var_os("))
                    {
                        // `set_var(` and `remove_var(` are not reads.
                        if body[..idx].ends_with('_') {
                            continue;
                        }
                        let rest = &body[idx..];
                        let Some(open) = rest.find('"') else { continue };
                        let Some(close) = rest[open + 1..].find('"') else {
                            continue;
                        };
                        let name = &rest[open + 1..open + 1 + close];
                        let plain = name
                            .chars()
                            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
                        if !name.starts_with("OXICLOUD_") || rest[..open].contains(';') {
                            continue;
                        }
                        if body[..idx].ends_with("env::")
                            && !NOT_SETTINGS.contains(&name)
                            && !name.contains('…')
                        {
                            direct.push(format!("{name} in {}", path.display()));
                        }
                        if plain {
                            found.push(name.to_string());
                        }
                    }
                }
            }
        }

        let (mut found, mut direct) = (Vec::new(), Vec::new());
        scan(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
            &mut direct,
        );
        assert!(direct.is_empty(), "read these with config::var: {direct:?}");
        found.sort();
        found.dedup();
        assert!(found.len() > 100, "the scan found suspiciously little");
        let missing: Vec<_> = found
            .iter()
            .filter(|name| !NOT_SETTINGS.contains(&name.as_str()))
            .filter(|name| !KNOWN.iter().any(|(_, var)| var == name))
            .collect();
        assert!(
            missing.is_empty(),
            "read from the environment but absent from KNOWN: {missing:?}"
        );
    }
}
