use axum::response::IntoResponse;
use std::{
    collections::HashMap,
    fmt::Write as _,
    fs,
    io::Write as _,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Form, Path, State},
    http::{
        header::{self, HeaderName, HeaderValue},
        HeaderMap, Response, StatusCode,
    },
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use getrandom::fill as fill_random;
use rust_embed::RustEmbed;
use serde::{Deserialize, Serialize};
use sha2::Digest;
use tokio::{net::TcpListener, sync::Notify};
use uuid::Uuid;

use crate::{
    config::UtilityTokens,
    delivery::{AnswerState, AnswerStates},
    error::{PresentError, Result},
    limits,
    platform::is_link_like,
    render::{render_document, render_retired, render_unsupported, RenderIdentity, RenderOptions},
    state::{
        create_private_dir_all, write_json_atomic, ElementSelector, EntitySelector,
        FeedbackEnvelope, FeedbackExcerpt, FeedbackKind, FeedbackNote, FeedbackVerdict,
        RegionSelector, RevisionContent, SessionStatus, SessionStore, TextSelector,
    },
};

#[derive(RustEmbed)]
#[folder = "assets/"]
pub(crate) struct EmbeddedAssets;

/// Names a process whose exit ends the service: a test harness that starts a
/// presentation sets it to its own process id, so the service closes the
/// session and exits once that process is gone, even when the process was
/// killed before it could close the session. Unset, the service keeps running
/// until close or idle expiry. The service takes a kernel handle on the owner
/// when it starts, so it sees the exit before anything reaps the owner, and a
/// later process that reuses the number cannot keep it alive. Only Linux and
/// macOS follow the owner; elsewhere the variable is checked and then ignored.
pub const OWNER_PID_ENV: &str = "CF_PRESENT_OWNER_PID";

const BOOTSTRAP_HANDOFF: &str = "<!doctype html><meta charset=\"utf-8\"><meta name=\"referrer\" content=\"no-referrer\"><title>Opening presentation</title><script>location.replace('/app/')</script>";
const BOOTSTRAP_HANDOFF_CSP: &str = "default-src 'none'; script-src 'sha256-4MyoobivIq6Xw46Dc5S5dlGeU1Me98yo/zmVu3ed3zg='; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct AssetManifest {
    pub(crate) schema_version: u32,
    service: ServiceManifest,
    pub(crate) export: ExportManifest,
}

