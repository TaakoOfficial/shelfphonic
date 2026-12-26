//! Numbers for Prometheus: how much the server does and how large it is. Nothing names a
//! person, a book or an address, and no label takes a value that a client chooses.

use crate::db;
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::{MatchedPath, Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};

use crate::App;
use crate::auth::secrets_match;
use crate::error::{ErrorCode, Result};
use crate::tap::{self, Seen};

const METHODS: [&str; 7] = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "other"];
const CLASSES: [&str; 5] = ["1xx", "2xx", "3xx", "4xx", "5xx"];
/// Upper bounds in seconds, with their length in microseconds.
const BUCKETS: [(&str, u64); 8] = [
    ("0.005", 5_000),
    ("0.025", 25_000),
    ("0.1", 100_000),
    ("0.25", 250_000),
    ("0.5", 500_000),
    ("1", 1_000_000),
    ("5", 5_000_000),
    ("30", 30_000_000),
];

#[derive(Default)]
pub struct Metrics {
    requests: [[AtomicU64; CLASSES.len()]; METHODS.len()],
    buckets: [AtomicU64; BUCKETS.len()],
    count: AtomicU64,
    micros: AtomicU64,
    /// Bytes of response bodies handed to the connection.
    pub sent: AtomicU64,
}

fn add(counter: &AtomicU64, by: u64) {
    counter.fetch_add(by, Ordering::Relaxed);
}

fn read(counter: &AtomicU64) -> u64 {
    counter.load(Ordering::Relaxed)
}

impl Metrics {
    /// Requests answered since startup: all, those refused with 4xx and those that failed
    /// with 5xx.
    pub fn totals(&self) -> (u64, u64, u64) {
        let class = |at: usize| self.requests.iter().map(|classes| read(&classes[at])).sum::<u64>();
        (read(&self.count), class(3), class(4))
    }

    fn observe(&self, method: &Method, status: StatusCode, took: Duration) {
        let method = METHODS.iter().position(|m| *m == method.as_str()).unwrap_or(METHODS.len() - 1);
        let class = usize::from(status.as_u16() / 100).clamp(1, CLASSES.len()) - 1;
        add(&self.requests[method][class], 1);
        let micros = u64::try_from(took.as_micros()).unwrap_or(u64::MAX);
        for (bucket, (_, bound)) in self.buckets.iter().zip(BUCKETS) {
            if micros <= bound {
                add(bucket, 1);
            }
        }
        add(&self.count, 1);
        add(&self.micros, micros);
    }
}

/// Counts every request the router answers, and what is sent in answer.
pub fn counted(app: Arc<App>, router: Router) -> Router {
    router.layer(from_fn_with_state(app, count))
}

async fn count(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    let (method, started) = (request.method().clone(), Instant::now());
    let route = request.extensions().get::<MatchedPath>().map(|path| path.as_str().to_owned());
    let response = next.run(request).await;
    let status = response.status();
    // A transfer limit counts what people of this server are sent. What anyone at all can ask
    // for (the web app, the sign-in page's name and logo, refusals) is left out, or a stranger
    // could use the month up.
    let counts = status.is_success()
        && route.as_deref().is_some_and(|r| {
            !(r.starts_with("/management/")
                || r.starts_with("/node/")
                || r.starts_with("/health/")
                || r == "/metrics"
                || r == "/api/v1/instance"
                || r == "/api/v1/instance/logo")
        });
    app.metrics.observe(&method, status, started.elapsed());
    let route = route.unwrap_or_else(|| "unknown address".into());
    // A token that has run out is renewed and the request repeated, which is not a failure.
    if status.as_u16() >= 400 && status != StatusCode::UNAUTHORIZED {
        let code = response.extensions().get::<ErrorCode>().map(|code| code.0);
        app.dashboard.failed(method.as_str(), &route, status.as_u16(), code);
    }
    tap::watch(response, move |seen| {
        match seen {
            Seen::Sent(bytes) => {
                add(&app.metrics.sent, bytes as u64);
                if counts {
                    app.instance.sent(bytes as u64);
                }
            }
            Seen::Broke => {
                app.dashboard.failed(method.as_str(), &route, status.as_u16(), Some("interrupted"));
            }
            Seen::Asking => {}
        }
        None
    })
}