#[derive(Debug, Clone, Deserialize)]
struct ServiceManifest {
    entrypoints: HashMap<String, String>,
    assets: Vec<ServiceAsset>,
    inline: HashMap<String, InlineAsset>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ExportManifest {
    #[serde(rename = "present.export")]
    pub(crate) renderer: ExportAsset,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ExportAsset {
    pub(crate) stored_path: String,
    pub(crate) media_type: String,
    pub(crate) content_encoding: String,
    pub(crate) raw_bytes: u64,
    pub(crate) encoded_bytes: u64,
    pub(crate) sha256: String,
}

#[derive(Debug, Clone, Deserialize)]
struct ServiceAsset {
    request_path: String,
    stored_path: String,
    media_type: String,
    content_encoding: String,
    encoded_bytes: u64,
    sha256: String,
    etag: String,
}

#[derive(Debug, Clone, Deserialize)]
struct InlineAsset {
    source: String,
    csp_sha256: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadyRecord {
    pub schema_version: u32,
    pub session_id: Uuid,
    pub port: u16,
    pub instance_id: Uuid,
    pub bootstrap_path: PathBuf,
    pub recovery_capability: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HealthRecord {
    pub schema_version: u32,
    pub session_id: Uuid,
    pub instance_id: Uuid,
}

#[derive(Clone)]
struct AppState {
    store: SessionStore,
    session_id: Uuid,
    instance_id: Uuid,
    authority: String,
    bootstrap: Arc<Mutex<BootstrapState>>,
    recovery_capability: Arc<String>,
    cookie_name: Arc<String>,
    cookie_value: Arc<String>,
    bootstrap_path: Arc<PathBuf>,
    last_activity: Arc<AtomicU64>,
    windows: Arc<WindowPresence>,
    shutdown: Arc<Notify>,
    assets: Arc<AssetManifest>,
    tokens: Arc<Option<UtilityTokens>>,
}

/// Whether a review window is open, read from the long polls in flight: each
/// open page keeps one poll waiting, so none in flight for the grace period
/// means every window has closed.
#[derive(Default)]
struct WindowPresence {
    /// Polls in flight now.
    polls: AtomicUsize,
    /// Set by the first poll after a browser opens; the grace runs only once
    /// a page has been seen, so a slow first load is never taken for a close.
    seen: AtomicBool,
    /// When the last poll in flight ended.
    last_seen: AtomicU64,
}

impl WindowPresence {
    fn enter(self: &Arc<Self>) -> WindowPoll {
        self.polls.fetch_add(1, Ordering::AcqRel);
        self.seen.store(true, Ordering::Release);
        self.last_seen.store(now_unix(), Ordering::Release);
        WindowPoll(Arc::clone(self))
    }

    /// True when a page was seen and none has polled for the grace period.
    fn all_closed_for(&self, now: u64, grace: u64) -> bool {
        self.seen.load(Ordering::Acquire)
            && self.polls.load(Ordering::Acquire) == 0
            && now.saturating_sub(self.last_seen.load(Ordering::Acquire)) >= grace
    }

    /// A window is on its way (a bootstrap or rebootstrap): restart the grace
    /// so the browser is not quit before the new page's first poll.
    fn touch(&self) {
        self.last_seen.store(now_unix(), Ordering::Release);
    }

    /// Forget the pages of a browser that quit, so the next one's first load
    /// starts a new grace.
    fn reset(&self) {
        self.seen.store(false, Ordering::Release);
    }
}

/// One poll in flight; dropping it, when the poll answers or its page goes
/// away, records when the page was last seen.
struct WindowPoll(Arc<WindowPresence>);

impl Drop for WindowPoll {
    fn drop(&mut self) {
        self.0.last_seen.store(now_unix(), Ordering::Release);
        self.0.polls.fetch_sub(1, Ordering::AcqRel);
    }
}

struct BootstrapState {
    capability: String,
    used: bool,
    issued_at: u64,
}

#[derive(Debug, Deserialize)]
struct BootstrapForm {
    capability: String,
}

#[derive(Debug, Deserialize)]
struct RebootstrapForm {
    recovery_capability: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PollRequest {
    #[serde(default)]
    cursor: Option<String>,
}

#[derive(Debug, Serialize)]
struct SessionEvent {
    cursor: String,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    /// For `answer_state`: each answer whose state changed, with its state
    /// now (stored and pending, delivered, acknowledged).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    answers: Vec<AnswerState>,
    /// For `session_closed`: each form's answer as a reload shows it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    forms: Vec<crate::delivery::FormAnswerState>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewRequest {
    /// The window that sends; one that does not write the review is refused.
    #[serde(default)]
    writer: Option<Uuid>,
    event_id: String,
    session_id: String,
    revision: u64,
    verdict: FeedbackVerdict,
    #[serde(default)]
    instruction: Option<String>,
    #[serde(default)]
    notes: Vec<ReviewNote>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewNote {
    client_id: String,
    block_id: String,
    block_label: String,
    kind: FeedbackKind,
    body: String,
    #[serde(default)]
    selector: Option<TextSelector>,
    #[serde(default)]
    element_selector: Option<ElementSelector>,
    #[serde(default)]
    region_selector: Option<RegionSelector>,
    #[serde(default)]
    entity_selector: Option<EntitySelector>,
    #[serde(default)]
    excerpt: Option<FeedbackExcerpt>,
}

#[derive(Debug, Serialize)]
struct ReviewResponse {
    event_id: Uuid,
    state: &'static str,
    /// When storing the review took its saved draft, the draft's new version,
    /// so the page's next save starts from it instead of hitting 409 Conflict.
    #[serde(skip_serializing_if = "Option::is_none")]
    draft_version: Option<u64>,
}

/// Run one session-scoped service until close or idle expiry.
pub async fn serve_session(project: PathBuf, session_id: Uuid) -> Result<()> {
    let owner = owner_lifeline()?;
    let store = SessionStore::discover(&project)?;
    let _service_lease = store.acquire_service_lease(session_id)?;
    let session = store.load(session_id)?;
    if session.status != SessionStatus::Active {
        return Err(PresentError::SessionClosed(session_id.to_string()));
    }
    let assets = Arc::new(load_manifest()?);
    let tokens = Arc::new(store.utility_tokens()?);
    let (bootstrap_path, ready_path) = prepare_runtime_paths(&store, session_id)?;
    let _runtime_cleanup = RuntimeCleanup::new(
        store.clone(),
        session_id,
        bootstrap_path.clone(),
        ready_path.clone(),
    );

    let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
        .await
        .map_err(|error| PresentError::ServiceUnavailable(error.to_string()))?;
    let port = listener
        .local_addr()
        .map_err(|error| PresentError::ServiceUnavailable(error.to_string()))?
        .port();
    let authority = format!("127.0.0.1:{port}");
    let instance_id = Uuid::new_v4();
    let capability = random_hex(32)?;
    let recovery_capability = random_hex(32)?;
    let cookie_value = random_hex(32)?;
    let cookie_name = format!("cf_present_{}", session_id.simple());
    let bootstrap_html = render_bootstrap(&authority, &capability);
    {
        let bootstrap_bytes = u64::try_from(bootstrap_html.len())
            .map_err(|_| PresentError::ServiceUnavailable("bootstrap size overflow".to_string()))?;
        let _runtime_lease = store.prepare_runtime_control_mutation(session_id, bootstrap_bytes)?;
        write_bootstrap(&bootstrap_path, &bootstrap_html)?;
    }
    store.set_service(session_id, port, std::process::id(), instance_id)?;
    let _service_registration = ServiceRegistration::new(store.clone(), session_id, instance_id);
    let ready = ReadyRecord {
        schema_version: 1,
        session_id,
        port,
        instance_id,
        bootstrap_path: bootstrap_path.clone(),
        recovery_capability: recovery_capability.clone(),
    };
    write_ready_record(&store, session_id, &ready_path, &ready)?;

    let now = now_unix();
    let state = AppState {
        store,
        session_id,
        instance_id,
        authority,
        bootstrap: Arc::new(Mutex::new(BootstrapState {
            capability,
            used: false,
            issued_at: now,
        })),
        recovery_capability: Arc::new(recovery_capability),
        cookie_name: Arc::new(cookie_name),
        cookie_value: Arc::new(cookie_value),
        bootstrap_path: Arc::new(bootstrap_path.clone()),
        last_activity: Arc::new(AtomicU64::new(now)),
        windows: Arc::new(WindowPresence::default()),
        shutdown: Arc::new(Notify::new()),
        assets,
        tokens,
    };

    let monitor_state = state.clone();
    let monitor = tokio::spawn(async move { monitor_session(monitor_state, owner).await });
    let shutdown = state.shutdown.clone();
    let serve_result = axum::serve(listener, session_routes(state))
        .with_graceful_shutdown(async move { shutdown.notified().await })
        .await
        .map_err(|error| PresentError::ServiceUnavailable(error.to_string()));
    monitor.abort();
    serve_result
}

fn session_routes(state: AppState) -> Router {
    Router::new()
        .route("/bootstrap", post(bootstrap))
        .route("/_cf-present/rebootstrap/{instance_id}", post(rebootstrap))
        .route("/_cf-present/health/{instance_id}", get(health))
        .route("/app/", get(application))
        .route("/app/assets/{*path}", get(asset))
        .route("/app/api/reviews", post(submit_review))
        .route("/app/api/stages/measure", post(submit_stage_measurement))
        .route("/app/api/answers", post(submit_answer))
        .route("/app/api/threads/list", post(list_threads))
        .route("/app/api/threads/reopen", post(reopen_thread))
        .route("/app/api/notes/tombstone", post(tombstone_note))
        .route("/app/api/events/poll", post(poll_events))
        .route("/app/api/session/end", post(end_session))
        .route("/app/api/draft/load", post(load_draft))
        .route("/app/api/draft/claim", post(claim_draft))
        .route("/app/api/draft/writer", post(draft_writer))
        .route("/app/api/draft/release", post(release_draft))
        .route(
            "/app/api/draft/save",
            post(save_draft).layer(DefaultBodyLimit::max(
                crate::draft::MAX_DRAFT_BYTES + limits::MAX_ANSWER_REQUEST_BYTES,
            )),
        )
        .fallback(not_found)
        .layer(DefaultBodyLimit::max(limits::MAX_FEEDBACK_BYTES))
        .with_state(state)
}

fn prepare_runtime_paths(store: &SessionStore, session_id: Uuid) -> Result<(PathBuf, PathBuf)> {
    let runtime_dir = store.runtime_dir(session_id)?;
    let profile_dir = runtime_dir.join("browser-profile");
    create_private_dir_all(&profile_dir)?;
    let control_dir = runtime_dir.join("control");
    create_private_dir_all(&control_dir)?;
    let bootstrap_path = control_dir.join("bootstrap.html");
    let ready_path = control_dir.join("ready.json");
    let _runtime_lease = store.prepare_runtime_control_mutation(session_id, 0)?;
    remove_if_regular(&bootstrap_path)?;
    remove_if_regular(&ready_path)?;
    Ok((bootstrap_path, ready_path))
}

fn write_ready_record(
    store: &SessionStore,
    session_id: Uuid,
    ready_path: &std::path::Path,
    ready: &ReadyRecord,
) -> Result<()> {
    let bytes = u64::try_from(serde_json::to_vec_pretty(ready)?.len() + 1)
        .map_err(|_| PresentError::ServiceUnavailable("ready record size overflow".to_string()))?;
    let _runtime_lease = store.prepare_runtime_control_mutation(session_id, bytes)?;
    write_json_atomic(ready_path, ready)
}

async fn health(
    State(state): State<AppState>,
    Path(instance_id): Path<String>,
    headers: HeaderMap,
) -> Response<Body> {
    if let Err(response) = require_host(&state, &headers) {
        return response;
    }
    if Uuid::parse_str(&instance_id).ok() != Some(state.instance_id) {
        return plain(StatusCode::NOT_FOUND, "service instance not found");
    }
    let body = match serde_json::to_vec(&HealthRecord {
        schema_version: 1,
        session_id: state.session_id,
        instance_id: state.instance_id,
    }) {
        Ok(body) => body,
        Err(error) => return plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    };
    response_with_headers(
        StatusCode::OK,
        Body::from(body),
        &[
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
    )
}

async fn bootstrap(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<BootstrapForm>,
) -> Response<Body> {
    if let Err(response) = require_host(&state, &headers) {
        return response;
    }
    let origin = headers.get(header::ORIGIN);
    if origin.is_some_and(|value| value.as_bytes() != b"null") {
        return plain(StatusCode::FORBIDDEN, "bootstrap Origin is not allowed");
    }
    let Ok(mut bootstrap_state) = state.bootstrap.lock() else {
        return plain(
            StatusCode::INTERNAL_SERVER_ERROR,
            "bootstrap state is unavailable",
        );
    };
    if now_unix().saturating_sub(bootstrap_state.issued_at) > limits::BOOTSTRAP_TTL_SECONDS {
        drop(bootstrap_state);
        expire_unbootstrapped_session(&state);
        return plain(
            StatusCode::GONE,
            "bootstrap expired; reopen the presentation",
        );
    }
    if bootstrap_state.used
        || !constant_time_equal(
            form.capability.as_bytes(),
            bootstrap_state.capability.as_bytes(),
        )
    {
        return plain(
            StatusCode::UNAUTHORIZED,
            "invalid or consumed bootstrap capability",
        );
    }
    bootstrap_state.used = true;
    drop(bootstrap_state);
    state.windows.touch();
    let _ = remove_runtime_control(&state.store, state.session_id, &state.bootstrap_path);
    state.last_activity.store(now_unix(), Ordering::Release);
    let cookie = format!(
        "{}={}; Path=/app; HttpOnly; SameSite=Strict",
        state.cookie_name, state.cookie_value
    );
    // A cross-site `file:` form submission cannot carry a SameSite=Strict
    // cookie through an HTTP redirect chain. Finish the POST at the loopback
    // origin, set the cookie, then replace from that same-origin document.
    // The bootstrap response contains no capability or session value.
    response_with_headers(
        StatusCode::OK,
        Body::from(BOOTSTRAP_HANDOFF),
        &[
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::SET_COOKIE, &cookie),
            (header::CACHE_CONTROL, "no-store"),
            (header::CONTENT_SECURITY_POLICY, BOOTSTRAP_HANDOFF_CSP),
            (header::REFERRER_POLICY, "no-referrer"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
    )
}

async fn rebootstrap(
    State(state): State<AppState>,
    Path(instance_id): Path<String>,
    headers: HeaderMap,
    Form(form): Form<RebootstrapForm>,
) -> Response<Body> {
    if let Err(response) = require_host(&state, &headers) {
        return response;
    }
    if Uuid::parse_str(&instance_id).ok() != Some(state.instance_id)
        || !constant_time_equal(
            form.recovery_capability.as_bytes(),
            state.recovery_capability.as_bytes(),
        )
    {
        return plain(StatusCode::UNAUTHORIZED, "invalid recovery capability");
    }
    let Ok(capability) = random_hex(32) else {
        return plain(
            StatusCode::INTERNAL_SERVER_ERROR,
            "bootstrap rotation failed",
        );
    };
    let bootstrap_html = render_bootstrap(&state.authority, &capability);
    let bootstrap_bytes = u64::try_from(bootstrap_html.len()).map_err(|_| ());
    let rotated = bootstrap_bytes
        .map_err(|()| PresentError::ServiceUnavailable("bootstrap size overflow".to_string()))
        .and_then(|bytes| {
            state
                .store
                .prepare_runtime_control_mutation(state.session_id, bytes)
        })
        .and_then(|_lease| {
            remove_if_regular(&state.bootstrap_path)?;
            write_bootstrap(&state.bootstrap_path, &bootstrap_html)
        });
    if rotated.is_err() {
        return plain(
            StatusCode::INTERNAL_SERVER_ERROR,
            "bootstrap rotation failed",
        );
    }
    let Ok(mut bootstrap) = state.bootstrap.lock() else {
        return plain(
            StatusCode::INTERNAL_SERVER_ERROR,
            "bootstrap state is unavailable",
        );
    };
    *bootstrap = BootstrapState {
        capability,
        used: false,
        issued_at: now_unix(),
    };
    drop(bootstrap);
    state.windows.touch();
    Response::builder()
        .status(StatusCode::NO_CONTENT)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::empty())
        .expect("static recovery response is valid")
}

async fn application(State(state): State<AppState>, headers: HeaderMap) -> Response<Body> {
    if let Err(response) = require_application_request(&state, &headers, false) {
        return response;
    }
    state.last_activity.store(now_unix(), Ordering::Release);
    let revision = match state.store.current_revision(state.session_id) {
        Ok(revision) => revision,
        Err(error) => return plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    };
    let event_sequence = match state.store.latest_event_sequence(state.session_id) {
        Ok(sequence) => sequence,
        Err(error) => return plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    };
    let response_sequence = match state.store.latest_response_sequence(state.session_id) {
        Ok(sequence) => sequence,
        Err(error) => return plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    };
    // Read after the cursor: a state change between the two reads is then
    // both shown and reported again by the poll, never missed.
    let answers = match state.store.form_answers(state.session_id) {
        Ok(answers) => answers,
        Err(error) => return plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    };
    let manifest = &state.assets.service;
    let style = manifest
        .entrypoints
        .get("present.style")
        .map(String::as_str);
    let script = manifest.entrypoints.get("present.app").map(String::as_str);
    let prepaint = manifest.inline.get("present.prepaint");
    let utility_style = state.tokens.as_ref().as_ref().map(UtilityTokens::css);
    let identity_src = state
        .tokens
        .as_ref()
        .as_ref()
        .and_then(UtilityTokens::identity_data_url);
    let identity = state.tokens.as_ref().as_ref().and_then(|tokens| {
        Some(RenderIdentity {
            src: identity_src.as_deref()?,
            alt: &tokens.identity.as_ref()?.alt,
        })
    });
    let feedback = match state.store.feedback_snapshot(state.session_id) {
        Ok(feedback) => feedback,
        Err(error) => return plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    };
    let body = match revision.content {
        RevisionContent::Supported { document } => {
            let mut rendered = render_document(
                &document,
                &RenderOptions {
                    session_id: &state.session_id.to_string(),
                    revision: revision.revision,
                    event_sequence,
                    response_sequence,
                    answers: Some(&answers),
                    script_path: script,
                    style_path: style,
                    prepaint_source: prepaint.map(|asset| asset.source.as_str()),
                    utility_style: utility_style.as_deref(),
                    identity,
                    feedback: Some(&feedback),
                    read_only_warning: None,
                    interactive: true,
                    retired: None,
                },
            );
            match crate::export::measurement_template(
                &document,
                revision.revision,
                utility_style.as_deref().unwrap_or_default(),
            ) {
                Ok(template) => {
                    rendered = rendered.replacen("</body>", &format!("{template}</body>"), 1);
                }
                Err(error) => return plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
            }
            rendered
        }
        RevisionContent::Unsupported {
            schema_version,
            raw,
        } => render_unsupported(&raw, schema_version),
        RevisionContent::Retired {
            document, readable, ..
        } => render_retired(&document, &readable, revision.revision),
    };
    let prepaint_hash = prepaint
        .map(|asset| format!("'{}'", asset.csp_sha256))
        .unwrap_or_default();
    // Two things still need the inline style allowance: the project utility
    // token style element, and the interactive `html` block, which is inlined
    // with its scoped style elements and validated style attributes. The
    // document renderer drops raw HTML and scopes those styles to their block.
    // Split directives keep scripts strict while allowing only local/inline CSS.
    let csp = format!(
        "default-src 'none'; script-src 'self' {prepaint_hash}; style-src 'self'; style-src-elem 'self' 'unsafe-inline'; style-src-attr 'unsafe-inline'; font-src data:; img-src data: blob:; media-src data:; connect-src 'self'; frame-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    );
    secure_html(StatusCode::OK, body, &csp)
}

fn csp_source_hash(source: &str) -> String {
    format!(
        "sha256-{}",
        STANDARD.encode(sha2::Sha256::digest(source.as_bytes()))
    )
}

async fn asset(
    State(state): State<AppState>,
    Path(path): Path<String>,
    headers: HeaderMap,
) -> Response<Body> {
    if let Err(response) = require_application_request(&state, &headers, false) {
        return response;
    }
    let Some(encoding) = service_encoding(&headers) else {
        return plain(
            StatusCode::NOT_ACCEPTABLE,
            "This browser route is not qualified because it does not advertise Brotli or gzip. Close it and run `codeflow present show <session-id> --no-launch` with a qualified browser.",
        );
    };
    let request_path = format!("/app/assets/{path}");
    let Some(asset) = state
        .assets
        .service
        .assets
        .iter()
        .find(|asset| asset.request_path == request_path && asset.content_encoding == encoding)
    else {
        return plain(StatusCode::NOT_FOUND, "asset not found");
    };
    let Some(bytes) = EmbeddedAssets::get(&asset.stored_path) else {
        return plain(
            StatusCode::INTERNAL_SERVER_ERROR,
            "embedded asset is missing",
        );
    };
    if u64::try_from(bytes.data.len()).ok() != Some(asset.encoded_bytes) {
        return plain(
            StatusCode::INTERNAL_SERVER_ERROR,
            "embedded asset size does not match its manifest",
        );
    }
    response_with_headers(
        StatusCode::OK,
        Body::from(bytes.data.into_owned()),
        &[
            (header::CONTENT_TYPE, &asset.media_type),
            (header::CONTENT_ENCODING, encoding),
            (header::VARY, "Accept-Encoding"),
            (header::CACHE_CONTROL, "public,max-age=31536000,immutable"),
            (header::ETAG, &asset.etag),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
    )
}

async fn submit_stage_measurement(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Body,
) -> Response<Body> {
    if let Err(response) = require_application_request(&state, &headers, true) {
        return response;
    }
    let Ok(bytes) = axum::body::to_bytes(body, 4096).await else {
        return plain(
            StatusCode::BAD_REQUEST,
            "stage measurement exceeds the request bound",
        );
    };
    let Ok(report) = serde_json::from_slice::<crate::stage_measurements::StageMeasurement>(&bytes)
    else {
        return plain(StatusCode::BAD_REQUEST, "invalid stage measurement");
    };
    match state
        .store
        .record_stage_measurement(state.session_id, report)
    {
        Ok(outcome) => response_with_headers(
            StatusCode::OK,
            Body::from(serde_json::json!({ "status": outcome }).to_string()),
            &[
                (header::CONTENT_TYPE, "application/json"),
                (header::CACHE_CONTROL, "no-store"),
            ],
        ),
        Err(PresentError::InvalidRequest(message)) => plain(StatusCode::BAD_REQUEST, &message),
        Err(error) => plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    }
}

async fn submit_review(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ReviewRequest>,
) -> Response<Body> {
    if let Err(response) = require_application_request(&state, &headers, true) {
        return response;
    }
    let Ok(session_id) = Uuid::parse_str(&request.session_id) else {
        return plain(StatusCode::BAD_REQUEST, "review session id is invalid");
    };
    // A page sends from the window it names; while one window writes, a
    // review from any other window, or from none, is refused.
    let request_writer = request.writer;
    let mut notes = Vec::with_capacity(request.notes.len());
    for note in request.notes {
        let Ok(id) = Uuid::parse_str(&note.client_id) else {
            return plain(StatusCode::BAD_REQUEST, "review note id is invalid");
        };
        notes.push(FeedbackNote {
            id,
            block_id: note.block_id,
            block_label: note.block_label,
            kind: note.kind,
            body: note.body,
            selector: note.selector,
            element_selector: note.element_selector,
            region_selector: note.region_selector,
            entity_selector: note.entity_selector,
            excerpt: note.excerpt,
        });
    }
    let Ok(event_id) = Uuid::parse_str(&request.event_id) else {
        return plain(StatusCode::BAD_REQUEST, "review event id is invalid");
    };
    let envelope = FeedbackEnvelope {
        event_id,
        session_id,
        revision: request.revision,
        actor: "operator".to_string(),
        verdict: request.verdict,
        instruction: request.instruction,
        notes,
        created_at_unix: 0,
    };
    match state
        .store
        .append_feedback_from(envelope, crate::draft::Caller::Window(request_writer))
    {
        Ok(outcome) => {
            state.last_activity.store(now_unix(), Ordering::Release);
            let body = serde_json::to_vec(&ReviewResponse {
                event_id,
                state: if outcome.created {
                    "received"
                } else {
                    "duplicate"
                },
                draft_version: outcome.draft_version,
            })
            .unwrap_or_else(|_| b"{}".to_vec());
            response_with_headers(
                if outcome.created {
                    StatusCode::CREATED
                } else {
                    StatusCode::OK
                },
                Body::from(body),
                &[
                    (header::CONTENT_TYPE, "application/json"),
                    (header::CACHE_CONTROL, "no-store"),
                ],
            )
        }
        Err(PresentError::SessionClosed(_)) => typed_error(
            StatusCode::GONE,
            "session_closed",
            "session is closed",
            &serde_json::Value::Null,
        ),
        Err(PresentError::OtherWindow) => other_window(),
        Err(PresentError::Review {
            code,
            message,
            details,
        }) => typed_error(review_status(code), code, &message, &details),
        // No room to acknowledge the review later: it is not stored, and
        // sending it again with the same event id is safe.
        Err(PresentError::ServiceUnavailable(reason)) => typed_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            &format!("the review store is out of capacity: {reason}; the review was not stored, and sending it again is safe"),
            &serde_json::json!({}),
        ),
        Err(error) => plain(StatusCode::BAD_REQUEST, &error.to_string()),
    }
}

/// `POST /app/api/answers` (SPC-014 B6, I3, I4): the page's answer to a
/// form or v2 decision. The body is read raw, so the 64 KiB bound answers
/// with the typed `answer_too_large` before any field is looked at, and the
/// payload digest is taken over the bytes as received.
async fn submit_answer(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Body,
) -> Response<Body> {
    if let Err(response) = require_application_request(&state, &headers, true) {
        return response;
    }
    // Read one byte past the bound at most: the store refuses a body of
    // that length with the same typed error, and a longer one stops here.
    let Ok(bytes) = axum::body::to_bytes(body, limits::MAX_ANSWER_REQUEST_BYTES + 1).await else {
        return answer_too_large();
    };
    match state.store.submit_answer(state.session_id, &bytes) {
        Ok(receipt) => {
            state.last_activity.store(now_unix(), Ordering::Release);
            let body = serde_json::to_vec(&receipt).unwrap_or_else(|_| b"{}".to_vec());
            response_with_headers(
                StatusCode::OK,
                Body::from(body),
                &[
                    (header::CONTENT_TYPE, "application/json"),
                    (header::CACHE_CONTROL, "no-store"),
                    (HeaderName::from_static("x-content-type-options"), "nosniff"),
                ],
            )
        }
        Err(PresentError::SessionClosed(_)) => typed_error(
            StatusCode::GONE,
            "session_closed",
            "session is closed",
            &serde_json::json!({}),
        ),
        Err(PresentError::Review {
            code,
            message,
            details,
        }) => typed_error(review_status(code), code, &message, &details),
        // The store could not take the answer: no receipt was given. The
        // page keeps the draft and offers the same request again, which
        // appends the answer once or returns the receipt of a line that did
        // reach the store.
        Err(
            error @ (PresentError::Io { .. }
            | PresentError::ServiceUnavailable(_)
            | PresentError::CorruptState(_)
            | PresentError::UnsafePath(_)),
        ) => typed_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            &store_unavailable_message(&error),
            &serde_json::json!({}),
        ),
        Err(error) => plain(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("the answer was not stored: {error}"),
        ),
    }
}

/// Why the store could not take an answer, then what the page may do.
fn store_unavailable_message(error: &PresentError) -> String {
    let cause = match error {
        PresentError::ServiceUnavailable(reason) => {
            format!("the answer store is out of capacity: {reason}")
        }
        PresentError::CorruptState(_) | PresentError::UnsafePath(_) => {
            format!("the answer store could not be read: {error}")
        }
        _ => "the answer store could not be locked, read, written or synced".to_string(),
    };
    format!("{cause}; no receipt was given, and a resend with the same request_id is safe")
}

fn answer_too_large() -> Response<Body> {
    typed_error(
        StatusCode::PAYLOAD_TOO_LARGE,
        "answer_too_large",
        "the answer request exceeds 64 KiB",
        &serde_json::json!({ "limit_bytes": limits::MAX_ANSWER_REQUEST_BYTES }),
    )
}

/// The HTTP status of a typed refusal (SPC-014 I3).
fn review_status(code: &str) -> StatusCode {
    match code {
        "stale_revision" | "request_id_conflict" | "answer_exists" => StatusCode::CONFLICT,
        "session_closed" => StatusCode::GONE,
        "answer_too_large" => StatusCode::PAYLOAD_TOO_LARGE,
        _ => StatusCode::UNPROCESSABLE_ENTITY,
    }
}

fn typed_error(
    status: StatusCode,
    code: &str,
    message: &str,
    details: &serde_json::Value,
) -> Response<Body> {
    let body = serde_json::to_vec(&serde_json::json!({
        "error": code,
        "message": message,
        "details": details,
    }))
    .unwrap_or_else(|_| b"{}".to_vec());
    response_with_headers(
        status,
        Body::from(body),
        &[
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
    )
}

async fn poll_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<PollRequest>,
) -> Response<Body> {
    if let Err(response) = require_application_request(&state, &headers, true) {
        return response;
    }
    let initial_session = match state.store.load(state.session_id) {
        Ok(session) => session,
        Err(error) => return plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    };
    let initial_sequence = match state.store.latest_event_sequence(state.session_id) {
        Ok(sequence) => sequence,
        Err(error) => return plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    };
    let initial_responses = match state.store.latest_response_sequence(state.session_id) {
        Ok(sequence) => sequence,
        Err(error) => return plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    };
    let (after_revision, after_sequence, after_responses) = match request.cursor.as_deref() {
        None => (
            initial_session.current_revision,
            initial_sequence,
            initial_responses,
        ),
        Some(cursor) => match parse_event_cursor(cursor) {
            Some(cursor) => cursor,
            None => return plain(StatusCode::BAD_REQUEST, "event cursor is invalid"),
        },
    };
    state.last_activity.store(now_unix(), Ordering::Release);
    let _window = state.windows.enter();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(limits::EVENT_POLL_SECONDS);
    loop {
        let session = match state.store.load(state.session_id) {
            Ok(session) => session,
            Err(error) => return plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
        };
        let latest = match state.store.latest_event_sequence(state.session_id) {
            Ok(latest) => latest,
            Err(error) => return plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
        };
        let answers = match if session.status == SessionStatus::Closed {
            state
                .store
                .closing_states(state.session_id, limits::MAX_EVENTS_PER_RESPONSE)
        } else {
            state.store.answer_states_since(
                state.session_id,
                after_responses,
                limits::MAX_EVENTS_PER_RESPONSE,
            )
        } {
            Ok(answers) => answers,
            Err(error) => return plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
        };
        if let Some(response) = session_event(
            &session,
            latest,
            (after_revision, after_sequence, after_responses),
            answers,
            tokio::time::Instant::now() >= deadline,
        ) {
            let body = match serde_json::to_vec(&response) {
                Ok(body) if body.len() <= limits::MAX_EVENT_RESPONSE_BYTES => body,
                Ok(_) => {
                    return plain(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "event response exceeded its bound",
                    )
                }
                Err(error) => return plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
            };
            return response_with_headers(
                StatusCode::OK,
                Body::from(body),
                &[
                    (header::CONTENT_TYPE, "application/json"),
                    (header::CACHE_CONTROL, "no-store"),
                ],
            );
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EndRequest {
    /// The window that ends the review.
    #[serde(default)]
    writer: Option<Uuid>,
}

/// End review from the page: the page has already sent its queued notes as a
/// review, so this closes the session as `present close` does; the monitor
/// then quits the isolated browser and the service exits.
/// While one window writes the review, only that window can end it.
async fn end_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<EndRequest>,
) -> Response<Body> {
    if let Err(response) = require_application_request(&state, &headers, true) {
        return response;
    }
    match state.store.close_from(
        state.session_id,
        crate::draft::Caller::Window(request.writer),
    ) {
        Ok(_) => Json(serde_json::json!({"state": "closed"})).into_response(),
        Err(PresentError::OtherWindow) => other_window(),
        Err(error) => plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    }
}

/// Validates a page-supplied writer id as untrusted input: an exact 36-byte
/// canonical lowercase hyphenated UUID v4 (`8-4-4-4-12`).
fn parse_client_writer_id(raw: &str) -> std::result::Result<Uuid, &'static str> {
    if raw.len() != 36 {
        return Err("writer id must be a 36-character UUID");
    }
    for (index, &byte) in raw.as_bytes().iter().enumerate() {
        let valid = if matches!(index, 8 | 13 | 18 | 23) {
            byte == b'-'
        } else {
            byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
        };
        if !valid {
            return Err("writer id must be a lowercase hyphenated UUID");
        }
    }
    let uuid = Uuid::parse_str(raw).map_err(|_| "writer id is not a valid UUID")?;
    if uuid.get_version() != Some(uuid::Version::Random) {
        return Err("writer id must be a version 4 UUID");
    }
    Ok(uuid)
}

fn parse_optional_client_writer_id(
    raw: Option<&str>,
) -> std::result::Result<Option<Uuid>, &'static str> {
    raw.map(parse_client_writer_id).transpose()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftLoadRequest {
    /// Optional page-generated UUID v4 so `free` recognizes this page's own
    /// writer if an earlier claim completed after the browser aborted.
    #[serde(default)]
    writer: Option<String>,
}

/// The reviewer's unsent draft as the service keeps it (A1). Loading only
/// reads: `free` says whether no window writes (or this page already holds
/// the writer), so the page may claim. A writer id belongs to one living
/// page and is never stored in tab storage: a reloaded page gets a new one
/// once the old page has said goodbye or has been silent for the lease, and
/// a duplicated tab only looks. A closed session still answers: its draft is
/// the reviewer's.
async fn load_draft(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<DraftLoadRequest>,
) -> Response<Body> {
    if let Err(response) = require_application_request(&state, &headers, true) {
        return response;
    }
    let writer = match parse_optional_client_writer_id(request.writer.as_deref()) {
        Ok(writer) => writer,
        Err(message) => return plain(StatusCode::BAD_REQUEST, message),
    };
    match state.store.load_draft(state.session_id) {
        Ok(stored) => no_store_json(&serde_json::json!({
            "version": stored.version,
            "draft": stored.draft,
            "free": stored.writer_free(now_unix())
                || writer.is_some_and(|id| stored.writer == Some(id)),
        })),
        Err(error) => plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftClaimRequest {
    /// Edit here: take the writing even while another window writes.
    force: bool,
    /// Optional page-generated UUID v4 so a repeated claim from the same
    /// page is idempotent.
    #[serde(default)]
    writer: Option<String>,
}

/// Makes the asking window the one that writes: an opening window only
/// when no window writes or it already holds the writer (409 `other_window`
/// otherwise), Edit here always. Answers the draft and the window's writer id.
async fn claim_draft(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<DraftClaimRequest>,
) -> Response<Body> {
    if let Err(response) = require_application_request(&state, &headers, true) {
        return response;
    }
    let requested_writer = match parse_optional_client_writer_id(request.writer.as_deref()) {
        Ok(writer) => writer,
        Err(message) => return plain(StatusCode::BAD_REQUEST, message),
    };
    match state
        .store
        .claim_draft_as(state.session_id, request.force, requested_writer)
    {
        Ok(Some((stored, writer))) => no_store_json(&serde_json::json!({
            "version": stored.version,
            "draft": stored.draft,
            "writer": writer,
        })),
        Ok(None) => other_window(),
        Err(error) => plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftWriterRequest {
    writer: Uuid,
}

/// Whether a window still writes the draft, asked every 20 seconds and when
/// it gets the focus: one that no longer does turns read-only. Asking
/// keeps the writing of the window that has it.
async fn draft_writer(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<DraftWriterRequest>,
) -> Response<Body> {
    if let Err(response) = require_application_request(&state, &headers, true) {
        return response;
    }
    match state
        .store
        .touch_draft_writer(state.session_id, request.writer)
    {
        Ok(writing) => no_store_json(&serde_json::json!({"writing": writing})),
        Err(error) => plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    }
}

/// A closing window gives the writing up, so the next window writes at once.
async fn release_draft(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<DraftWriterRequest>,
) -> Response<Body> {
    if let Err(response) = require_application_request(&state, &headers, true) {
        return response;
    }
    match state
        .store
        .release_draft_writer(state.session_id, request.writer)
    {
        Ok(()) => no_store_json(&serde_json::json!({"state": "released"})),
        Err(error) => plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    }
}

fn other_window() -> Response<Body> {
    let mut response = no_store_json(&serde_json::json!({"state": "other_window"}));
    *response.status_mut() = StatusCode::CONFLICT;
    response
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftSaveRequest {
    writer: Uuid,
    base_version: u64,
    draft: Option<serde_json::Value>,
    /// The event id of the review the page is about to send.
    #[serde(default)]
    send_id: Option<Uuid>,
    /// The page is going (a reload or a closed window): once saved, it
    /// gives the writing up, so the next page writes at once.
    #[serde(default)]
    goodbye: bool,
}

/// Saves the page's draft over the version it was based on, from the window
/// that writes. A save from another window is refused (409 `other_window`)
/// and that window turns read-only; nothing of either window is merged. A
/// save of the writer on an older version answers 409 `stale` with the
/// current version: an earlier save arrived and its answer was lost, and
/// the page saves again. A failed write answers 500, and the page says the
/// draft is not saved.
async fn save_draft(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<DraftSaveRequest>,
) -> Response<Body> {
    if let Err(response) = require_application_request(&state, &headers, true) {
        return response;
    }
    match state.store.save_draft_with_goodbye(
        state.session_id,
        request.writer,
        request.base_version,
        request.draft,
        request.send_id,
        request.goodbye,
    ) {
        Ok(crate::draft::DraftSave::Saved { version }) => {
            state.last_activity.store(now_unix(), Ordering::Release);
            no_store_json(&serde_json::json!({"state": "saved", "version": version}))
        }
        Ok(crate::draft::DraftSave::AlreadySent { version }) => {
            no_store_json(&serde_json::json!({"state": "already_sent", "version": version}))
        }
        Ok(crate::draft::DraftSave::OtherWindow) => other_window(),
        Ok(crate::draft::DraftSave::Stale { version }) => {
            let mut response =
                no_store_json(&serde_json::json!({"state": "stale", "version": version}));
            *response.status_mut() = StatusCode::CONFLICT;
            response
        }
        Err(PresentError::SessionClosed(_)) => typed_error(
            StatusCode::GONE,
            "session_closed",
            "session is closed",
            &serde_json::Value::Null,
        ),
        Err(PresentError::InvalidRequest(message)) => {
            plain(StatusCode::UNPROCESSABLE_ENTITY, &message)
        }
        // The words are not named: a failed write reports its cause only.
        Err(_) => plain(
            StatusCode::INTERNAL_SERVER_ERROR,
            "the draft could not be saved",
        ),
    }
}

fn no_store_json(value: &serde_json::Value) -> Response<Body> {
    let mut response = Json(value).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

/// What the poll answers, if anything changed after its cursor or it timed
/// out: closure, then a revision, then answer states, then review state.
fn session_event(
    session: &crate::state::SessionRecord,
    latest: u64,
    (after_revision, after_sequence, after_responses): (u64, u64, u64),
    answers: AnswerStates,
    timed_out: bool,
) -> Option<SessionEvent> {
    let terminal = session.status == SessionStatus::Closed;
    let revised = session.current_revision > after_revision;
    // The answer ledger's cursor moves only with the answer states it
    // reports, so a revision never hides a delivery from the forms. A
    // closure ends the poll, so it carries each form's answer as a reload
    // shows it (`SessionStore::closing_states`), which neither a backlog nor
    // the answer a page followed can hide.
    let answered = !terminal && !revised && answers.through > after_responses;
    if !(revised || answered || latest > after_sequence || terminal || timed_out) {
        return None;
    }
    let carried = answered || terminal;
    let responses = if carried {
        answers.through
    } else {
        after_responses
    };
    Some(SessionEvent {
        cursor: format!("{}:{latest}:{responses}", session.current_revision),
        kind: if terminal {
            "session_closed"
        } else if revised {
            "revision"
        } else if answered && answers.thread_changed {
            "thread"
        } else if answered {
            "answer_state"
        } else {
            "feedback_state"
        },
        message: if revised {
            Some(format!(
                "Revision {} is available.",
                session.current_revision
            ))
        } else {
            (!answered && latest > after_sequence).then(|| "Review state changed.".to_string())
        },
        forms: if terminal { answers.forms } else { Vec::new() },
        answers: if answered { answers.states } else { Vec::new() },
    })
}

/// The poll cursor `revision:event_sequence:response_sequence`.
fn parse_event_cursor(cursor: &str) -> Option<(u64, u64, u64)> {
    let mut parts = cursor.split(':');
    let cursor = (
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    );
    parts.next().is_none().then_some(cursor)
}

async fn not_found() -> Response<Body> {
    plain(StatusCode::NOT_FOUND, "not found")
}

#[allow(
    clippy::result_large_err,
    reason = "Axum responses preserve exact request-rejection headers at this private boundary"
)]
// Unreadable header values are unproven; every endpoint caller returns the
// HTTP refusal supplied here before reading or changing session state.
fn require_application_request(
    state: &AppState,
    headers: &HeaderMap,
    mutation: bool,
) -> std::result::Result<(), Response<Body>> {
    require_host(state, headers)?;
    let cookie = headers
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let authenticated = cookie
        .split(';')
        .map(|part| part.trim_matches([' ', '\t']))
        .any(|part| {
            part.split_once('=').is_some_and(|(name, value)| {
                name == state.cookie_name.as_str()
                    && constant_time_equal(value.as_bytes(), state.cookie_value.as_bytes())
            })
        });
    if !authenticated {
        return Err(plain(
            StatusCode::UNAUTHORIZED,
            "missing presentation session cookie",
        ));
    }
    if mutation {
        let expected = format!("http://{}", state.authority);
        if headers
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok())
            != Some(expected.as_str())
        {
            return Err(plain(
                StatusCode::FORBIDDEN,
                "Origin does not match this session",
            ));
        }
        if headers
            .get(HeaderName::from_static("x-cf-present"))
            .and_then(|value| value.to_str().ok())
            != Some("1")
        {
            return Err(plain(
                StatusCode::FORBIDDEN,
                "missing presentation request marker",
            ));
        }
        let content_type = headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        if !content_type.eq_ignore_ascii_case("application/json") {
            return Err(plain(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "expected application/json",
            ));
        }
    }
    Ok(())
}

#[allow(
    clippy::result_large_err,
    reason = "Axum responses preserve exact request-rejection headers at this private boundary"
)]
// An unreadable Host is unproven; require_application_request and bootstrap
// endpoint callers return this HTTP 421 refusal.
fn require_host(state: &AppState, headers: &HeaderMap) -> std::result::Result<(), Response<Body>> {
    if headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        != Some(state.authority.as_str())
    {
        return Err(plain(
            StatusCode::MISDIRECTED_REQUEST,
            "Host does not match this session",
        ));
    }
    Ok(())
}

// Both representations are equivalent. Prefer Brotli whenever explicitly
// acceptable; q=0 and malformed quality values never opt into an encoding.
// An unreadable value is unproven: asset refuses None with HTTP 406.
fn service_encoding(headers: &HeaderMap) -> Option<&'static str> {
    let values = headers
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .map(|value| value.to_str().ok())
        .collect::<Option<Vec<_>>>()?;
    ["br", "gzip"].into_iter().find(|wanted| {
        values
            .iter()
            .copied()
            .flat_map(|value| value.split(','))
            .any(|item| {
                let mut parts = item.split(';');
                if !parts
                    .next()
                    .is_some_and(|name| name.trim_matches([' ', '\t']).eq_ignore_ascii_case(wanted))
                {
                    return false;
                }
                let Some(parameter) = parts.next() else {
                    return true;
                };
                if parts.next().is_some() {
                    return false;
                }
                let Some((name, value)) = parameter.trim_matches([' ', '\t']).split_once('=')
                else {
                    return false;
                };
                if !name.eq_ignore_ascii_case("q") {
                    return false;
                }
                let value = value.trim_matches([' ', '\t']);
                let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
                if fraction.len() > 3 || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
                    return false;
                }
                match whole {
                    "0" => fraction.bytes().any(|byte| byte != b'0'),
                    "1" => fraction.bytes().all(|byte| byte == b'0'),
                    _ => false,
                }
            })
    })
}

fn secure_html(status: StatusCode, body: String, csp: &str) -> Response<Body> {
    response_with_headers(
        status,
        Body::from(body),
        &[
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (HeaderName::from_static("content-security-policy"), csp),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
            (HeaderName::from_static("referrer-policy"), "no-referrer"),
            (HeaderName::from_static("x-frame-options"), "DENY"),
        ],
    )
}

fn plain(status: StatusCode, message: &str) -> Response<Body> {
    response_with_headers(
        status,
        Body::from(message.to_string()),
        &[
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
    )
}

// An unreadable output header is unproven; secure_html and plain return the
// empty HTTP 500 refusal instead of exposing content without its headers.
fn response_with_headers(
    status: StatusCode,
    body: Body,
    headers: &[(HeaderName, &str)],
) -> Response<Body> {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    for (name, value) in headers {
        if let Ok(value) = HeaderValue::from_str(value) {
            response.headers_mut().insert(name.clone(), value);
        } else {
            let mut refused = Response::new(Body::empty());
            *refused.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
            return refused;
        }
    }
    response
}

pub(crate) fn load_manifest() -> Result<AssetManifest> {
    static MANIFEST: OnceLock<AssetManifest> = OnceLock::new();
    if let Some(manifest) = MANIFEST.get() {
        return Ok(manifest.clone());
    }
    let bytes = EmbeddedAssets::get("manifest.json").ok_or_else(|| {
        PresentError::CorruptState("embedded renderer manifest is missing".to_string())
    })?;
    let manifest: AssetManifest = serde_json::from_slice(&bytes.data)?;
    validate_manifest(&manifest)?;
    let _ = MANIFEST.set(manifest.clone());
    Ok(manifest)
}

fn validate_manifest(manifest: &AssetManifest) -> Result<()> {
    if manifest.schema_version != 1 {
        return Err(PresentError::CorruptState(
            "embedded renderer manifest version is unsupported".to_string(),
        ));
    }
    for required in ["present.app", "present.style"] {
        if !manifest.service.entrypoints.contains_key(required) {
            return Err(PresentError::CorruptState(format!(
                "renderer entrypoint {required} is missing"
            )));
        }
    }
    let Some(prepaint) = manifest.service.inline.get("present.prepaint") else {
        return Err(PresentError::CorruptState(
            "renderer prepaint source is missing".to_string(),
        ));
    };
    if prepaint.source.len() > 64 * 1024 || prepaint.csp_sha256 != csp_source_hash(&prepaint.source)
    {
        return Err(PresentError::CorruptState(
            "renderer prepaint source violates its CSP integrity contract".to_string(),
        ));
    }
    let mut totals = HashMap::<&str, u64>::new();
    let mut variants = std::collections::HashSet::new();
    for asset in &manifest.service.assets {
        if !asset.request_path.starts_with("/app/assets/")
            || asset.request_path.contains("..")
            || !asset.stored_path.starts_with("service/")
            || asset.stored_path.contains("..")
            || !matches!(asset.content_encoding.as_str(), "br" | "gzip")
            || !asset
                .stored_path
                .ends_with(if asset.content_encoding == "br" {
                    ".br"
                } else {
                    ".gz"
                })
            || asset.encoded_bytes
                > if asset.content_encoding == "br" {
                    limits::MAX_BROTLI_CHUNK_BYTES
                } else {
                    limits::MAX_GZIP_CHUNK_BYTES
                }
            || !variants.insert((&asset.request_path, &asset.content_encoding))
            || asset.sha256.len() != 64
        {
            return Err(PresentError::CorruptState(format!(
                "renderer asset {} violates the manifest contract",
                asset.request_path
            )));
        }
        let total = totals.entry(&asset.content_encoding).or_default();
        *total = total.checked_add(asset.encoded_bytes).ok_or_else(|| {
            PresentError::CorruptState("renderer asset byte total overflow".to_string())
        })?;
        let bytes = EmbeddedAssets::get(&asset.stored_path).ok_or_else(|| {
            PresentError::CorruptState(format!("renderer asset {} is missing", asset.stored_path))
        })?;
        let digest = sha2::Sha256::digest(&bytes.data);
        let mut actual = String::with_capacity(digest.len() * 2);
        for byte in digest {
            write!(actual, "{byte:02x}").expect("writing to a String cannot fail");
        }
        if actual != asset.sha256 {
            return Err(PresentError::CorruptState(format!(
                "renderer asset {} does not match its SHA-256",
                asset.stored_path
            )));
        }
    }
    for (encoding, limit) in [
        ("br", limits::MAX_BROTLI_ASSET_BYTES),
        ("gzip", limits::MAX_GZIP_ASSET_BYTES),
    ] {
        if totals.get(encoding).copied().unwrap_or_default() > limit {
            return Err(PresentError::CorruptState(format!(
                "renderer {encoding} corpus exceeds {limit} bytes"
            )));
        }
        if manifest.service.assets.iter().any(|asset| {
            !manifest.service.assets.iter().any(|other| {
                other.request_path == asset.request_path && other.content_encoding == encoding
            })
        }) {
            return Err(PresentError::CorruptState(format!(
                "renderer is missing a {encoding} variant"
            )));
        }
    }
    Ok(())
}

fn render_bootstrap(authority: &str, capability: &str) -> String {
    let endpoint = format!("http://{authority}/bootstrap");
    format!(
        "<!doctype html><meta charset=\"utf-8\"><meta name=\"referrer\" content=\"no-referrer\"><title>Opening presentation</title><form id=\"bootstrap\" method=\"post\" action=\"{endpoint}\"><input type=\"hidden\" name=\"capability\" value=\"{capability}\"><noscript><button type=\"submit\">Open presentation</button></noscript></form><script>document.getElementById('bootstrap').submit()</script>"
    )
}

fn write_bootstrap(path: &std::path::Path, html: &str) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| PresentError::UnsafePath(path.to_path_buf()))?;
    create_private_dir_all(parent)?;
    let mut file = crate::state::open_private_create_new(path)?;
    file.write_all(html.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|error| PresentError::io(path, error))
}

/// A handle on the process named by [`OWNER_PID_ENV`], if the variable is set.
fn owner_lifeline() -> Result<Option<OwnerLifeline>> {
    let Some(value) = std::env::var_os(OWNER_PID_ENV) else {
        return Ok(None);
    };
    let pid = value
        .to_str()
        .and_then(|value| value.parse::<i32>().ok())
        .filter(|pid| *pid > 0)
        .ok_or_else(|| {
            PresentError::ServiceUnavailable(format!("{OWNER_PID_ENV} is not a process id"))
        })?;
    OwnerLifeline::watch(pid).map_err(|error| {
        PresentError::ServiceUnavailable(format!(
            "{OWNER_PID_ENV} names no running process ({error})"
        ))
    })
}

/// A kernel handle on the owner, taken while it runs. It reports the owner's
/// exit when the exit happens, before any parent reaps the process, and it
/// stays bound to that process when a later one reuses its number.
struct OwnerLifeline {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    handle: std::os::fd::OwnedFd,
    exited: bool,
}

impl OwnerLifeline {
    /// Watches `pid` through a pidfd.
    #[cfg(target_os = "linux")]
    fn watch(pid: i32) -> std::io::Result<Option<Self>> {
        use std::os::fd::FromRawFd as _;
        // SAFETY: pidfd_open takes a process id and flags, and returns a new
        // descriptor or -1.
        let descriptor = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        if descriptor < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let descriptor = i32::try_from(descriptor)
            .map_err(|_| std::io::Error::other("pidfd is out of range"))?;
        // SAFETY: the kernel just returned this descriptor and nothing else
        // owns it.
        let handle = unsafe { std::os::fd::OwnedFd::from_raw_fd(descriptor) };
        Ok(Some(Self {
            handle,
            exited: false,
        }))
    }

    /// Watches `pid` through a kqueue that reports its exit.
    #[cfg(target_os = "macos")]
    fn watch(pid: i32) -> std::io::Result<Option<Self>> {
        use std::os::fd::{AsRawFd as _, FromRawFd as _};
        let ident =
            usize::try_from(pid).map_err(|_| std::io::Error::other("process id is negative"))?;
        // SAFETY: kqueue takes no arguments and returns a new descriptor or -1.
        let queue = unsafe { libc::kqueue() };
        if queue < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: the kernel just returned this descriptor and nothing else
        // owns it.
        let handle = unsafe { std::os::fd::OwnedFd::from_raw_fd(queue) };
        let change = libc::kevent {
            ident,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        // SAFETY: one valid change and no event buffer. Registration fails
        // with ESRCH once the process has exited, reaped or not.
        let registered = unsafe {
            libc::kevent(
                handle.as_raw_fd(),
                &raw const change,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        if registered < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Some(Self {
            handle,
            exited: false,
        }))
    }

    /// Other platforms do not follow the owner.
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    #[allow(clippy::unnecessary_wraps)]
    fn watch(_pid: i32) -> std::io::Result<Option<Self>> {
        Ok(None)
    }

    /// Whether the owner has exited, without waiting.
    fn has_exited(&mut self) -> bool {
        if !self.exited {
            self.exited = self.exit_reported();
        }
        self.exited
    }

    #[cfg(target_os = "linux")]
    fn exit_reported(&self) -> bool {
        use std::os::fd::AsRawFd as _;
        let mut poll = libc::pollfd {
            fd: self.handle.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd and a zero timeout. A pidfd becomes
        // readable when its process exits.
        unsafe { libc::poll(&raw mut poll, 1, 0) > 0 }
    }

    #[cfg(target_os = "macos")]
    fn exit_reported(&self) -> bool {
        use std::os::fd::AsRawFd as _;
        let mut event = libc::kevent {
            ident: 0,
            filter: 0,
            flags: 0,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        let now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: no changes, room for one event and a zero timeout. The exit
        // event is delivered once, which `has_exited` keeps.
        let ready = unsafe {
            libc::kevent(
                self.handle.as_raw_fd(),
                std::ptr::null(),
                0,
                &raw mut event,
                1,
                &raw const now,
            )
        };
        ready > 0 && event.fflags & libc::NOTE_EXIT != 0
    }

    // The Linux and macOS versions read the owner's process handle.
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    #[allow(clippy::unused_self)]
    fn exit_reported(&self) -> bool {
        false
    }
}

async fn monitor_session(state: AppState, mut owner: Option<OwnerLifeline>) {
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if owner.as_mut().is_some_and(OwnerLifeline::has_exited) {
            let _ = state.store.close(state.session_id);
            cleanup_owned_browser(&state);
            state.shutdown.notify_waiters();
            return;
        }
        let now = now_unix();
        let bootstrap_expired = state.bootstrap.lock().is_ok_and(|bootstrap| {
            !bootstrap.used
                && now.saturating_sub(bootstrap.issued_at) > limits::BOOTSTRAP_TTL_SECONDS
        });
        if bootstrap_expired {
            expire_unbootstrapped_session(&state);
            return;
        }
        // A session that holds a saved draft is not closed for idleness: a
        // computer that slept longer than the limit wakes with the review
        // still open (A1). Its service still ends with its owner and on close.
        if now.saturating_sub(state.last_activity.load(Ordering::Acquire))
            > limits::SESSION_IDLE_SECONDS
            && !state
                .store
                .holds_unsent_draft(state.session_id)
                .unwrap_or(false)
        {
            let _ = state.store.close(state.session_id);
            cleanup_owned_browser(&state);
            state.shutdown.notify_waiters();
            return;
        }
        match state.store.load(state.session_id) {
            Ok(session) if session.status == SessionStatus::Closed => {
                cleanup_owned_browser(&state);
                state.shutdown.notify_waiters();
                return;
            }
            Ok(session) => {
                // Every window closed: the browser quits after the grace and
                // the session stays open for `present show`.
                if session.browser_instance.is_some()
                    && state
                        .windows
                        .all_closed_for(now, limits::WINDOW_CLOSE_GRACE_SECONDS)
                {
                    cleanup_owned_browser(&state);
                    state.windows.reset();
                }
            }
            Err(_) => {
                state.shutdown.notify_waiters();
                return;
            }
        }
    }
}

fn expire_unbootstrapped_session(state: &AppState) {
    let _ = remove_runtime_control(&state.store, state.session_id, &state.bootstrap_path);
    let _ = state.store.close(state.session_id);
    cleanup_owned_browser(state);
    state.shutdown.notify_waiters();
}

fn cleanup_owned_browser(state: &AppState) {
    let Ok(session) = state.store.load(state.session_id) else {
        return;
    };
    let (Some(pid), Some(instance_id)) = (session.browser_pid, session.browser_instance) else {
        return;
    };
    let Ok(profile) = state
        .store
        .runtime_dir(state.session_id)
        .map(|runtime| runtime.join("browser-profile"))
    else {
        return;
    };
    let _ = crate::browser::terminate_isolated(
        &state.store,
        state.session_id,
        pid,
        instance_id,
        &profile,
    );
}

struct RuntimeCleanup {
    store: SessionStore,
    session_id: Uuid,
    bootstrap_path: PathBuf,
    ready_path: PathBuf,
}

struct ServiceRegistration {
    store: SessionStore,
    session_id: Uuid,
    instance_id: Uuid,
}

impl ServiceRegistration {
    fn new(store: SessionStore, session_id: Uuid, instance_id: Uuid) -> Self {
        Self {
            store,
            session_id,
            instance_id,
        }
    }
}

impl Drop for ServiceRegistration {
    fn drop(&mut self) {
        if self
            .store
            .clear_service(self.session_id, self.instance_id)
            .unwrap_or(false)
        {
            let _ = self.store.enforce_retention();
        }
    }
}

impl RuntimeCleanup {
    fn new(
        store: SessionStore,
        session_id: Uuid,
        bootstrap_path: PathBuf,
        ready_path: PathBuf,
    ) -> Self {
        Self {
            store,
            session_id,
            bootstrap_path,
            ready_path,
        }
    }
}

impl Drop for RuntimeCleanup {
    fn drop(&mut self) {
        let _ = remove_runtime_control(&self.store, self.session_id, &self.bootstrap_path);
        let _ = remove_runtime_control(&self.store, self.session_id, &self.ready_path);
    }
}

fn remove_runtime_control(
    store: &SessionStore,
    session_id: Uuid,
    path: &std::path::Path,
) -> Result<()> {
    let _runtime_lease = store.prepare_runtime_control_mutation(session_id, 0)?;
    remove_if_regular(path)
}

fn remove_if_regular(path: &std::path::Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !is_link_like(&metadata) => {
            fs::remove_file(path).map_err(|error| PresentError::io(path, error))
        }
        Ok(_) => Err(PresentError::UnsafePath(path.to_path_buf())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(PresentError::io(path, error)),
    }
}

fn random_hex(bytes: usize) -> Result<String> {
    let mut value = vec![0_u8; bytes];
    fill_random(&mut value).map_err(|error| {
        PresentError::ServiceUnavailable(format!("random source failed: {error}"))
    })?;
    let mut output = String::with_capacity(value.len() * 2);
    for byte in value {
        write!(output, "{byte:02x}").expect("writing to a String cannot fail");
    }
    Ok(output)
}

fn constant_time_equal(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0_u8, |difference, (left, right)| {
            difference | (left ^ right)
        })
        == 0
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

async fn list_threads(State(state): State<AppState>, headers: HeaderMap) -> Response<Body> {
    if let Err(response) = require_application_request(&state, &headers, true) {
        return response;
    }
    match state.store.conversation(state.session_id) {
        Ok(snapshot) => Json(snapshot).into_response(),
        Err(error) => plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    }
}

async fn reopen_thread(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<crate::conversation::ThreadRequest>,
) -> Response<Body> {
    change_thread(&state, &headers, &request, false)
}

async fn tombstone_note(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<crate::conversation::ThreadRequest>,
) -> Response<Body> {
    change_thread(&state, &headers, &request, true)
}

fn change_thread(
    state: &AppState,
    headers: &HeaderMap,
    request: &crate::conversation::ThreadRequest,
    tombstone: bool,
) -> Response<Body> {
    if let Err(response) = require_application_request(state, headers, true) {
        return response;
    }
    match state
        .store
        .change_thread(state.session_id, request, tombstone)
    {
        Ok(event_id) => {
            state.last_activity.store(now_unix(), Ordering::Release);
            Json(serde_json::json!({"event_id":event_id})).into_response()
        }
        Err(PresentError::SessionClosed(_)) => plain(StatusCode::GONE, "session is closed"),
        Err(PresentError::OtherWindow) => other_window(),
        Err(PresentError::RevisionConflict { .. }) => plain(
            StatusCode::CONFLICT,
            "revision changed; reload before changing this thread",
        ),
        Err(PresentError::InvalidRequest(message)) => {
            plain(StatusCode::UNPROCESSABLE_ENTITY, &message)
        }
        Err(error) => plain(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The grace runs only once a page was seen, never while a poll is in
    /// flight, and from when the last poll ended (TSK-441 AC-7).
    #[test]
    fn window_presence_counts_the_grace_from_the_last_poll() {
        let windows = Arc::new(WindowPresence::default());
        let grace = limits::WINDOW_CLOSE_GRACE_SECONDS;
        let far = now_unix() + 10 * grace;
        assert!(!windows.all_closed_for(far, grace), "no page seen yet");
        let poll = windows.enter();
        assert!(!windows.all_closed_for(far, grace), "a poll is in flight");
        drop(poll);
        let ended = windows.last_seen.load(Ordering::Acquire);
        assert!(!windows.all_closed_for(ended + grace - 1, grace));
        assert!(windows.all_closed_for(ended + grace, grace));
        let first = windows.enter();
        let second = windows.enter();
        drop(first);
        assert!(
            !windows.all_closed_for(far, grace),
            "one window still polls"
        );
        drop(second);
        windows.reset();
        assert!(
            !windows.all_closed_for(far, grace),
            "a quit browser's pages are forgotten"
        );
    }

    #[tokio::test]
    async fn r15_invalid_origin_is_not_absent() {
        let (_temp, state) = app_state();
        let mut headers = HeaderMap::new();
        headers.insert(
            header::HOST,
            HeaderValue::from_str(&state.authority).unwrap(),
        );
        headers.insert(header::ORIGIN, HeaderValue::from_bytes(b"\xff").unwrap());
        let response = bootstrap(
            State(state),
            headers,
            Form(BootstrapForm {
                capability: "capability".into(),
            }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    use crate::document::{Block, ParsedDocument, PresentationDocument, Provenance};

    fn parsed_with(block: Block) -> ParsedDocument {
        ParsedDocument::Supported(PresentationDocument {
            summary: None,
            schema_version: 1,
            title: "Review".to_string(),
            language: None,
            provenance: Provenance::default(),
            blocks: vec![block],
        })
    }

    fn app_state() -> (tempfile::TempDir, AppState) {
        app_state_with(ParsedDocument::Supported(PresentationDocument {
            summary: None,
            schema_version: 1,
            title: "Review".to_string(),
            language: None,
            provenance: Provenance::default(),
            blocks: vec![Block::Narrative {
                id: "intro".to_string(),
                markdown: "Hello".to_string(),
            }],
        }))
    }

    fn app_state_with(document: ParsedDocument) -> (tempfile::TempDir, AppState) {
        let temp = tempfile::tempdir().unwrap();
        let store = SessionStore::at_root(temp.path().join("project"), "key".to_string()).unwrap();
        let session = store.create(document).unwrap();
        let runtime = store.runtime_dir(session.id).unwrap();
        let control = runtime.join("control");
        crate::state::create_private_dir_all(&control).unwrap();
        let bootstrap_path = control.join("bootstrap.html");
        write_bootstrap(&bootstrap_path, "bootstrap").unwrap();
        let now = now_unix();
        let state = AppState {
            store,
            session_id: session.id,
            instance_id: Uuid::new_v4(),
            authority: "127.0.0.1:43210".to_string(),
            bootstrap: Arc::new(Mutex::new(BootstrapState {
                capability: "capability".to_string(),
                used: false,
                issued_at: now,
            })),
            recovery_capability: Arc::new("recovery".to_string()),
            cookie_name: Arc::new("cf_present_test".to_string()),
            cookie_value: Arc::new("cookie".to_string()),
            bootstrap_path: Arc::new(bootstrap_path),
            last_activity: Arc::new(AtomicU64::new(now)),
            windows: Arc::new(WindowPresence::default()),
            shutdown: Arc::new(Notify::new()),
            assets: Arc::new(load_manifest().unwrap()),
            tokens: Arc::new(None),
        };
        (temp, state)
    }

    fn application_headers(state: &AppState, mutation: bool) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::HOST,
            HeaderValue::from_str(&state.authority).unwrap(),
        );
        headers.insert(
            header::COOKIE,
            HeaderValue::from_str(&format!("{}={}", state.cookie_name, state.cookie_value))
                .unwrap(),
        );
        if mutation {
            headers.insert(
                header::ORIGIN,
                HeaderValue::from_str(&format!("http://{}", state.authority)).unwrap(),
            );
            headers.insert(
                HeaderName::from_static("x-cf-present"),
                HeaderValue::from_static("1"),
            );
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
        }
        headers
    }

    #[tokio::test]
    async fn stage_measurements_require_application_auth_and_validate_before_writing() {
        let document = crate::document::parse_document(br#"{"schema_version":2,"title":"Stage","blocks":[{"type":"html","id":"stage","title":"Measured stage","caption":"A measured paragraph.","html":"<p>Stage</p>"}]}"#).unwrap();
        let (_temp, state) = app_state_with(document);
        let valid = serde_json::json!({
            "stage_id":"stage", "revision":1, "content_width":832.0,
            "contract":crate::stage_measurements::rendering_contract(""),
            "height":48.0, "theme":"slate", "mode":"light"
        });
        let encoded = serde_json::to_vec(&valid).unwrap();
        let denied = submit_stage_measurement(
            State(state.clone()),
            HeaderMap::new(),
            Body::from(encoded.clone()),
        )
        .await;
        assert_ne!(denied.status(), StatusCode::OK);
        assert!(state
            .store
            .stage_measurements(state.session_id)
            .unwrap()
            .is_empty());
        let headers = application_headers(&state, true);
        let accepted =
            submit_stage_measurement(State(state.clone()), headers.clone(), Body::from(encoded))
                .await;
        assert_eq!(accepted.status(), StatusCode::OK);
        for (field, value) in [
            ("height", serde_json::json!("48px")),
            ("revision", serde_json::json!(2)),
            ("content_width", serde_json::json!(9999)),
            ("contract", serde_json::json!("unknown")),
            ("stage_id", serde_json::json!("missing")),
        ] {
            let mut invalid = valid.clone();
            invalid[field] = value;
            let rejected = submit_stage_measurement(
                State(state.clone()),
                headers.clone(),
                Body::from(serde_json::to_vec(&invalid).unwrap()),
            )
            .await;
            assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);
        }
        assert_eq!(
            state
                .store
                .stage_measurements(state.session_id)
                .unwrap()
                .len(),
            1
        );
        let oversized =
            submit_stage_measurement(State(state), headers, Body::from(vec![b' '; 4097])).await;
        assert_eq!(oversized.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn stage_measurements_ignore_valid_older_revision_without_changing_current_state() {
        let original = crate::document::parse_document(br#"{"schema_version":2,"title":"Original","blocks":[{"type":"html","id":"stage","title":"Original stage","caption":"A paragraph.","html":"<p>Original</p>"}]}"#).unwrap();
        let (_temp, state) = app_state_with(original);
        let headers = application_headers(&state, true);
        let old_report = serde_json::json!({
            "stage_id":"stage", "revision":1, "content_width":832.0,
            "contract":crate::stage_measurements::rendering_contract(""),
            "height":48.0, "theme":"slate", "mode":"light"
        });
        let before_update = submit_stage_measurement(
            State(state.clone()),
            headers.clone(),
            Body::from(serde_json::to_vec(&old_report).unwrap()),
        )
        .await;
        assert_eq!(before_update.status(), StatusCode::OK);
        let replacement = crate::document::parse_document(br#"{"schema_version":2,"title":"Replacement","blocks":[{"type":"html","id":"replacement","title":"Replacement stage","caption":"Another paragraph.","html":"<p>Replacement</p>"}]}"#).unwrap();
        state
            .store
            .update_document(state.session_id, replacement)
            .unwrap();
        let mut current = old_report.clone();
        current["revision"] = serde_json::json!(2);
        current["stage_id"] = serde_json::json!("replacement");
        let accepted = submit_stage_measurement(
            State(state.clone()),
            headers.clone(),
            Body::from(serde_json::to_vec(&current).unwrap()),
        )
        .await;
        assert_eq!(accepted.status(), StatusCode::OK);
        let recorded_body = axum::body::to_bytes(accepted.into_body(), 512)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&recorded_body).unwrap(),
            serde_json::json!({"status":"recorded"})
        );
        let saved = state.store.stage_measurements(state.session_id).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].revision, 2);
        assert_eq!(saved[0].stage_id, "replacement");

        let late = submit_stage_measurement(
            State(state.clone()),
            headers,
            Body::from(serde_json::to_vec(&old_report).unwrap()),
        )
        .await;
        assert_eq!(late.status(), StatusCode::OK);
        let body = axum::body::to_bytes(late.into_body(), 512).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({"status":"ignored_stale_revision"})
        );
        assert_eq!(
            state.store.stage_measurements(state.session_id).unwrap(),
            saved
        );
    }

    #[tokio::test]
    async fn stage_measurements_reject_malformed_and_invalid_older_reports() {
        let document = br#"{"schema_version":2,"title":"Stage","blocks":[{"type":"html","id":"stage","title":"Measured stage","caption":"A paragraph.","html":"<p>Stage</p>"}]}"#;
        let (_temp, state) = app_state_with(crate::document::parse_document(document).unwrap());
        state
            .store
            .update_document(
                state.session_id,
                crate::document::parse_document(document).unwrap(),
            )
            .unwrap();
        let valid_old = serde_json::json!({
            "stage_id":"stage", "revision":1, "content_width":832.0,
            "contract":crate::stage_measurements::rendering_contract(""),
            "height":48.0, "theme":"slate", "mode":"light"
        });
        let mut invalid_bodies = vec![b"{".to_vec(), b"{}".to_vec()];
        for (field, value) in [
            ("height", serde_json::json!("48px")),
            ("height", serde_json::json!(23)),
            ("content_width", serde_json::json!(9999)),
            ("contract", serde_json::json!("unknown")),
            ("stage_id", serde_json::json!("missing")),
            ("theme", serde_json::json!("unknown")),
            ("mode", serde_json::json!("unknown")),
            ("revision", serde_json::json!(0)),
            ("revision", serde_json::json!(3)),
            ("extra", serde_json::json!(true)),
        ] {
            let mut invalid = valid_old.clone();
            invalid[field] = value;
            invalid_bodies.push(serde_json::to_vec(&invalid).unwrap());
        }
        let headers = application_headers(&state, true);
        for body in invalid_bodies {
            let rejected =
                submit_stage_measurement(State(state.clone()), headers.clone(), Body::from(body))
                    .await;
            assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);
        }
        assert!(state
            .store
            .stage_measurements(state.session_id)
            .unwrap()
            .is_empty());
    }

    /// The answer as the page sends it for `store-choice` of the forms
    /// fixture, with a body change applied.
    /// A new request for the form: its original answer while it has none,
    /// then a correction of that original, as one form holds one original.
    fn fresh_answer(state: &AppState) -> Vec<u8> {
        let original = ledger_bytes(state).and_then(|bytes| {
            String::from_utf8_lossy(&bytes)
                .lines()
                .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
                .find(|line| line["event"] == "answer" && line["form_id"] == "store-choice")
                .map(|line| line["answer_id"].clone())
        });
        answer_body(state, |body| {
            if let Some(original) = original {
                body["amends"] = original;
            }
        })
    }

    fn answer_body(state: &AppState, change: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
        let crate::state::RevisionContent::Supported { document } = state
            .store
            .current_revision(state.session_id)
            .unwrap()
            .content
        else {
            unreachable!()
        };
        let form = document
            .walk()
            .into_iter()
            .find(|block| block.id() == "store-choice")
            .unwrap();
        let mut body = serde_json::json!({
            "request_id": Uuid::new_v4(),
            "session_id": state.session_id,
            "revision": state.store.load(state.session_id).unwrap().current_revision,
            "form_id": "store-choice",
            "form_digest": crate::state::block_digest(form),
            "outcome": "submit",
            "values": { "home": "local", "keep-days": 30 },
            "rationales": { "home": "Answers can hold private text." },
        });
        change(&mut body);
        serde_json::to_vec(&body).unwrap()
    }

    async fn post_answer(
        state: &AppState,
        headers: HeaderMap,
        body: Vec<u8>,
    ) -> (StatusCode, serde_json::Value) {
        let response = submit_answer(State(state.clone()), headers, Body::from(body)).await;
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| serde_json::Value::String(String::from_utf8_lossy(&bytes).into()));
        (status, value)
    }

    fn ledger_bytes(state: &AppState) -> Option<Vec<u8>> {
        std::fs::read(
            state
                .store
                .session_dir(state.session_id)
                .join(crate::responses::RESPONSES_FILE),
        )
        .ok()
    }

    /// End review ends the session only after this answer, so the answer
    /// comes after the review is stored: a verdict with no note is pending
    /// feedback by the time the page reads "received".
    #[tokio::test]
    async fn a_review_is_stored_before_the_route_answers() {
        let (_temp, state) = app_state();
        let revision = state.store.load(state.session_id).unwrap().current_revision;
        let event_id = Uuid::new_v4();
        let request: ReviewRequest = serde_json::from_value(serde_json::json!({
            "event_id": event_id.to_string(),
            "session_id": state.session_id.to_string(),
            "revision": revision,
            "verdict": "approve",
            "notes": [],
        }))
        .unwrap();
        assert!(state
            .store
            .pending_feedback(state.session_id)
            .unwrap()
            .is_empty());
        let response = submit_review(
            State(state.clone()),
            application_headers(&state, true),
            Json(request),
        )
        .await;
        assert_eq!(response.status(), StatusCode::CREATED);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let answer: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(answer["state"], "received");
        let pending = state.store.pending_feedback(state.session_id).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].event_id, event_id);
        assert_eq!(pending[0].verdict, FeedbackVerdict::Approve);
        assert!(pending[0].notes.is_empty());
    }

    /// Storing a review takes the saved draft that named its event id and
    /// advances the draft version on disk. Returning that new `draft_version`
    /// lets the page's immediate post-submit save start from it instead of
    /// hitting a 409 Conflict (`stale`).
    #[tokio::test]
    async fn a_stored_review_reports_its_taken_draft_version_for_the_next_save() {
        async fn json_body(response: Response<Body>) -> serde_json::Value {
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            serde_json::from_slice(&bytes).unwrap()
        }

        let (_temp, state) = app_state();
        let headers = application_headers(&state, true);
        let revision = state.store.load(state.session_id).unwrap().current_revision;

        let claimed = claim_draft(
            State(state.clone()),
            headers.clone(),
            Json(DraftClaimRequest {
                force: true,
                writer: None,
            }),
        )
        .await;
        assert_eq!(claimed.status(), StatusCode::OK);
        let writer = Uuid::parse_str(json_body(claimed).await["writer"].as_str().unwrap()).unwrap();

        let event_id = Uuid::new_v4();
        let saved = save_draft(
            State(state.clone()),
            headers.clone(),
            Json(DraftSaveRequest {
                writer,
                base_version: 0,
                draft: Some(serde_json::json!({"instruction": "Ready to send."})),
                send_id: Some(event_id),
                goodbye: false,
            }),
        )
        .await;
        assert_eq!(saved.status(), StatusCode::OK);
        assert_eq!(json_body(saved).await["version"], 1);

        let request: ReviewRequest = serde_json::from_value(serde_json::json!({
            "writer": writer.to_string(),
            "event_id": event_id.to_string(),
            "session_id": state.session_id.to_string(),
            "revision": revision,
            "verdict": "approve",
            "notes": [],
        }))
        .unwrap();
        let review_response =
            submit_review(State(state.clone()), headers.clone(), Json(request)).await;
        assert_eq!(review_response.status(), StatusCode::CREATED);
        let review_body = json_body(review_response).await;
        assert_eq!(review_body["state"], "received");
        assert_eq!(review_body["draft_version"], 2);

        let after_submit = save_draft(
            State(state.clone()),
            headers.clone(),
            Json(DraftSaveRequest {
                writer,
                base_version: review_body["draft_version"].as_u64().unwrap(),
                draft: None,
                send_id: None,
                goodbye: false,
            }),
        )
        .await;
        assert_eq!(after_submit.status(), StatusCode::OK);
        let after_body = json_body(after_submit).await;
        assert_eq!(after_body["state"], "saved");
        assert_eq!(after_body["version"], 2);

        // When no draft matched the submitted review, `draft_version` is omitted.
        let second_id = Uuid::new_v4();
        let second_request: ReviewRequest = serde_json::from_value(serde_json::json!({
            "writer": writer.to_string(),
            "event_id": second_id.to_string(),
            "session_id": state.session_id.to_string(),
            "revision": revision,
            "verdict": "approve",
            "notes": [],
        }))
        .unwrap();
        let second_response = submit_review(State(state), headers, Json(second_request)).await;
        assert_eq!(second_response.status(), StatusCode::CREATED);
        assert!(json_body(second_response).await.get("draft_version").is_none());
    }

    async fn route_json(response: Response<Body>) -> serde_json::Value {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn goodbye_keeps_newest_edit_in_both_arrival_orders() {
        // Order 1: in-flight save A lands first (version 0 -> 1), then goodbye B
        // arrives with base_version 0 and must still store B and release writer.
        let (_temp_a, state_a) = app_state();
        let headers_a = application_headers(&state_a, true);
        let claimed_a = claim_draft(
            State(state_a.clone()),
            headers_a.clone(),
            Json(DraftClaimRequest {
                force: true,
                writer: None,
            }),
        )
        .await;
        let writer_a =
            Uuid::parse_str(route_json(claimed_a).await["writer"].as_str().unwrap()).unwrap();

        let save_a = save_draft(
            State(state_a.clone()),
            headers_a.clone(),
            Json(DraftSaveRequest {
                writer: writer_a,
                base_version: 0,
                draft: Some(serde_json::json!({"instruction": "Edit A."})),
                send_id: None,
                goodbye: false,
            }),
        )
        .await;
        assert_eq!(save_a.status(), StatusCode::OK);
        assert_eq!(route_json(save_a).await["version"], 1);

        let goodbye_b = save_draft(
            State(state_a.clone()),
            headers_a,
            Json(DraftSaveRequest {
                writer: writer_a,
                base_version: 0,
                draft: Some(serde_json::json!({"instruction": "Edit B."})),
                send_id: None,
                goodbye: true,
            }),
        )
        .await;
        assert_eq!(goodbye_b.status(), StatusCode::OK);
        assert_eq!(route_json(goodbye_b).await["version"], 2);
        let stored_a = state_a.store.load_draft(state_a.session_id).unwrap();
        assert_eq!(
            stored_a.draft,
            Some(serde_json::json!({"instruction": "Edit B."}))
        );
        assert_eq!(stored_a.version, 2);
        assert_eq!(stored_a.writer, None);

        // Order 2: goodbye B lands first (stores B and releases writer), then
        // late save A of that same writer is refused and cannot overwrite B.
        let (_temp_b, state_b) = app_state();
        let headers_b = application_headers(&state_b, true);
        let claimed_b = claim_draft(
            State(state_b.clone()),
            headers_b.clone(),
            Json(DraftClaimRequest {
                force: true,
                writer: None,
            }),
        )
        .await;
        let writer_b =
            Uuid::parse_str(route_json(claimed_b).await["writer"].as_str().unwrap()).unwrap();

        let first_b = save_draft(
            State(state_b.clone()),
            headers_b.clone(),
            Json(DraftSaveRequest {
                writer: writer_b,
                base_version: 0,
                draft: Some(serde_json::json!({"instruction": "Edit B."})),
                send_id: None,
                goodbye: true,
            }),
        )
        .await;
        assert_eq!(first_b.status(), StatusCode::OK);
        assert_eq!(route_json(first_b).await["version"], 1);

        let late_a = save_draft(
            State(state_b.clone()),
            headers_b,
            Json(DraftSaveRequest {
                writer: writer_b,
                base_version: 0,
                draft: Some(serde_json::json!({"instruction": "Edit A."})),
                send_id: None,
                goodbye: false,
            }),
        )
        .await;
        assert_eq!(late_a.status(), StatusCode::CONFLICT);
        assert_eq!(route_json(late_a).await["state"], "other_window");
        let stored_b = state_b.store.load_draft(state_b.session_id).unwrap();
        assert_eq!(
            stored_b.draft,
            Some(serde_json::json!({"instruction": "Edit B."}))
        );
        assert_eq!(stored_b.version, 1);
        assert_eq!(stored_b.writer, None);
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn goodbye_is_refused_for_foreign_expired_released_and_closed() {
        let (_temp, state) = app_state();
        let headers = application_headers(&state, true);
        let claimed = claim_draft(
            State(state.clone()),
            headers.clone(),
            Json(DraftClaimRequest {
                force: true,
                writer: None,
            }),
        )
        .await;
        let writer =
            Uuid::parse_str(route_json(claimed).await["writer"].as_str().unwrap()).unwrap();
        let initial = serde_json::json!({"instruction": "Keep me."});
        let saved = save_draft(
            State(state.clone()),
            headers.clone(),
            Json(DraftSaveRequest {
                writer,
                base_version: 0,
                draft: Some(initial.clone()),
                send_id: None,
                goodbye: false,
            }),
        )
        .await;
        assert_eq!(saved.status(), StatusCode::OK);

        // Foreign writer is refused.
        let foreign = save_draft(
            State(state.clone()),
            headers.clone(),
            Json(DraftSaveRequest {
                writer: Uuid::new_v4(),
                base_version: 1,
                draft: Some(serde_json::json!({"instruction": "Foreign."})),
                send_id: None,
                goodbye: true,
            }),
        )
        .await;
        assert_eq!(foreign.status(), StatusCode::CONFLICT);
        assert_eq!(route_json(foreign).await["state"], "other_window");
        assert_eq!(
            state.store.load_draft(state.session_id).unwrap().draft,
            Some(initial.clone())
        );

        // Expired lease is refused even for the recorded writer id.
        let draft_path = state
            .store
            .session_dir(state.session_id)
            .join("draft.json");
        let mut stored = state.store.load_draft(state.session_id).unwrap();
        stored.writer_seen_unix =
            Some(now_unix().saturating_sub(crate::draft::WRITER_LEASE_SECONDS + 5));
        write_json_atomic(&draft_path, &stored).unwrap();
        let expired = save_draft(
            State(state.clone()),
            headers.clone(),
            Json(DraftSaveRequest {
                writer,
                base_version: 1,
                draft: Some(serde_json::json!({"instruction": "Expired."})),
                send_id: None,
                goodbye: true,
            }),
        )
        .await;
        assert_eq!(expired.status(), StatusCode::CONFLICT);
        assert_eq!(route_json(expired).await["state"], "other_window");
        assert_eq!(
            state.store.load_draft(state.session_id).unwrap().draft,
            Some(initial.clone())
        );

        // Released writer is refused.
        stored.writer_seen_unix = Some(now_unix());
        write_json_atomic(&draft_path, &stored).unwrap();
        state
            .store
            .release_draft_writer(state.session_id, writer)
            .unwrap();
        let released = save_draft(
            State(state.clone()),
            headers.clone(),
            Json(DraftSaveRequest {
                writer,
                base_version: 1,
                draft: Some(serde_json::json!({"instruction": "Released."})),
                send_id: None,
                goodbye: true,
            }),
        )
        .await;
        assert_eq!(released.status(), StatusCode::CONFLICT);
        assert_eq!(route_json(released).await["state"], "other_window");
        assert_eq!(
            state.store.load_draft(state.session_id).unwrap().draft,
            Some(initial.clone())
        );

        // Closed session refuses goodbye even for a live claimed writer.
        let reclaimed = claim_draft(
            State(state.clone()),
            headers.clone(),
            Json(DraftClaimRequest {
                force: true,
                writer: None,
            }),
        )
        .await;
        let live_writer =
            Uuid::parse_str(route_json(reclaimed).await["writer"].as_str().unwrap()).unwrap();
        state.store.close(state.session_id).unwrap();
        let on_closed = save_draft(
            State(state.clone()),
            headers,
            Json(DraftSaveRequest {
                writer: live_writer,
                base_version: 1,
                draft: Some(serde_json::json!({"instruction": "Closed."})),
                send_id: None,
                goodbye: true,
            }),
        )
        .await;
        assert_eq!(on_closed.status(), StatusCode::GONE);
        let final_stored = state.store.load_draft(state.session_id).unwrap();
        assert_eq!(final_stored.draft, Some(initial));
        assert_eq!(final_stored.writer, Some(live_writer));
    }

    #[tokio::test]
    async fn goodbye_after_submit_changes_nothing() {
        let (_temp, state) = app_state();
        let headers = application_headers(&state, true);
        let revision = state.store.load(state.session_id).unwrap().current_revision;
        let claimed = claim_draft(
            State(state.clone()),
            headers.clone(),
            Json(DraftClaimRequest {
                force: true,
                writer: None,
            }),
        )
        .await;
        let writer =
            Uuid::parse_str(route_json(claimed).await["writer"].as_str().unwrap()).unwrap();
        let event_id = Uuid::new_v4();

        let saved = save_draft(
            State(state.clone()),
            headers.clone(),
            Json(DraftSaveRequest {
                writer,
                base_version: 0,
                draft: Some(serde_json::json!({"instruction": "Submitted words."})),
                send_id: Some(event_id),
                goodbye: false,
            }),
        )
        .await;
        assert_eq!(saved.status(), StatusCode::OK);

        let request: ReviewRequest = serde_json::from_value(serde_json::json!({
            "writer": writer.to_string(),
            "event_id": event_id.to_string(),
            "session_id": state.session_id.to_string(),
            "revision": revision,
            "verdict": "approve",
            "notes": [],
        }))
        .unwrap();
        let submitted = submit_review(State(state.clone()), headers.clone(), Json(request)).await;
        assert_eq!(submitted.status(), StatusCode::CREATED);

        let draft_path = state
            .store
            .session_dir(state.session_id)
            .join("draft.json");
        let bytes_after_submit = std::fs::read(&draft_path).unwrap();

        // A late pre-submit goodbye (older version, no send_id) changes nothing.
        let late_stale = save_draft(
            State(state.clone()),
            headers.clone(),
            Json(DraftSaveRequest {
                writer,
                base_version: 0,
                draft: Some(serde_json::json!({"instruction": "Submitted words."})),
                send_id: None,
                goodbye: true,
            }),
        )
        .await;
        assert_eq!(late_stale.status(), StatusCode::OK);
        assert_eq!(route_json(late_stale).await["state"], "already_sent");
        assert_eq!(std::fs::read(&draft_path).unwrap(), bytes_after_submit);

        // A goodbye carrying the submitted send_id on the current version also changes nothing.
        let late_send_id = save_draft(
            State(state.clone()),
            headers,
            Json(DraftSaveRequest {
                writer,
                base_version: 2,
                draft: Some(serde_json::json!({"instruction": "Submitted words."})),
                send_id: Some(event_id),
                goodbye: true,
            }),
        )
        .await;
        assert_eq!(late_send_id.status(), StatusCode::OK);
        assert_eq!(route_json(late_send_id).await["state"], "already_sent");
        assert_eq!(std::fs::read(&draft_path).unwrap(), bytes_after_submit);
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn claim_accepts_client_writer_id_idempotently_and_rejects_bad_ids() {
        let (_temp, state) = app_state();
        let headers = application_headers(&state, true);
        let writer = Uuid::new_v4();

        let first_req: DraftClaimRequest = serde_json::from_value(serde_json::json!({
            "force": false,
            "writer": writer.to_string(),
        }))
        .expect("claim request accepts a page-generated writer id");
        let first = claim_draft(State(state.clone()), headers.clone(), Json(first_req)).await;
        assert_eq!(first.status(), StatusCode::OK);
        assert_eq!(
            route_json(first).await["writer"].as_str(),
            Some(writer.to_string().as_str())
        );

        // Repeating the same claim (as after a 5-second browser abort) succeeds.
        let repeat_req: DraftClaimRequest = serde_json::from_value(serde_json::json!({
            "force": false,
            "writer": writer.to_string(),
        }))
        .unwrap();
        let repeat = claim_draft(State(state.clone()), headers.clone(), Json(repeat_req)).await;
        assert_eq!(repeat.status(), StatusCode::OK);
        assert_eq!(
            route_json(repeat).await["writer"].as_str(),
            Some(writer.to_string().as_str())
        );

        // `load_draft` reports `free: true` for this page's own writer id and
        // `free: false` for a foreign or omitted writer id.
        let own_load = load_draft(
            State(state.clone()),
            headers.clone(),
            Json(DraftLoadRequest {
                writer: Some(writer.to_string()),
            }),
        )
        .await;
        assert_eq!(own_load.status(), StatusCode::OK);
        assert_eq!(route_json(own_load).await["free"], true);

        let foreign_load = load_draft(
            State(state.clone()),
            headers.clone(),
            Json(DraftLoadRequest {
                writer: Some(Uuid::new_v4().to_string()),
            }),
        )
        .await;
        assert_eq!(foreign_load.status(), StatusCode::OK);
        assert_eq!(route_json(foreign_load).await["free"], false);

        let anonymous_load = load_draft(
            State(state.clone()),
            headers.clone(),
            Json(DraftLoadRequest { writer: None }),
        )
        .await;
        assert_eq!(anonymous_load.status(), StatusCode::OK);
        assert_eq!(route_json(anonymous_load).await["free"], false);

        let bad_load = load_draft(
            State(state.clone()),
            headers.clone(),
            Json(DraftLoadRequest {
                writer: Some("not-a-uuid".to_string()),
            }),
        )
        .await;
        assert_eq!(bad_load.status(), StatusCode::BAD_REQUEST);

        // A different page's writer id is still refused while this writer lives.
        let foreign_req: DraftClaimRequest = serde_json::from_value(serde_json::json!({
            "force": false,
            "writer": Uuid::new_v4().to_string(),
        }))
        .unwrap();
        let foreign = claim_draft(State(state.clone()), headers.clone(), Json(foreign_req)).await;
        assert_eq!(foreign.status(), StatusCode::CONFLICT);

        // Untrusted writer ids with wrong form, length, case or version are rejected.
        for bad in [
            "",
            "not-a-uuid",
            "00000000-0000-0000-0000-000000000000",
            "550e8400-e29b-11d4-a716-446655440000",
            &writer.to_string().to_uppercase(),
            &format!("{{{writer}}}"),
            &format!("{writer}x"),
        ] {
            let bad_req: DraftClaimRequest = serde_json::from_value(serde_json::json!({
                "force": true,
                "writer": bad,
            }))
            .unwrap();
            let rejected = claim_draft(State(state.clone()), headers.clone(), Json(bad_req)).await;
            assert_eq!(
                rejected.status(),
                StatusCode::BAD_REQUEST,
                "expected 400 for writer id {bad:?}"
            );
        }
    }

    /// AC-2, AC-3, AC-4 at the route: a stored answer gets a receipt, the
    /// same request replays it after a lost response, and each refusal has
    /// its I3 status and code and leaves the ledger unchanged.
    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn answers_route_stores_replays_and_refuses_with_typed_errors() {
        let forms = crate::contract_tests::fixture_bytes("documents/v2-forms.json");
        let (_temp, state) = app_state_with(crate::document::parse_document(&forms).unwrap());
        let headers = application_headers(&state, true);

        let body = answer_body(&state, |_| {});
        let (status, receipt) = post_answer(&state, headers.clone(), body.clone()).await;
        assert_eq!(status, StatusCode::OK, "{receipt}");
        assert_eq!(receipt["state"], "stored");
        assert_eq!(receipt["replayed"], false);
        assert_eq!(receipt["sequence"], 1);
        let stored = ledger_bytes(&state).unwrap();
        let line: serde_json::Value =
            serde_json::from_slice(stored.strip_suffix(b"\n").unwrap()).unwrap();
        assert_eq!(line["actor"], "operator");
        assert_eq!(line["created_at_unix"], receipt["stored_at_unix"]);
        assert_eq!(line["payload_digest"], crate::form::sha256_hex(&body));

        // The first response was lost; the page resends the same bytes.
        let (status, replay) = post_answer(&state, headers.clone(), body.clone()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(replay["replayed"], true);
        assert_eq!(replay["answer_id"], receipt["answer_id"]);
        assert_eq!(ledger_bytes(&state).unwrap(), stored);

        let request_id = receipt["request_id"].clone();
        let original = receipt["answer_id"].clone();
        let reused = answer_body(&state, |body| {
            body["request_id"] = request_id;
            body["values"]["keep-days"] = 7.into();
        });
        let too_large = answer_body(&state, |body| {
            body["values"]["notes"] = "x".repeat(70_000).into();
        });
        let mut one_over = answer_body(&state, |_| {});
        one_over.resize(limits::MAX_ANSWER_REQUEST_BYTES + 1, b' ');
        let cases: Vec<(&str, Vec<u8>, StatusCode, &str)> = vec![
            (
                "reused request id",
                reused,
                StatusCode::CONFLICT,
                "request_id_conflict",
            ),
            (
                "malformed JSON",
                b"{\"request_id\":".to_vec(),
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_answer",
            ),
            (
                "an actor from the page",
                answer_body(&state, |body| body["actor"] = "agent".into()),
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_answer",
            ),
            (
                "a time from the page",
                answer_body(&state, |body| body["created_at_unix"] = 1.into()),
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_answer",
            ),
            (
                "a second original answer",
                answer_body(&state, |_| {}),
                StatusCode::CONFLICT,
                "answer_exists",
            ),
            (
                "a correction missing a required field",
                answer_body(&state, |body| {
                    body["amends"] = original.clone();
                    body["values"].as_object_mut().unwrap().remove("keep-days");
                }),
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_answer",
            ),
            (
                "another session",
                answer_body(&state, |body| {
                    body["session_id"] = serde_json::json!(Uuid::new_v4());
                }),
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_answer",
            ),
            (
                "a wrong digest",
                answer_body(&state, |body| body["form_digest"] = "0".repeat(64).into()),
                StatusCode::UNPROCESSABLE_ENTITY,
                "form_digest_mismatch",
            ),
            (
                "an unknown form",
                answer_body(&state, |body| body["form_id"] = "nope".into()),
                StatusCode::UNPROCESSABLE_ENTITY,
                "unknown_form",
            ),
            (
                "an unknown amendment",
                answer_body(&state, |body| {
                    body["amends"] = serde_json::json!(Uuid::new_v4());
                }),
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_amendment",
            ),
            (
                "a body over 64 KiB",
                too_large,
                StatusCode::PAYLOAD_TOO_LARGE,
                "answer_too_large",
            ),
        ];
        for (name, body, expected_status, expected_code) in cases {
            let (status, error) = post_answer(&state, headers.clone(), body).await;
            assert_eq!(
                (status, error["error"].as_str()),
                (expected_status, Some(expected_code)),
                "{name}: {error}"
            );
            assert!(error["message"].is_string(), "{name}");
            assert!(error["details"].is_object(), "{name}");
            assert_eq!(
                ledger_bytes(&state).unwrap(),
                stored,
                "{name}: ledger changed"
            );
        }
        // A second original answer names the stored one and its state, so
        // the page can show it and offer a correction (answer_exists).
        let (_, exists) = post_answer(&state, headers.clone(), answer_body(&state, |_| {})).await;
        assert_eq!(
            exists["details"],
            serde_json::json!({ "answer_id": original, "latest_answer_id": original, "state": "stored" })
        );
        // Exactly 64 KiB is inside the bound: trailing whitespace keeps the
        // JSON valid and the correction stores.
        let mut at_limit = answer_body(&state, |body| body["amends"] = original.clone());
        at_limit.resize(limits::MAX_ANSWER_REQUEST_BYTES, b' ');
        let (status, at_limit_receipt) = post_answer(&state, headers.clone(), at_limit).await;
        assert_eq!(status, StatusCode::OK, "{at_limit_receipt}");
        assert_eq!(at_limit_receipt["sequence"], 2);
        let stored = ledger_bytes(&state).unwrap();
        let (_, missing) = post_answer(
            &state,
            headers.clone(),
            answer_body(&state, |body| {
                body["amends"] = original.clone();
                body["values"].as_object_mut().unwrap().remove("keep-days");
            }),
        )
        .await;
        assert_eq!(
            missing["details"]["fields"],
            serde_json::json!([{ "field": "keep-days", "code": "required" }])
        );

        // The v1 request checks hold: marker, origin, cookie, content type.
        for (header_name, value) in [
            (HeaderName::from_static("x-cf-present"), None),
            (header::ORIGIN, Some("http://127.0.0.1:1")),
            (header::COOKIE, None),
            (header::CONTENT_TYPE, Some("text/plain")),
        ] {
            let mut changed = headers.clone();
            match value {
                Some(value) => {
                    changed.insert(header_name.clone(), HeaderValue::from_static(value));
                }
                None => {
                    changed.remove(&header_name);
                }
            }
            let (status, _) = post_answer(&state, changed, answer_body(&state, |_| {})).await;
            assert!(status.is_client_error(), "{header_name}: {status}");
            assert_eq!(ledger_bytes(&state).unwrap(), stored, "{header_name}");
        }

        // A newer revision: the old one is stale, with what the page needs
        // to confirm the answer against the current revision.
        let older_revision = answer_body(&state, |_| {});
        state
            .store
            .update_document(
                state.session_id,
                crate::document::parse_document(&forms).unwrap(),
            )
            .unwrap();
        let (status, error) = post_answer(&state, headers.clone(), older_revision).await;
        assert_eq!(
            (status, error["error"].as_str()),
            (StatusCode::CONFLICT, Some("stale_revision"))
        );
        assert_eq!(error["details"]["current_revision"], 2);
        assert_eq!(error["details"]["form_present"], true);
        assert!(error["details"]["current_form_digest"].is_string());
        // The replay of the stored request still answers after the update.
        let (status, replay) = post_answer(&state, headers.clone(), body).await;
        assert_eq!(
            (status, replay["replayed"].as_bool()),
            (StatusCode::OK, Some(true))
        );

        state.store.close(state.session_id).unwrap();
        let (status, error) = post_answer(&state, headers, answer_body(&state, |_| {})).await;
        assert_eq!(
            (status, error["error"].as_str()),
            (StatusCode::GONE, Some("session_closed"))
        );
        assert_eq!(ledger_bytes(&state).unwrap(), stored);
    }

    /// I3 `store_unavailable`: when the store cannot be locked, opened,
    /// written or synced, the route answers 503 with no receipt, and a
    /// resend with the same request id is safe. A failure before the line
    /// is whole leaves the store as it was and the resend appends it once;
    /// a sync failure that leaves the whole line in the file makes the
    /// resend return the original receipt.
    #[cfg(unix)]
    #[tokio::test]
    async fn answers_route_answers_503_when_the_store_fails_and_a_resend_is_safe() {
        use crate::responses::fault::{fail_syncs, inject, Fault};
        use std::os::unix::fs::PermissionsExt as _;

        let forms = crate::contract_tests::fixture_bytes("documents/v2-forms.json");
        let (_temp, state) = app_state_with(crate::document::parse_document(&forms).unwrap());
        let headers = application_headers(&state, true);
        let session_dir = state.store.session_dir(state.session_id);
        let lines = |state: &AppState| {
            ledger_bytes(state).map_or(0, |bytes| String::from_utf8_lossy(&bytes).lines().count())
        };
        let unavailable = |status: StatusCode, body: &serde_json::Value, case: &str| {
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{case}: {body}");
            assert_eq!(body["error"], "store_unavailable", "{case}");
            assert!(body["message"].is_string(), "{case}");
            assert_eq!(body["details"], serde_json::json!({}), "{case}");
        };
        let chmod = |path: &std::path::Path, mode: u32| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };

        // A write that fails part way on the first answer: nothing stays,
        // not even the file it created.
        let first = answer_body(&state, |_| {});
        inject(Fault::WriteFails { written: 40 });
        let (status, body) = post_answer(&state, headers.clone(), first.clone()).await;
        unavailable(status, &body, "write fails");
        assert_eq!(ledger_bytes(&state), None, "write fails: the store changed");
        let (status, receipt) = post_answer(&state, headers.clone(), first).await;
        assert_eq!(
            (
                status,
                receipt["replayed"].as_bool(),
                receipt["sequence"].as_u64()
            ),
            (StatusCode::OK, Some(false), Some(1))
        );
        assert_eq!(lines(&state), 1);

        // The ledger cannot be opened, then the session lock cannot be
        // taken: both before any write.
        for (case, path) in [
            (
                "open fails",
                session_dir.join(crate::responses::RESPONSES_FILE),
            ),
            ("lock fails", session_dir.join(".lock")),
        ] {
            let before = ledger_bytes(&state);
            let body = fresh_answer(&state);
            chmod(&path, 0o400);
            let (status, refused) = post_answer(&state, headers.clone(), body.clone()).await;
            chmod(&path, 0o600);
            unavailable(status, &refused, case);
            assert_eq!(ledger_bytes(&state), before, "{case}: the store changed");
            let (status, receipt) = post_answer(&state, headers.clone(), body).await;
            assert_eq!(
                (status, receipt["replayed"].as_bool()),
                (StatusCode::OK, Some(false)),
                "{case}: {receipt}"
            );
            assert_eq!(
                lines(&state),
                usize::try_from(receipt["sequence"].as_u64().unwrap()).unwrap(),
                "{case}"
            );
        }

        // A sync that fails after the whole line was written, and whose cut
        // back fails too: the line stays, but gets no receipt until a sync
        // succeeds (I4). While syncs keep failing, a resend is refused;
        // once one succeeds, the resend is its receipt.
        let count = lines(&state);
        let late = fresh_answer(&state);
        inject(Fault::SyncFailsLineStays);
        let (status, body) = post_answer(&state, headers.clone(), late.clone()).await;
        unavailable(status, &body, "sync fails");
        assert_eq!(lines(&state), count + 1, "sync fails: the whole line stays");
        fail_syncs(2);
        for attempt in 1..=2 {
            let (status, body) = post_answer(&state, headers.clone(), late.clone()).await;
            unavailable(
                status,
                &body,
                &format!("sync still fails, resend {attempt}"),
            );
            assert_eq!(
                lines(&state),
                count + 1,
                "sync still fails: the ledger changed"
            );
        }
        let (status, receipt) = post_answer(&state, headers, late).await;
        assert_eq!(
            (status, receipt["replayed"].as_bool()),
            (StatusCode::OK, Some(true)),
            "{receipt}"
        );
        assert_eq!(
            receipt["sequence"].as_u64(),
            Some(u64::try_from(count + 1).unwrap())
        );
        assert_eq!(
            lines(&state),
            count + 1,
            "sync fails: the resend appended again"
        );
    }

    /// R119-2: a project out of capacity and a ledger that cannot be read
    /// are typed 503 refusals with no receipt; nothing is appended, and the
    /// same request stores once the store can take it.
    #[tokio::test]
    async fn answers_route_answers_503_when_the_store_is_full_or_unreadable() {
        let forms = crate::contract_tests::fixture_bytes("documents/v2-forms.json");
        let (_temp, mut state) = app_state_with(crate::document::parse_document(&forms).unwrap());
        let headers = application_headers(&state, true);
        let ledger = state
            .store
            .session_dir(state.session_id)
            .join(crate::responses::RESPONSES_FILE);
        let refused = |status: StatusCode, body: &serde_json::Value, cause: &str| {
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
            assert_eq!(body["error"], "store_unavailable");
            assert_eq!(body["details"], serde_json::json!({}));
            let message = body["message"].as_str().unwrap();
            assert!(message.contains(cause), "{message}");
            assert!(message.contains("no receipt was given"), "{message}");
        };

        // Room for the line and the control reserve, but not for them and
        // what the project already holds.
        let body = answer_body(&state, |_| {});
        let held = crate::state::directory_size_bounded(state.store.root(), u64::MAX).unwrap();
        state
            .store
            .set_max_project_bytes(limits::MAX_SESSION_STATE_BYTES + held);
        let (status, answer) = post_answer(&state, headers.clone(), body.clone()).await;
        refused(status, &answer, "out of capacity");
        assert_eq!(ledger_bytes(&state), None, "capacity: the store changed");
        state
            .store
            .set_max_project_bytes(limits::MAX_PROJECT_STATE_BYTES);
        let (status, receipt) = post_answer(&state, headers.clone(), body).await;
        assert_eq!(
            (
                status,
                receipt["replayed"].as_bool(),
                receipt["sequence"].as_u64()
            ),
            (StatusCode::OK, Some(false), Some(1)),
            "{receipt}"
        );

        // A project bound that holds the project as it is, but is below one
        // line and the control reserve (the shared check's other refusal).
        let small = fresh_answer(&state);
        let before = ledger_bytes(&state);
        let held = crate::state::directory_size_bounded(state.store.root(), u64::MAX).unwrap();
        assert!(
            held < limits::MAX_SESSION_STATE_BYTES,
            "the project already holds {held} bytes"
        );
        state.store.set_max_project_bytes(held);
        let (status, answer) = post_answer(&state, headers.clone(), small).await;
        refused(status, &answer, "out of capacity");
        state
            .store
            .set_max_project_bytes(limits::MAX_PROJECT_STATE_BYTES);
        assert_eq!(ledger_bytes(&state), before, "headroom: the store changed");

        // A line before the last that is not a record: the ledger is
        // corrupt, and is left as it is.
        let stored = std::fs::read(&ledger).unwrap();
        let corrupt = [b"not a record\n".as_slice(), &stored].concat();
        std::fs::write(&ledger, &corrupt).unwrap();
        let (status, answer) =
            post_answer(&state, headers.clone(), answer_body(&state, |_| {})).await;
        refused(status, &answer, "could not be read");
        assert_eq!(ledger_bytes(&state), Some(corrupt));
    }

    /// The ledger's line and byte bounds sit exactly where the constants
    /// say, counting the delivered and acknowledged lines each stored
    /// answer keeps room for (R120-1): the answer that reaches a bound is
    /// stored, the next is a typed 503 naming the bound, and nothing past
    /// it is stored. The bounds are
    /// lowered on this thread only (`fault::lower_bounds`, test-only), so
    /// the same checks as for 100,000 lines and 64 MiB run on a few lines.
    #[tokio::test]
    async fn answers_route_stops_at_the_ledger_line_and_byte_bounds() {
        use crate::responses::fault::lower_bounds;

        let forms = crate::contract_tests::fixture_bytes("documents/v2-forms.json");
        let (_temp, state) = app_state_with(crate::document::parse_document(&forms).unwrap());
        let headers = application_headers(&state, true);
        let length = |state: &AppState| ledger_bytes(state).map_or(0, |bytes| bytes.len());
        let lines = |state: &AppState| {
            ledger_bytes(state).map_or(0, |bytes| String::from_utf8_lossy(&bytes).lines().count())
        };
        let stored = |status: StatusCode, receipt: &serde_json::Value, sequence: u64| {
            assert_eq!(
                (
                    status,
                    receipt["replayed"].as_bool(),
                    receipt["sequence"].as_u64()
                ),
                (StatusCode::OK, Some(false), Some(sequence)),
                "{receipt}"
            );
        };
        let refused = |status: StatusCode, body: &serde_json::Value, cause: &str| {
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
            assert_eq!(body["error"], "store_unavailable");
            assert!(body.get("answer_id").is_none(), "a receipt: {body}");
            let message = body["message"].as_str().unwrap();
            assert!(message.contains(cause), "{message}");
            assert!(message.contains("no receipt was given"), "{message}");
        };

        // One form holds one original answer; the later requests are
        // corrections of it, every one the same length.
        let (status, receipt) = post_answer(&state, headers.clone(), fresh_answer(&state)).await;
        stored(status, &receipt, 1);
        let original = length(&state);

        // The line bound, lowered to 9: the original, one correction, the
        // four lines kept for them and the three kept for one reopening (P4)
        // reach it; the next is refused and the ledger is unchanged.
        lower_bounds(Some(9), None);
        let (status, receipt) = post_answer(&state, headers.clone(), fresh_answer(&state)).await;
        stored(status, &receipt, 2);
        let full = ledger_bytes(&state);
        let third = fresh_answer(&state);
        let (status, body) = post_answer(&state, headers.clone(), third.clone()).await;
        refused(
            status,
            &body,
            "the answer ledger holds at most 9 lines, with room kept",
        );
        assert_eq!(ledger_bytes(&state), full, "line bound: the ledger changed");
        assert_eq!(lines(&state), 2);

        // The byte bound. Each answer keeps room for two state lines, so one
        // byte short of the original, two corrections and their room refuses
        // the second correction, exactly that stores it, and the next is
        // refused.
        let line = length(&state) - original;
        // Every bound keeps room for one reopening and its two state lines (P4).
        let bound = |corrections: usize| {
            u64::try_from(original + corrections * line).unwrap()
                + u64::try_from(1 + corrections).unwrap() * 2 * crate::responses::STATE_LINE_BYTES
                + crate::responses::REOPEN_LINE_BYTES
                + 2 * crate::responses::STATE_LINE_BYTES
        };
        lower_bounds(None, Some(bound(2) - 1));
        let (status, body) = post_answer(&state, headers.clone(), third.clone()).await;
        refused(
            status,
            &body,
            &format!("the answer ledger reached its {} byte bound", bound(2) - 1),
        );
        assert_eq!(
            length(&state),
            original + line,
            "byte bound: the ledger changed"
        );
        lower_bounds(None, Some(bound(2)));
        let (status, receipt) = post_answer(&state, headers.clone(), third).await;
        stored(status, &receipt, 3);
        assert_eq!(
            length(&state),
            original + 2 * line,
            "the correction is not stored"
        );
        let at_bound = ledger_bytes(&state);
        let (status, body) = post_answer(&state, headers.clone(), fresh_answer(&state)).await;
        refused(
            status,
            &body,
            &format!("the answer ledger reached its {} byte bound", bound(2)),
        );
        assert_eq!(
            ledger_bytes(&state),
            at_bound,
            "byte bound: the ledger changed"
        );
        // A review keeps room for its acknowledgment too: at the bound it is
        // refused as the store at its capacity, and nothing is stored.
        assert_review_refused_at_capacity(&state, headers).await;
        assert_eq!(lines(&state), 3);
        lower_bounds(None, None);
    }

    async fn assert_review_refused_at_capacity(state: &AppState, headers: HeaderMap) {
        let review = serde_json::from_value::<ReviewRequest>(serde_json::json!({
            "event_id": Uuid::new_v4().to_string(),
            "session_id": state.session_id.to_string(),
            "revision": 1,
            "verdict": "approve",
            "notes": [],
        }))
        .unwrap();
        let response = submit_review(State(state.clone()), headers, Json(review)).await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(body["error"], "store_unavailable", "{body}");
        assert!(state.store.events(state.session_id).unwrap().is_empty());
    }

    /// R119-R2-1: the largest form the service accepts (32 choices fields of
    /// 24 options, every label and value 200 four-byte characters, a
    /// 512-byte title, 64-byte ids) can be answered with a 64 KiB request,
    /// declined with the longest reason and dismissed: each is stored with a
    /// receipt, though its question alone is over the old 1 MiB cap.
    #[tokio::test]
    async fn the_largest_form_is_answered_declined_and_dismissed() {
        let wide = |chars: usize| "\u{1d538}".repeat(chars);
        let id = |index: usize| format!("field-{index:02}-{}", "a".repeat(55));
        let fields = (0..limits::MAX_FORM_FIELDS)
            .map(|index| {
                let options = (0..limits::MAX_FIELD_OPTIONS)
                    .map(|option| {
                        serde_json::json!({
                            "value": format!("{}{option:02}", wide(limits::MAX_FORM_LABEL_CHARS - 2)),
                            "label": wide(limits::MAX_FORM_LABEL_CHARS),
                        })
                    })
                    .collect::<Vec<_>>();
                serde_json::json!({
                    "id": id(index), "label": wide(limits::MAX_FORM_LABEL_CHARS),
                    "kind": "choices", "rationale": "optional", "options": options,
                })
            })
            .collect::<Vec<_>>();
        let document = serde_json::json!({
            "schema_version": 2, "title": "The largest form",
            "blocks": [{ "type": "form", "id": "largest", "title": wide(limits::MAX_TITLE_BYTES / 4), "fields": fields }],
        });
        let document =
            crate::document::parse_document(&serde_json::to_vec(&document).unwrap()).unwrap();
        let (_temp, state) = app_state_with(document);
        let headers = application_headers(&state, true);
        let crate::state::RevisionContent::Supported { document } = state
            .store
            .current_revision(state.session_id)
            .unwrap()
            .content
        else {
            unreachable!()
        };
        let form = document
            .walk()
            .into_iter()
            .find(|block| block.id() == "largest")
            .unwrap();
        let request = |outcome: &str| {
            serde_json::json!({
                "request_id": Uuid::new_v4(), "session_id": state.session_id, "revision": 1,
                "form_id": "largest", "form_digest": crate::state::block_digest(form),
                "outcome": outcome, "values": {}, "rationales": {},
            })
        };

        // Submit: every field answered, and a rationale that fills the
        // request to exactly 64 KiB.
        let mut submit = request("submit");
        for index in 0..limits::MAX_FORM_FIELDS {
            submit["values"][id(index)] =
                serde_json::json!([format!("{}00", wide(limits::MAX_FORM_LABEL_CHARS - 2))]);
        }
        submit["rationales"][id(0)] = serde_json::json!("x");
        let short = limits::MAX_ANSWER_REQUEST_BYTES - serde_json::to_vec(&submit).unwrap().len();
        submit["rationales"][id(0)] = serde_json::json!("x".repeat(short + 1));
        let submit = serde_json::to_vec(&submit).unwrap();
        assert_eq!(submit.len(), limits::MAX_ANSWER_REQUEST_BYTES);
        // Then, as corrections of that answer (one form holds one original),
        // decline with the longest reason and dismiss with nothing.
        let (status, receipt) = post_answer(&state, headers.clone(), submit).await;
        assert_eq!(status, StatusCode::OK, "{receipt}");
        let mut decline = request("decline");
        decline["reason"] = serde_json::json!(wide(limits::MAX_DECLINE_REASON_BYTES / 4));
        decline["amends"] = receipt["answer_id"].clone();
        let mut cancel = request("cancel");
        cancel["amends"] = receipt["answer_id"].clone();

        for (sequence, body) in [
            serde_json::to_vec(&decline).unwrap(),
            serde_json::to_vec(&cancel).unwrap(),
        ]
        .into_iter()
        .enumerate()
        {
            let sequence = sequence + 1;
            let (status, receipt) = post_answer(&state, headers.clone(), body).await;
            assert_eq!(
                (
                    status,
                    receipt["state"].as_str(),
                    receipt["sequence"].as_u64()
                ),
                (StatusCode::OK, Some("stored"), Some(sequence as u64 + 1)),
                "{receipt}"
            );
        }
        let ledger = ledger_bytes(&state).unwrap();
        let lines = ledger
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>();
        assert_eq!(lines.len(), 3);
        for line in lines {
            assert!(
                line.len() > 1024 * 1024,
                "a line of {} bytes is under the old cap",
                line.len()
            );
            assert!(line.len() as u64 <= limits::MAX_RESPONSE_RECORD_BYTES);
        }
    }

    #[test]
    fn expired_bootstrap_closes_session_and_removes_capability_file() {
        let (_temp, state) = app_state();
        assert!(state.bootstrap_path.exists());

        expire_unbootstrapped_session(&state);

        assert!(!state.bootstrap_path.exists());
        assert_eq!(
            state.store.load(state.session_id).unwrap().status,
            SessionStatus::Closed
        );
    }

    #[test]
    fn tokens_compare_without_prefix_acceptance() {
        assert!(constant_time_equal(b"same", b"same"));
        assert!(!constant_time_equal(b"same", b"same-more"));
        assert!(!constant_time_equal(b"same", b"diff"));
    }

    #[tokio::test]
    async fn service_encoding_negotiation_preserves_representation_headers() {
        let (_temp, state) = app_state();
        let path = state.assets.service.entrypoints["present.app"]
            .trim_start_matches("/app/assets/")
            .to_string();
        let mut etags = std::collections::HashMap::new();
        for (accept, expected) in [
            ("br, gzip", Some("br")),
            ("gzip", Some("gzip")),
            ("gzip, br;q=0", Some("gzip")),
            ("br;q=0.1, gzip;q=1", Some("br")),
            ("BR; q=0.5", Some("br")),
            ("br;q=0, gzip;q=0", None),
            ("br;q=bogus, gzip", Some("gzip")),
            ("br;q=2", None),
            ("deflate", None),
            ("", None),
        ] {
            let mut headers = application_headers(&state, false);
            headers.insert(
                header::ACCEPT_ENCODING,
                HeaderValue::from_str(accept).unwrap(),
            );
            let response = asset(State(state.clone()), Path(path.clone()), headers).await;
            let Some(encoding) = expected else {
                assert_eq!(response.status(), StatusCode::NOT_ACCEPTABLE, "{accept}");
                continue;
            };
            assert_eq!(response.status(), StatusCode::OK, "{accept}");
            assert_eq!(response.headers()[header::CONTENT_ENCODING], encoding);
            assert_eq!(response.headers()[header::VARY], "Accept-Encoding");
            assert_eq!(
                response.headers()[header::CONTENT_TYPE],
                "text/javascript; charset=utf-8"
            );
            assert_eq!(
                response.headers()[header::CACHE_CONTROL],
                "public,max-age=31536000,immutable"
            );
            assert_eq!(response.headers()["x-content-type-options"], "nosniff");
            etags.insert(encoding, response.headers()[header::ETAG].clone());
            let expected_asset = state
                .assets
                .service
                .assets
                .iter()
                .find(|a| a.request_path.ends_with(&path) && a.content_encoding == encoding)
                .unwrap();
            let body = axum::body::to_bytes(response.into_body(), 1_000_000)
                .await
                .unwrap();
            assert_eq!(
                body.as_ref(),
                EmbeddedAssets::get(&expected_asset.stored_path)
                    .unwrap()
                    .data
                    .as_ref()
            );
        }
        assert_ne!(etags["br"], etags["gzip"]);
    }

    #[test]
    fn r16_unreadable_encoding_refuses_even_beside_supported_value() {
        let mut headers = HeaderMap::new();
        headers.append(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
        headers.append(
            header::ACCEPT_ENCODING,
            HeaderValue::from_bytes(b"\xff").unwrap(),
        );
        assert_eq!(service_encoding(&headers), None);
    }

    #[tokio::test]
    async fn r16_invalid_response_header_refuses_the_content() {
        let response = response_with_headers(
            StatusCode::OK,
            Body::from("private"),
            &[(header::CONTENT_TYPE, "bad\nvalue")],
        );
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let bytes = axum::body::to_bytes(response.into_body(), 100)
            .await
            .unwrap();
        assert!(bytes.is_empty());
    }

    #[test]
    fn accept_encoding_prefers_brotli_token() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("gzip, br;q=1"),
        );
        assert_eq!(service_encoding(&headers), Some("br"));
        headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
        assert_eq!(service_encoding(&headers), Some("gzip"));
    }

    #[test]
    fn request_matrix_requires_exact_host_cookie_and_mutation_proofs() {
        let (_temp, state) = app_state();
        let read = application_headers(&state, false);
        assert!(require_application_request(&state, &read, false).is_ok());

        let mut wrong_host = read.clone();
        wrong_host.insert(header::HOST, HeaderValue::from_static("localhost:43210"));
        assert_eq!(
            require_application_request(&state, &wrong_host, false)
                .unwrap_err()
                .status(),
            StatusCode::MISDIRECTED_REQUEST
        );

        let mut no_cookie = read;
        no_cookie.remove(header::COOKIE);
        assert_eq!(
            require_application_request(&state, &no_cookie, false)
                .unwrap_err()
                .status(),
            StatusCode::UNAUTHORIZED
        );

        let mutation = application_headers(&state, true);
        assert!(require_application_request(&state, &mutation, true).is_ok());
        for header_name in [header::ORIGIN, HeaderName::from_static("x-cf-present")] {
            let mut missing = mutation.clone();
            missing.remove(header_name);
            assert_eq!(
                require_application_request(&state, &missing, true)
                    .unwrap_err()
                    .status(),
                StatusCode::FORBIDDEN
            );
        }
        let mut wrong_type = mutation;
        wrong_type.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
        assert_eq!(
            require_application_request(&state, &wrong_type, true)
                .unwrap_err()
                .status(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
    }

    #[tokio::test]
    async fn bootstrap_capability_is_single_use_and_origin_bounded() {
        let (_temp, state) = app_state();
        let mut headers = HeaderMap::new();
        headers.insert(
            header::HOST,
            HeaderValue::from_str(&state.authority).unwrap(),
        );
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://example.com"),
        );
        let rejected = bootstrap(
            State(state.clone()),
            headers.clone(),
            Form(BootstrapForm {
                capability: "capability".to_string(),
            }),
        )
        .await;
        assert_eq!(rejected.status(), StatusCode::FORBIDDEN);

        headers.insert(header::ORIGIN, HeaderValue::from_static("null"));
        let accepted = bootstrap(
            State(state.clone()),
            headers.clone(),
            Form(BootstrapForm {
                capability: "capability".to_string(),
            }),
        )
        .await;
        assert_eq!(accepted.status(), StatusCode::OK);
        assert!(accepted.headers().get(header::SET_COOKIE).is_some());
        assert!(!state.bootstrap_path.exists());

        let replay = bootstrap(
            State(state),
            headers,
            Form(BootstrapForm {
                capability: "capability".to_string(),
            }),
        )
        .await;
        assert_eq!(replay.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn recovery_capability_rotates_a_consumed_bootstrap() {
        let (_temp, state) = app_state();
        let mut headers = HeaderMap::new();
        headers.insert(
            header::HOST,
            HeaderValue::from_str(&state.authority).unwrap(),
        );
        let consumed = bootstrap(
            State(state.clone()),
            headers.clone(),
            Form(BootstrapForm {
                capability: "capability".to_string(),
            }),
        )
        .await;
        assert_eq!(consumed.status(), StatusCode::OK);

        let rejected = rebootstrap(
            State(state.clone()),
            Path(state.instance_id.to_string()),
            headers.clone(),
            Form(RebootstrapForm {
                recovery_capability: "wrong".to_string(),
            }),
        )
        .await;
        assert_eq!(rejected.status(), StatusCode::UNAUTHORIZED);

        let rotated = rebootstrap(
            State(state.clone()),
            Path(state.instance_id.to_string()),
            headers.clone(),
            Form(RebootstrapForm {
                recovery_capability: "recovery".to_string(),
            }),
        )
        .await;
        assert_eq!(rotated.status(), StatusCode::NO_CONTENT);
        let html = fs::read_to_string(&*state.bootstrap_path).unwrap();
        assert!(!html.contains("capability\" value=\"capability"));
        let capability = html
            .split_once("name=\"capability\" value=\"")
            .and_then(|(_, tail)| tail.split_once('\"').map(|(value, _)| value))
            .unwrap();
        let accepted = bootstrap(
            State(state),
            headers,
            Form(BootstrapForm {
                capability: capability.to_string(),
            }),
        )
        .await;
        assert_eq!(accepted.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn first_poll_after_render_observes_a_revision_created_in_between() {
        let (_temp, state) = app_state();
        let rendered = application(State(state.clone()), application_headers(&state, false)).await;
        assert_eq!(rendered.status(), StatusCode::OK);
        let rendered = axum::body::to_bytes(rendered.into_body(), limits::MAX_DOCUMENT_BYTES * 2)
            .await
            .unwrap();
        let rendered = std::str::from_utf8(&rendered).unwrap();
        assert!(
            rendered.contains("&quot;event_sequence&quot;:0")
                || rendered.contains("\"event_sequence\":0")
        );
        assert!(rendered.contains("&quot;revision&quot;:1") || rendered.contains("\"revision\":1"));

        state
            .store
            .update_document(
                state.session_id,
                parsed_with(Block::Narrative {
                    id: "intro".to_string(),
                    markdown: "Updated".to_string(),
                }),
            )
            .unwrap();
        let response = poll_events(
            State(state.clone()),
            application_headers(&state, true),
            Json(PollRequest {
                cursor: Some("1:0:0".to_string()),
            }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), limits::MAX_EVENT_RESPONSE_BYTES)
            .await
            .unwrap();
        let event: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(event["kind"], "revision");
        assert_eq!(event["cursor"], "2:0:0");
    }

    /// TSK-120: the page's poll reports each answer's state after "stored"
    /// as `answer_state`, with a cursor into the answer ledger, so a form
    /// shows its delivery and acknowledgment; a revision does not move that
    /// cursor, so no state is skipped.
    #[tokio::test]
    async fn the_poll_reports_answer_states_after_stored() {
        let forms = crate::contract_tests::fixture_bytes("documents/v2-forms.json");
        let (_temp, state) = app_state_with(crate::document::parse_document(&forms).unwrap());
        let poll = |cursor: &str| {
            let state = state.clone();
            let cursor = cursor.to_string();
            async move {
                let response = poll_events(
                    State(state.clone()),
                    application_headers(&state, true),
                    Json(PollRequest {
                        cursor: Some(cursor),
                    }),
                )
                .await;
                assert_eq!(response.status(), StatusCode::OK);
                let body =
                    axum::body::to_bytes(response.into_body(), limits::MAX_EVENT_RESPONSE_BYTES)
                        .await
                        .unwrap();
                serde_json::from_slice::<serde_json::Value>(&body).unwrap()
            }
        };
        let (status, receipt) = post_answer(
            &state,
            application_headers(&state, true),
            answer_body(&state, |_| {}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{receipt}");
        let answer: Uuid = serde_json::from_value(receipt["answer_id"].clone()).unwrap();
        let event = poll("1:0:0").await;
        assert_eq!(event["kind"], "answer_state");
        assert_eq!(event["cursor"], "1:0:1");
        assert_eq!(
            event["answers"],
            serde_json::json!([{ "answer_id": answer, "status": "pending" }])
        );

        state.store.deliver(state.session_id, &[answer]).unwrap();
        state
            .store
            .update_document(
                state.session_id,
                crate::document::parse_document(&forms).unwrap(),
            )
            .unwrap();
        let event = poll("1:0:1").await;
        assert_eq!(event["kind"], "revision");
        assert_eq!(
            event["cursor"], "2:0:1",
            "a revision keeps the answer cursor"
        );
        let event = poll("2:0:1").await;
        assert_eq!(event["kind"], "answer_state");
        assert_eq!(event["cursor"], "2:0:2");
        assert_eq!(
            event["answers"],
            serde_json::json!([{ "answer_id": answer, "status": "delivered" }])
        );
        state.store.acknowledge(state.session_id, answer).unwrap();
        let event = poll("2:0:2").await;
        assert_eq!(
            event["answers"],
            serde_json::json!([{ "answer_id": answer, "status": "acknowledged" }])
        );
        for cursor in ["2:0", "2:0:2:1", "2:x:2"] {
            let response = poll_events(
                State(state.clone()),
                application_headers(&state, true),
                Json(PollRequest {
                    cursor: Some(cursor.to_string()),
                }),
            )
            .await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{cursor}");
        }
    }

    /// C120-R2-1: a closure ends the poll, so it carries each form's answer
    /// as a reload shows it (form, digest, original, latest and its state),
    /// every time it is polled, and no `answer_state` batch.
    #[tokio::test]
    async fn a_closure_carries_each_forms_answer_as_a_reload_shows_it() {
        let forms = crate::contract_tests::fixture_bytes("documents/v2-forms.json");
        let (_temp, state) = app_state_with(crate::document::parse_document(&forms).unwrap());
        let headers = application_headers(&state, true);
        let answer = post_answer(&state, headers.clone(), answer_body(&state, |_| {}))
            .await
            .1["answer_id"]
            .clone();
        let correction = post_answer(
            &state,
            headers.clone(),
            answer_body(&state, |body| body["amends"] = answer.clone()),
        )
        .await
        .1["answer_id"]
            .clone();
        let correction: Uuid = serde_json::from_value(correction).unwrap();
        state
            .store
            .deliver(state.session_id, &[correction])
            .unwrap();
        let digest = state.store.responses(state.session_id).unwrap()[0]
            .answer()
            .unwrap()
            .form_digest
            .clone();
        state.store.close(state.session_id).unwrap();
        let poll = |cursor: &str| {
            let request = Json(PollRequest {
                cursor: Some(cursor.to_string()),
            });
            let (state, headers) = (state.clone(), headers.clone());
            async move {
                let response = poll_events(State(state), headers, request).await;
                let body =
                    axum::body::to_bytes(response.into_body(), limits::MAX_EVENT_RESPONSE_BYTES)
                        .await
                        .unwrap();
                serde_json::from_slice::<serde_json::Value>(&body).unwrap()
            }
        };
        let event = poll("1:0:1").await;
        assert_eq!(event["kind"], "session_closed");
        assert_eq!(event["cursor"], "1:0:3");
        assert!(event.get("answers").is_none(), "{event}");
        assert_eq!(
            event["forms"],
            serde_json::json!([{
                "form_id": "store-choice",
                "form_digest": digest,
                "answer_id": answer,
                "latest_answer_id": correction,
                "state": "delivered",
            }])
        );
        let again = poll("1:0:3").await;
        assert_eq!(again["kind"], "session_closed");
        assert_eq!(again["forms"], event["forms"]);
    }

    /// Grok 2: a closure behind a backlog longer than one batch of ledger
    /// lines still carries each form's latest state. 121 answer lines wait
    /// unread; the batch after the page's cursor ends before the latest
    /// correction, and the closure carries that correction as delivered.
    #[tokio::test]
    async fn a_closure_behind_a_long_backlog_carries_each_forms_latest_state() {
        let forms = crate::contract_tests::fixture_bytes("documents/v2-forms.json");
        let (_temp, state) = app_state_with(crate::document::parse_document(&forms).unwrap());
        let headers = application_headers(&state, true);
        let (_, original) = post_answer(&state, headers.clone(), answer_body(&state, |_| {})).await;
        let original = original["answer_id"].clone();
        let mut latest = Uuid::nil();
        for _ in 0..120 {
            let (status, receipt) = post_answer(
                &state,
                headers.clone(),
                answer_body(&state, |body| body["amends"] = original.clone()),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{receipt}");
            latest = serde_json::from_value(receipt["answer_id"].clone()).unwrap();
        }
        state.store.deliver(state.session_id, &[latest]).unwrap();
        let batch = state
            .store
            .answer_states_since(state.session_id, 0, limits::MAX_EVENTS_PER_RESPONSE)
            .unwrap();
        assert!(
            batch.states.iter().all(|entry| entry.answer_id != latest),
            "the backlog fits one batch"
        );
        state.store.close(state.session_id).unwrap();
        let response = poll_events(
            State(state.clone()),
            headers,
            Json(PollRequest {
                cursor: Some("1:0:0".to_string()),
            }),
        )
        .await;
        let body = axum::body::to_bytes(response.into_body(), limits::MAX_EVENT_RESPONSE_BYTES)
            .await
            .unwrap();
        let event: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(event["kind"], "session_closed");
        assert_eq!(event["cursor"], "1:0:122");
        let forms = event["forms"].as_array().unwrap();
        assert_eq!(forms.len(), 1, "{event}");
        assert_eq!(
            (
                &forms[0]["answer_id"],
                &forms[0]["latest_answer_id"],
                &forms[0]["state"]
            ),
            (
                &original,
                &serde_json::json!(latest),
                &serde_json::json!("delivered")
            )
        );
    }

    /// TSK-120: the page shows each form's latest answer and its state as it
    /// loads, so a reload keeps stored, delivered and acknowledged; a
    /// correction names its original; an answer to a question that has since
    /// changed is not shown on the new question. TSK-176: it also carries
    /// what the latest answer or correction sent, escaped as an attribute,
    /// which the page puts back in the form's controls.
    #[tokio::test]
    async fn the_page_renders_each_forms_latest_answer_state() {
        let forms = crate::contract_tests::fixture_bytes("documents/v2-forms.json");
        let (_temp, state) = app_state_with(crate::document::parse_document(&forms).unwrap());
        let page = || {
            let state = state.clone();
            async move {
                let response =
                    application(State(state.clone()), application_headers(&state, false)).await;
                assert_eq!(response.status(), StatusCode::OK);
                let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .unwrap();
                let html = scraper::Html::parse_document(std::str::from_utf8(&body).unwrap());
                let selector =
                    scraper::Selector::parse("article[data-cf-form='store-choice']").unwrap();
                let article = html.select(&selector).next().unwrap().value();
                let attribute = |name: &str| article.attr(name).map(str::to_string);
                (
                    attribute("data-cf-answer-id"),
                    attribute("data-cf-latest-answer-id"),
                    attribute("data-cf-answer-state"),
                    attribute("data-cf-answer-sent")
                        .map(|sent| serde_json::from_str::<serde_json::Value>(&sent).unwrap()),
                )
            }
        };
        assert_eq!(page().await, (None, None, None, None), "an unanswered form");
        let (_, receipt) = post_answer(
            &state,
            application_headers(&state, true),
            answer_body(&state, |_| {}),
        )
        .await;
        let answer = receipt["answer_id"].as_str().unwrap().to_string();
        let first = serde_json::json!({
            "outcome": "submit",
            "values": { "home": "local", "keep-days": 30 },
            "rationales": { "home": "Answers can hold private text." },
        });
        let shown = |original: &str, latest: &str, status: &str, sent: &serde_json::Value| {
            (
                Some(original.to_string()),
                Some(latest.to_string()),
                Some(status.to_string()),
                Some(sent.clone()),
            )
        };
        assert_eq!(page().await, shown(&answer, &answer, "stored", &first));
        let id: Uuid = answer.parse().unwrap();
        state.store.deliver(state.session_id, &[id]).unwrap();
        assert_eq!(page().await, shown(&answer, &answer, "delivered", &first));
        state.store.acknowledge(state.session_id, id).unwrap();
        assert_eq!(
            page().await,
            shown(&answer, &answer, "acknowledged", &first)
        );
        // The correction's own values are shown, markup characters and all.
        let (_, correction) = post_answer(
            &state,
            application_headers(&state, true),
            answer_body(&state, |body| {
                body["request_id"] = serde_json::json!(Uuid::new_v4());
                body["amends"] = serde_json::json!(answer);
                body["values"]["keep-days"] = serde_json::json!(45);
                body["values"]["contact"] = serde_json::json!("a&b@example.org");
                body["rationales"]["home"] = serde_json::json!("<b>\"Local\"</b> & 'safe'");
            }),
        )
        .await;
        let latest = correction["answer_id"].as_str().unwrap().to_string();
        let corrected = serde_json::json!({
            "outcome": "submit",
            "values": { "home": "local", "keep-days": 45, "contact": "a&b@example.org" },
            "rationales": { "home": "<b>\"Local\"</b> & 'safe'" },
        });
        assert_eq!(page().await, shown(&answer, &latest, "stored", &corrected));

        let mut changed: serde_json::Value = serde_json::from_slice(&forms).unwrap();
        changed["blocks"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|block| block["id"] == "store-choice")
            .unwrap()["title"] = serde_json::json!("A changed question");
        state
            .store
            .update_document(
                state.session_id,
                crate::document::parse_document(&serde_json::to_vec(&changed).unwrap()).unwrap(),
            )
            .unwrap();
        assert_eq!(page().await, (None, None, None, None), "a changed question");
    }

    #[test]
    fn runtime_cleanup_removes_regular_capability_files() {
        let (_temp, state) = app_state();
        let bootstrap = (*state.bootstrap_path).clone();
        let ready = bootstrap.with_file_name("ready.json");
        write_bootstrap(&ready, "identity").unwrap();
        drop(RuntimeCleanup::new(
            state.store,
            state.session_id,
            bootstrap.clone(),
            ready.clone(),
        ));
        assert!(!bootstrap.exists());
        assert!(!ready.exists());
    }
}