/// Answers `/metrics`, if a token is set and the request carries it.
pub async fn scrape(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response> {
    let Some(token) = &app.config.metrics_token else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let given = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    if !given.is_some_and(|given| secrets_match(token, given)) {
        return Ok((StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer")]).into_response());
    }
    let body = render(&app).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response())
}

fn family(out: &mut String, name: &str, kind: &str, help: &str) {
    let _ = writeln!(out, "# HELP {name} {help}\n# TYPE {name} {kind}");
}

fn single(out: &mut String, name: &str, kind: &str, help: &str, value: impl std::fmt::Display) {
    family(out, name, kind, help);
    let _ = writeln!(out, "{name} {value}");
}

async fn render(app: &App) -> Result<String> {
    let mut out = String::new();
    let metrics = &app.metrics;

    family(&mut out, "shelfphonic_build_info", "gauge", "The version that is running.");
    let _ = writeln!(out, "shelfphonic_build_info{{version=\"{}\"}} 1", env!("CARGO_PKG_VERSION"));
    single(
        &mut out,
        "shelfphonic_start_time_seconds",
        "gauge",
        "When the server started, in seconds since 1970.",
        app.started_at / 1000,
    );

    single(
        &mut out,
        "shelfphonic_backup_interval_seconds",
        "gauge",
        "Seconds between scheduled database backups. Zero disables them.",
        u64::from(app.config.backup_interval_hours) * 3600,
    );
    single(
        &mut out,
        "shelfphonic_backup_last_success_timestamp_seconds",
        "gauge",
        "Start time of the latest verified scheduled snapshot, or zero if unknown.",
        app.backups.latest_ms.load(Ordering::Relaxed) / 1000,
    );
    single(
        &mut out,
        "shelfphonic_backup_copy_last_success_timestamp_seconds",
        "gauge",
        "Start time of the snapshot held by the latest encrypted copy, or zero if unknown.",
        app.backups.copied_ms.load(Ordering::Relaxed) / 1000,
    );
    single(
        &mut out,
        "shelfphonic_backup_upload_last_success_timestamp_seconds",
        "gauge",
        "Start time of the snapshot held by the latest copy in the backup bucket, or zero if unknown.",
        app.backups.uploaded_ms.load(Ordering::Relaxed) / 1000,
    );
    single(
        &mut out,
        "shelfphonic_backup_webdav_last_success_timestamp_seconds",
        "gauge",
        "Start time of the snapshot held by the latest copy in the WebDAV folder, or zero if unknown.",
        app.backups.webdav_ms.load(Ordering::Relaxed) / 1000,
    );
    single(
        &mut out,
        "shelfphonic_backup_failures_total",
        "counter",
        "Scheduled backup and retention failures since startup.",
        read(&app.backups.failures),
    );

    family(&mut out, "shelfphonic_http_requests_total", "counter", "Requests answered.");
    for (method, classes) in METHODS.iter().zip(&metrics.requests) {
        for (class, count) in CLASSES.iter().zip(classes) {
            if read(count) > 0 {
                let _ = writeln!(
                    out,
                    "shelfphonic_http_requests_total{{method=\"{method}\",status=\"{class}\"}} {}",
                    read(count)
                );
            }
        }
    }
    let name = "shelfphonic_http_request_duration_seconds";
    family(&mut out, name, "histogram", "Time until the answer started.");
    // Read first: each request is added to its buckets before the count.
    let count = read(&metrics.count);
    for ((bound, _), bucket) in BUCKETS.iter().zip(&metrics.buckets) {
        let _ = writeln!(out, "{name}_bucket{{le=\"{bound}\"}} {}", read(bucket).min(count));
    }
    let _ = writeln!(out, "{name}_bucket{{le=\"+Inf\"}} {count}");
    let _ = writeln!(out, "{name}_sum {}", read(&metrics.micros) as f64 / 1e6);
    let _ = writeln!(out, "{name}_count {count}");

    single(
        &mut out,
        "shelfphonic_http_response_bytes_total",
        "counter",
        "Bytes of response bodies sent, without headers.",
        read(&metrics.sent),
    );

    let (succeeded, refused) = app.auth.sign_in_counts();
    family(&mut out, "shelfphonic_sign_ins_total", "counter", "Attempts to sign in.");
    let _ = writeln!(out, "shelfphonic_sign_ins_total{{result=\"succeeded\"}} {succeeded}");
    let _ = writeln!(out, "shelfphonic_sign_ins_total{{result=\"refused\"}} {refused}");

    let (accounts, libraries, books, offline, sessions): (i64, i64, i64, i64, i64) = db::query_as(
        "SELECT (SELECT COUNT(*) FROM users), (SELECT COUNT(*) FROM libraries),
                (SELECT COUNT(*) FROM works),
                (SELECT COUNT(*) FROM storage_locations WHERE status = 'offline'),
                (SELECT COUNT(*) FROM sessions WHERE revoked_at IS NULL AND expires_at > ?)",
    )
    .bind(crate::db::now_ms())
    .fetch_one(&app.db.read)
    .await?;
    for (name, help, value) in [
        ("shelfphonic_accounts", "Accounts on the server.", accounts),
        ("shelfphonic_sessions", "Sign-ins that have not ended.", sessions),
        ("shelfphonic_libraries", "Libraries.", libraries),
        ("shelfphonic_books", "Books in all libraries.", books),
        ("shelfphonic_storage_offline", "Library folders that can't be reached.", offline),
    ] {
        single(&mut out, name, "gauge", help, value);
    }

    let waiting: Vec<(String, i64)> =
        db::query_as("SELECT state, COUNT(*) FROM jobs GROUP BY state").fetch_all(&app.db.read).await?;
    family(&mut out, "shelfphonic_scans", "gauge", "Unfinished scans.");
    for state in ["queued", "running", "paused"] {
        let count = waiting.iter().find(|(s, _)| s == state).map_or(0, |(_, n)| *n);
        let _ = writeln!(out, "shelfphonic_scans{{state=\"{state}\"}} {count}");
    }

    single(
        &mut out,
        "shelfphonic_conversions",
        "gauge",
        "Audio conversions running.",
        app.config.max_transcodes.saturating_sub(app.transcodes.available_permits()),
    );
    single(
        &mut out,
        "shelfphonic_conversions_limit",
        "gauge",
        "Audio conversions allowed at once.",
        app.config.max_transcodes,
    );
    // Nothing unless there are nodes. Their names are the administrator's, not a client's.
    let nodes = app.nodes.status();
    if !nodes.is_empty() {
        type Value = fn(&crate::nodes::NodeStatus) -> u64;
        let families: [(&str, &str, &str, Value); 3] = [
            ("shelfphonic_node_up", "gauge", "Whether a streaming node checked in lately.", |n| {
                u64::from(n.healthy)
            }),
            ("shelfphonic_node_transfers", "gauge", "What a streaming node is sending.", |n| {
                n.transfers as u64
            }),
            ("shelfphonic_node_sent_bytes_total", "counter", "Bytes a streaming node has sent.", |n| {
                n.sent_bytes
            }),
        ];
        for (name, kind, help, value) in families {
            family(&mut out, name, kind, help);
            for node in &nodes {
                let _ = writeln!(out, "{name}{{node=\"{}\"}} {}", node.name, value(node));
            }
        }
    }
    single(
        &mut out,
        "shelfphonic_database_bytes",
        "gauge",
        "Size of the database.",
        app.db.size(&app.config.database_path()).await.map_err(crate::error::AppError::internal)?,
    );
    Ok(out)
}
