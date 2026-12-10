//! REST + SSE surface. Security is the tailnet (see docs/remote-daemon-plan.md):
//! bind the Tailscale interface, no auth layer here.

use std::convert::Infallible;
use std::path::PathBuf;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::error::RecvError;

use baude_core::git::{self, DefaultBranch, DefaultBranchSource, DefaultBranchUnavailable};
use baude_core::meta::{HookEvent, ACTIVITY_CAP};
use baude_core::removal::{RemovalError, RemovalReport, RemovalTarget};

use crate::manager::{
    lock, DefaultRefreshRefusal, DefaultRefreshTarget, MutationError, PermissionView,
    RefreshCommitRefusal, RemoveRowsError, RowsView, SessionBusy, SessionInfo, Shared,
};
use crate::transcript::{self, ChatMessage, EventTail, Tail};

pub fn router(state: Shared) -> Router {
    Router::new()
        .merge(crate::web::router())
        .route("/info", get(info))
        .route("/events", get(events))
        .route("/sessions", get(list_sessions).post(create_session))
        .route("/sessions/{id}", get(get_session).delete(delete_session))
        .route(
            "/sessions/{id}/messages",
            get(get_messages).post(post_message),
        )
        .route("/sessions/{id}/interrupt", post(interrupt))
        .route("/sessions/{id}/restart", post(restart))
        .route("/sessions/{id}/archive", post(archive))
        .route("/sessions/{id}/unarchive", post(unarchive))
        .route("/sessions/{id}/queue", get(get_queue))
        .route("/sessions/{id}/screen", get(get_screen))
        .route("/sessions/{id}/keys", post(post_keys))
        .route("/sessions/{id}/pty", get(pty_ws))
        .route("/sessions/{id}/stream", get(stream))
        .route("/sessions/{id}/event", post(post_event))
        .route(
            "/sessions/{id}/permission",
            get(get_permission).post(post_permission),
        )
        .route("/sessions/{id}/activity", get(get_activity))
        .route("/sessions/{id}/activity-stream", get(activity_stream))
        .route("/removals/preview", post(preview_removal))
        .route("/removals", post(execute_removal))
        .route("/repositories/{key}/refresh-default", post(refresh_default))
        .route("/rows", get(list_rows))
        .with_state(state)
}

/// Web Push subscription endpoints — separate state, merged by main.
pub fn push_router(state: crate::push::SharedPush) -> Router {
    use crate::push::{lock as plock, Subscription};

    #[derive(Deserialize)]
    struct SubKeys {
        p256dh: String,
        auth: String,
    }
    #[derive(Deserialize)]
    struct SubscribeBody {
        endpoint: String,
        keys: SubKeys,
    }
    #[derive(Deserialize)]
    struct UnsubscribeBody {
        endpoint: String,
    }

    Router::new()
        .route(
            "/push/key",
            get(|State(s): State<crate::push::SharedPush>| async move {
                Json(serde_json::json!({ "key": plock(&s).vapid.public_b64 }))
            }),
        )
        .route(
            "/push/subscribe",
            post(
                |State(s): State<crate::push::SharedPush>, Json(b): Json<SubscribeBody>| async move {
                    if !b.endpoint.starts_with("https://") {
                        return (StatusCode::BAD_REQUEST, "endpoint must be https").into_response();
                    }
                    plock(&s).subscribe(Subscription {
                        endpoint: b.endpoint,
                        p256dh: b.keys.p256dh,
                        auth: b.keys.auth,
                    });
                    StatusCode::CREATED.into_response()
                },
            )
            .delete(
                |State(s): State<crate::push::SharedPush>, Json(b): Json<UnsubscribeBody>| async move {
                    if plock(&s).unsubscribe(&b.endpoint) {
                        StatusCode::NO_CONTENT
                    } else {
                        StatusCode::NOT_FOUND
                    }
                },
            ),
        )
        .with_state(state)
}

type ApiError = (StatusCode, String);

/// Status for a failed lookup on a single-session route. A session a removal
/// holds out of the registry while it stops runtimes and deletes worktrees
/// answers 503 with the busy body the four mutating routes use: it comes
/// back if the removal fails. Any other failed lookup is 404.
fn session_error(e: anyhow::Error) -> ApiError {
    match e.downcast_ref::<SessionBusy>() {
        Some(SessionBusy(message)) => (StatusCode::SERVICE_UNAVAILABLE, message.clone()),
        None => (StatusCode::NOT_FOUND, e.to_string()),
    }
}

/// Whether a lookup failed only because a removal holds the session for now.
fn is_session_busy(e: &anyhow::Error) -> bool {
    e.downcast_ref::<SessionBusy>().is_some()
}

fn mutation_error(error: MutationError, fallback: StatusCode) -> ApiError {
    match error {
        MutationError::Persistence(error) => (StatusCode::SERVICE_UNAVAILABLE, error.to_string()),
        // The session exists but its runtime would not stop: a server-side
        // failure, never the caller's "not found"/"bad request" fallback.
        MutationError::Teardown(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()),
        MutationError::Domain(error) => (fallback, error.to_string()),
        // The repository or folder is reserved by another mutation: refused
        // on the daemon's own state, the same 503 a busy removal answers.
        MutationError::Busy(message) => (StatusCode::SERVICE_UNAVAILABLE, message),
    }
}

/// Status for a removal that did not happen. Every body is plain text except
/// the 409 drift response, which carries the fresh report as JSON (D-03).
fn removal_error(error: RemoveRowsError) -> axum::response::Response {
    let status = match &error {
        RemoveRowsError::Drift(_) => StatusCode::CONFLICT,
        RemoveRowsError::Removal(RemovalError::UnknownTarget(_)) => StatusCode::NOT_FOUND,
        // 503: refused because of the daemon's own state. A missing runtime
        // handle is raised by core's preflight before any stage runs, so
        // nothing was signalled, deleted or saved, unlike every 500 below.
        RemoveRowsError::Removal(
            RemovalError::Persist { .. } | RemovalError::RuntimeHandleMissing(_),
        )
        | RemoveRowsError::Blocked(_)
        | RemoveRowsError::Busy(_)
        | RemoveRowsError::FolderBusy(_) => StatusCode::SERVICE_UNAVAILABLE,
        // SelectionChanged follows a kill and a delete: core's commit found
        // the target selecting other rows than prepare did. It is unreachable
        // under the daemon's exclusion around a removal, so seeing it means
        // that exclusion was broken.
        RemoveRowsError::Removal(
            RemovalError::RuntimeSurvived { .. }
            | RemovalError::DiskRemoval { .. }
            | RemovalError::RuntimeIdentityMismatch { .. }
            | RemovalError::Validation(_)
            | RemovalError::SelectionChanged { .. },
        )
        // A stage panicked and the handles were put back: a server-side
        // failure, and some runtime may already be stopped.
        | RemoveRowsError::SlowStagePanicked(_)
        | RemoveRowsError::PreparePanicked(_)
        | RemoveRowsError::CommitPanicked { .. } => StatusCode::INTERNAL_SERVER_ERROR,
    };
    match error {
        RemoveRowsError::Drift(report) => (status, Json(*report)).into_response(),
        other => (status, other.to_string()).into_response(),
    }
}

/// `POST /removals/preview`: the core dry run for one target, mutating nothing.
async fn preview_removal(
    State(state): State<Shared>,
    Json(target): Json<RemovalTarget>,
) -> Result<Json<RemovalReport>, ApiError> {
    lock(&state)
        .preview_removal(target)
        .map(Json)
        .map_err(|error| match error {
            RemovalError::UnknownTarget(_) => (StatusCode::NOT_FOUND, error.to_string()),
            other => (StatusCode::INTERNAL_SERVER_ERROR, other.to_string()),
        })
}

/// `POST /removals`: the body is the previewed report echoed verbatim. Only
/// its target and its three compared sets are read; every path, runtime and
/// row acted on comes from the daemon's own state.
///
/// The whole removal runs in one `spawn_blocking` closure, which runs to the
/// end once started: a client that goes away mid-removal drops only the
/// await below, never the commit or the return of the runtime handles. The
/// manager lock is taken twice inside it, for `begin_removal` and for
/// `finish_removal`; the kill and the delete between them run with no lock,
/// so other requests are served meanwhile. No `MutexGuard` crosses an await.
async fn execute_removal(
    State(state): State<Shared>,
    Json(previewed): Json<RemovalReport>,
) -> axum::response::Response {
    // Fixture redirects are thread-local; the blocking thread gets the
    // handler thread's before it resolves any path.
    #[cfg(test)]
    let redirects = baude_core::testing::capture();
    let joined = tokio::task::spawn_blocking(move || {
        #[cfg(test)]
        let _redirect = baude_core::testing::TestRedirect::install(redirects);
        run_removal(&state, &previewed)
    })
    .await;
    match joined {
        Ok(response) => response,
        Err(join) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("removal task failed: {join}"),
        )
            .into_response(),
    }
}

/// The three stages of `POST /removals`, on the blocking thread.
fn run_removal(state: &Shared, previewed: &RemovalReport) -> axum::response::Response {
    let mut inflight = {
        let mut manager = lock(state);
        match manager.begin_removal(previewed) {
            Ok(inflight) => inflight,
            Err(error) => return removal_refusal(&manager, error),
        }
    };
    let stage2 = inflight.stop_and_delete();
    let mut manager = lock(state);
    match manager.finish_removal(inflight, stage2) {
        Ok(report) => Json(report).into_response(),
        Err(error) => removal_refusal(&manager, error),
    }
}

/// The response for a removal that did not happen, built under the manager
/// lock so a busy body can name the path the daemon resolved for itself.
fn removal_refusal(
    manager: &crate::manager::Manager,
    error: RemoveRowsError,
) -> axum::response::Response {
    match error {
        RemoveRowsError::Busy(repository) => {
            // The key alone names nothing a client can show, so the body
            // carries the repository path the daemon resolved for itself.
            match manager.repository_path(repository) {
                Some(path) => (
                    StatusCode::SERVICE_UNAVAILABLE,
                    format!("repository busy: {}", path.display()),
                )
                    .into_response(),
                None => removal_error(RemoveRowsError::Busy(repository)),
            }
        }
        RemoveRowsError::FolderBusy(key) => match manager.standalone_path(key) {
            Some(path) => (
                StatusCode::SERVICE_UNAVAILABLE,
                format!("folder busy: {}", path.display()),
            )
                .into_response(),
            None => removal_error(RemoveRowsError::FolderBusy(key)),
        },
        error => removal_error(error),
    }
}

/// The 200 body of `POST /repositories/{key}/refresh-default`.
///
/// It reports the remote's answer, which is what was recorded. It is not the
/// default row: `GET /rows` is authoritative for that, because the next
/// default-row pass resolves offline over the refs this refresh recorded,
/// the same refs the TUI's post-refresh transition reads (review 24-03
/// cycle 2 HIGH), and the two can differ when a local branch of that name
/// tracks another remote.
#[derive(Serialize)]
struct RefreshDefaultResponse {
    remote: String,
    branch: String,
    /// Where the default came from: `recorded`, `remote`, `corrected`,
    /// `kept_recorded`, `remote_moved_unfetched` or `fallback`.
    outcome: &'static str,
    /// [`DefaultBranch::summary`], which never carries Git or ssh stderr.
    message: String,
}

impl RefreshDefaultResponse {
    fn new(default: &DefaultBranch) -> Self {
        let outcome = match default.source {
            DefaultBranchSource::Recorded => "recorded",
            DefaultBranchSource::Remote => "remote",
            DefaultBranchSource::Corrected { .. } => "corrected",
            DefaultBranchSource::KeptRecorded { .. } => "kept_recorded",
            DefaultBranchSource::RemoteMovedUnfetched { .. } => "remote_moved_unfetched",
            DefaultBranchSource::NameFallback { .. } => "fallback",
        };
        Self {
            remote: default.remote.clone(),
            branch: default.local_branch.clone(),
            outcome,
            message: default.summary(),
        }
    }
}

/// Every way a default-branch refresh can fail to answer 200. Turned into a
/// response only by [`public_refresh_refusal`].
#[derive(Debug)]
enum RefreshFailure {
    UnknownRepository,
    AlreadyRunning,
    AtCapacity,
    /// Git could not read the repository at its saved path.
    Unreadable,
    /// The saved path now holds another repository, or the row names another
    /// common dir.
    Moved,
    /// The repository's row went away while the remote was asked.
    Removed,
    /// A removal or activation holds the repository.
    Busy,
    Resolve(DefaultBranchUnavailable),
}

/// The status and body for a refresh that did not answer 200.
///
/// Every body is a fixed public message built only from the key, remote
/// names and ref names. Discovery errors are never formatted, because their
/// Git command text carries stderr, and neither is the `detail` of
/// `UnsupportedCommand`, which is Git's stderr; either can carry a
/// credential-bearing URL. A resolve refusal's body is
/// `DefaultBranchUnavailable::public_message`, which judges every variant;
/// the `Resolve` arm lists every variant too, for its status.
fn public_refresh_refusal(key: u64, failure: &RefreshFailure) -> (StatusCode, String) {
    match failure {
        RefreshFailure::UnknownRepository => {
            (StatusCode::NOT_FOUND, format!("no repository {key}"))
        }
        RefreshFailure::Removed => (
            StatusCode::NOT_FOUND,
            format!(
                "repository {key} was removed while the remote was asked; nothing was recorded"
            ),
        ),
        RefreshFailure::AlreadyRunning => (
            StatusCode::CONFLICT,
            format!("a default-branch refresh is already running for repository {key}"),
        ),
        RefreshFailure::AtCapacity => (
            StatusCode::SERVICE_UNAVAILABLE,
            "too many default-branch refreshes are running; retry shortly".to_owned(),
        ),
        RefreshFailure::Busy => (
            StatusCode::CONFLICT,
            format!("repository {key} is busy; retry the refresh"),
        ),
        RefreshFailure::Unreadable => (
            StatusCode::CONFLICT,
            format!("repository {key} could not be read by Git"),
        ),
        RefreshFailure::Moved => (
            StatusCode::CONFLICT,
            format!("repository {key} no longer lives at its saved path; open it again"),
        ),
        // The body is the one public text baude-core gives every front end,
        // which omits Git's stderr (review 23 WR-06); only the status is
        // decided here.
        RefreshFailure::Resolve(error) => match error {
            DefaultBranchUnavailable::QueryCancelled => {
                (StatusCode::SERVICE_UNAVAILABLE, error.public_message())
            }
            DefaultBranchUnavailable::UnsupportedCommand { .. }
            | DefaultBranchUnavailable::UnbornMainHead { .. }
            | DefaultBranchUnavailable::NoCandidate { .. }
            | DefaultBranchUnavailable::MalformedMainHead { .. }
            | DefaultBranchUnavailable::MalformedTarget { .. }
            | DefaultBranchUnavailable::DanglingTarget { .. }
            | DefaultBranchUnavailable::ProposalStale { .. }
            | DefaultBranchUnavailable::UnfetchedRemoteDefault { .. }
            | DefaultBranchUnavailable::DirectRemoteHead { .. }
            | DefaultBranchUnavailable::RecordFailed { .. } => {
                (StatusCode::CONFLICT, error.public_message())
            }
        },
    }
}

fn refresh_refusal(key: u64, failure: &RefreshFailure) -> axum::response::Response {
    public_refresh_refusal(key, failure).into_response()
}

/// `POST /repositories/{key}/refresh-default`: ask the repository's remote
/// for its default branch and record it as `refs/remotes/<remote>/HEAD`.
///
/// The lock is taken here, in the async handler, to read the repository's
/// saved target and take a refresh slot before any work is scheduled, so a
/// duplicate or excess request is refused without costing a thread. The
/// lock is released before Git runs and taken again, on the blocking thread,
/// only to reserve the repository for the commit. No `MutexGuard` crosses an
/// await or a network call, and no reservation is held while the remote is
/// asked, so removal and activation are never blocked by a slow remote.
/// The daemon stores no default branch: nothing in its state changes and
/// nothing is saved. After the answer is recorded the repository's cached
/// default row is dropped, so the next poll pass gathers it offline over the
/// recorded refs; `GET /rows` is authoritative for the default row, and this
/// response keeps reporting the remote's answer.
async fn refresh_default(
    State(state): State<Shared>,
    Path(key): Path<u64>,
) -> axum::response::Response {
    // Fixture redirects are thread-local; the blocking thread gets the
    // handler thread's before it resolves any path.
    #[cfg(test)]
    let redirects = baude_core::testing::capture();
    let (target, slot) = {
        let manager = lock(&state);
        let Some(target) = manager.default_refresh_target(key) else {
            return refresh_refusal(key, &RefreshFailure::UnknownRepository);
        };
        let slots = manager.default_refreshes();
        let slot = match slots.try_acquire(target.repository) {
            Ok(slot) => slot,
            Err(DefaultRefreshRefusal::AlreadyRunning) => {
                return refresh_refusal(key, &RefreshFailure::AlreadyRunning)
            }
            Err(DefaultRefreshRefusal::AtCapacity) => {
                return refresh_refusal(key, &RefreshFailure::AtCapacity)
            }
        };
        // Nothing between here and spawn_blocking can refuse.
        #[cfg(test)]
        slots.note_scheduled();
        (target, slot)
    };
    let joined = tokio::task::spawn_blocking(move || {
        #[cfg(test)]
        let _redirect = baude_core::testing::TestRedirect::install(redirects);
        // Released when the blocking work ends, however it ends.
        let _slot = slot;
        run_refresh_default(&state, key, target)
    })
    .await;
    match joined {
        Ok(response) => response,
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "refresh task failed".to_owned(),
        )
            .into_response(),
    }
}

/// The blocking stages of a refresh: (b) ask the remote with no lock and no
/// reservation, (c) reserve the repository under the lock and confirm it is
/// still the one asked about, and (d) rediscover it and apply the proposal
/// while holding the reservation.
fn run_refresh_default(
    state: &Shared,
    key: u64,
    target: DefaultRefreshTarget,
) -> axum::response::Response {
    // (b) Whatever this produces, stage (c) runs next: a removal made
    // meanwhile outranks every resolution failure.
    let proposed = match git::discover_repository(&target.main_worktree) {
        Ok(snapshot) if snapshot.common_dir == target.common_dir => {
            git::propose_remote_default_branch(&snapshot, &git::RemoteQuery::within(target.bound))
                .map_err(RefreshFailure::Resolve)
        }
        Ok(_) => Err(RefreshFailure::Moved),
        Err(_) => Err(RefreshFailure::Unreadable),
    };
    // (c) The lock is held only for the reservation.
    let reserved =
        lock(state).reserve_for_default_refresh_commit(target.repository, &target.common_dir);
    let _reservation = match reserved {
        Ok(reservation) => reservation,
        Err(RefreshCommitRefusal::Removed) => {
            return refresh_refusal(key, &RefreshFailure::Removed)
        }
        Err(RefreshCommitRefusal::Moved) => return refresh_refusal(key, &RefreshFailure::Moved),
        Err(RefreshCommitRefusal::Busy) => return refresh_refusal(key, &RefreshFailure::Busy),
    };
    let proposal = match proposed {
        Ok(proposal) => proposal,
        Err(failure) => return refresh_refusal(key, &failure),
    };
    // (d) No lock; the reservation keeps removal and activation out.
    let fresh = match git::discover_repository(&target.main_worktree) {
        Ok(fresh) if fresh.common_dir == target.common_dir => fresh,
        Ok(_) => return refresh_refusal(key, &RefreshFailure::Moved),
        Err(_) => return refresh_refusal(key, &RefreshFailure::Unreadable),
    };
    match git::apply_default_branch_proposal(&fresh, &proposal) {
        Ok(default) => {
            // The refs just recorded may move the default row. The next
            // default-row pass gathers offline over them, the refs the TUI's
            // post-refresh transition reads, so both converge (review 24-03
            // cycle 2 HIGH); this response stays the remote's answer.
            lock(state).forget_default_row(target.repository);
            Json(RefreshDefaultResponse::new(&default)).into_response()
        }
        Err(error) => refresh_refusal(key, &RefreshFailure::Resolve(error)),
    }
}

/// `GET /info` — daemon identity: which workspace (and thus backend) this
/// daemon serves, so clients can refuse to route sessions into the wrong
/// pool (the TUI's cross-workspace guard). Daemons predating workspaces
/// 404 here; clients treat that as "claude workspace, old version".
async fn info(State(state): State<Shared>) -> Json<serde_json::Value> {
    let ws = baude_core::workspace::active();
    let manager = lock(&state);
    let persistence = manager.persistence_status();
    // workspace_source shows how the workspace was resolved: "(explicit)",
    // "(folder binding)", "(derived)", or "(blank)" for default. Trim
    // parentheses for the API response.
    let workspace_source = ws
        .display_hint()
        .trim_matches('(')
        .trim_matches(')')
        .to_string();
    let collisions = manager.collisions.clone();
    let collision_count = collisions.len();
    let startup_ms = manager.startup_timing.to_hashmap();
    Json(serde_json::json!({
        "workspace": ws.name,
        "backend": ws.backend.name(),
        "workspace_source": workspace_source,
        "version": env!("CARGO_PKG_VERSION"),
        "persistence": persistence,
        "collisions": collisions,
        "collision_count": collision_count,
        "startup_ms": startup_ms,
    }))
}

async fn list_sessions(State(state): State<Shared>) -> Json<Vec<SessionInfo>> {
    Json(lock(&state).list())
}

/// `GET /rows` — the hierarchy projection and the key to name index. A read
/// of owned state cannot fail, and the guard is held across no await.
async fn list_rows(State(state): State<Shared>) -> Json<RowsView> {
    Json(lock(&state).rows())
}

async fn get_session(
    State(state): State<Shared>,
    Path(id): Path<u64>,
) -> Result<Json<SessionInfo>, ApiError> {
    lock(&state)
        .session_info(id)
        .map(Json)
        .map_err(session_error)
}

#[derive(Deserialize)]
struct CreateBody {
    repo: String,
    /// Branch name — when set, the session runs in a managed git worktree.
    worktree: Option<String>,
    name: Option<String>,
}

async fn create_session(
    State(state): State<Shared>,
    Json(body): Json<CreateBody>,
) -> Result<(StatusCode, Json<SessionInfo>), ApiError> {
    let info = lock(&state)
        .create(&body.repo, body.worktree.as_deref(), body.name.as_deref())
        .map_err(|error| mutation_error(error, StatusCode::BAD_REQUEST))?;
    crate::permission_bridge::watch_if_needed(&state, info.id);
    Ok((StatusCode::CREATED, Json(info)))
}

async fn delete_session(
    State(state): State<Shared>,
    Path(id): Path<u64>,
) -> Result<StatusCode, ApiError> {
    lock(&state)
        .remove(id)
        .map_err(|error| mutation_error(error, StatusCode::NOT_FOUND))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct MessagesQuery {
    /// Return only messages after this uuid (exclusive).
    after: Option<String>,
}

async fn get_messages(
    State(state): State<Shared>,
    Path(id): Path<u64>,
    Query(q): Query<MessagesQuery>,
) -> Result<Json<Vec<ChatMessage>>, ApiError> {
    let path = lock(&state).transcript_path(id).map_err(session_error)?;
    let Some(path) = path else {
        // Session exists but Claude hasn't written a transcript yet.
        return Ok(Json(vec![]));
    };
    let messages = transcript::parse_file(&path);
    Ok(Json(match &q.after {
        Some(uuid) => transcript::after(messages, uuid),
        None => messages,
    }))
}

#[derive(Deserialize)]
struct ActivityQuery {
    /// Max number of recent events to return. Clamped to `ACTIVITY_CAP`
    /// (Security V5 — never honor an oversized/unbounded limit; T-03-06).
    limit: Option<usize>,
}

/// Recent hook events for a session as a JSON array (newest at back). The
/// `?limit` is defaulted to and clamped at `ACTIVITY_CAP` so a hostile/oversized
/// value never allocates more than the ring holds. Unknown id → 404, never 500.
async fn get_activity(
    State(state): State<Shared>,
    Path(id): Path<u64>,
    Query(q): Query<ActivityQuery>,
) -> Result<Json<Vec<HookEvent>>, ApiError> {
    let limit = q.limit.unwrap_or(ACTIVITY_CAP).min(ACTIVITY_CAP);
    let act = lock(&state).activity(id, limit).map_err(session_error)?;
    Ok(Json(act))
}

#[derive(Deserialize)]
struct PostBody {
    text: String,
}

async fn post_message(
    State(state): State<Shared>,
    Path(id): Path<u64>,
    Json(body): Json<PostBody>,
) -> Result<StatusCode, ApiError> {
    if body.text.trim().is_empty() {
        return Err((StatusCode::BAD_REQUEST, "empty message".into()));
    }
    lock(&state).post_message(id, &body.text).map_err(|e| {
        if is_session_busy(&e) {
            return session_error(e);
        }
        let msg = e.to_string();
        if msg.starts_with("no session") {
            (StatusCode::NOT_FOUND, msg)
        } else {
            // exists but can't take input right now (starting / exited)
            (StatusCode::CONFLICT, msg)
        }
    })?;
    Ok(StatusCode::ACCEPTED)
}

async fn interrupt(
    State(state): State<Shared>,
    Path(id): Path<u64>,
) -> Result<StatusCode, ApiError> {
    lock(&state).interrupt(id).map_err(session_error)?;
    Ok(StatusCode::ACCEPTED)
}

async fn restart(State(state): State<Shared>, Path(id): Path<u64>) -> Result<StatusCode, ApiError> {
    lock(&state).restart(id).map_err(|error| {
        match error {
            MutationError::Persistence(error) => {
                (StatusCode::SERVICE_UNAVAILABLE, error.to_string())
            }
            MutationError::Teardown(error) => {
                (StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
            }
            MutationError::Busy(message) => (StatusCode::SERVICE_UNAVAILABLE, message),
            MutationError::Domain(error) => {
                let message = error.to_string();
                if message.starts_with("no session") {
                    (StatusCode::NOT_FOUND, message)
                } else {
                    (StatusCode::CONFLICT, message) // still running
                }
            }
        }
    })?;
    // A restart re-rolls the opencode server port — wire a fresh watcher.
    crate::permission_bridge::watch_if_needed(&state, id);
    Ok(StatusCode::ACCEPTED)
}

async fn archive(State(state): State<Shared>, Path(id): Path<u64>) -> Result<StatusCode, ApiError> {
    lock(&state)
        .set_archived(id, true)
        .map_err(|error| mutation_error(error, StatusCode::NOT_FOUND))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn unarchive(
    State(state): State<Shared>,
    Path(id): Path<u64>,
) -> Result<StatusCode, ApiError> {
    lock(&state)
        .set_archived(id, false)
        .map_err(|error| mutation_error(error, StatusCode::NOT_FOUND))?;
    Ok(StatusCode::NO_CONTENT)
}

/// Ingest one hook event line from a managed session's `baude hook` child
/// (POSTed via the daemon-injected `$BAUDE_EVENT_URL`). The raw body is the
/// already-built event line; it is appended to the same `/tmp` file the poll
/// loop tails, converging the POST and file-tail transports (HOOK-03).
///
/// Security (T-02-08/09): the `Path<u64>` extractor rejects a non-numeric id
/// at the framework layer; an unknown / unresolvable session is a 404 via
/// `session_error`, and a session a removal holds is its 503, so no event is
/// appended for either; a malformed body is appended best-effort. There is no 500
/// path. No auth layer — the route inherits the tailnet/loopback-bound,
/// single-user security model.
async fn post_event(
    State(state): State<Shared>,
    Path(id): Path<u64>,
    body: String,
) -> Result<StatusCode, ApiError> {
    lock(&state)
        .ingest_event(id, &body)
        .map_err(session_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /sessions/{id}/permission` (PERM-02) — the in-flight permission request
/// the `permission-mcp` bridge POSTed, or the resolved decision once a human
/// answered (the bridge long-polls this until `decision` appears). Returns JSON
/// `null` when nothing is pending and nothing resolved. Unknown id → 404 via
/// `session_error`; `Path<u64>` rejects a non-numeric id at the framework layer
/// (T-04-09). No auth — inherits the tailnet/loopback single-user model (T-04-08).
#[derive(Deserialize)]
struct PermissionQuery {
    /// Long-poll seconds: when > 0 the bridge blocks (bounded, clamped to 30s)
    /// until the pending request resolves or the window elapses. `0`/absent (the
    /// PWA) returns the current state immediately.
    wait: Option<u64>,
}

async fn get_permission(
    State(state): State<Shared>,
    Path(id): Path<u64>,
    Query(q): Query<PermissionQuery>,
) -> Result<Json<Option<PermissionView>>, ApiError> {
    // Long-poll (Pitfall 4): when the bridge asks to wait and a request is
    // pending with no decision yet, register the per-session Notify and await it
    // OUTSIDE the manager lock so one pending permission never stalls other
    // sessions. A bounded timeout caps the hang; the bridge re-polls. `?wait=0`
    // (the PWA) returns the current state immediately.
    if q.wait.unwrap_or(0) > 0 {
        // WR-04: close the missed-wakeup window. Acquire the per-session Notify,
        // register the `Notified` future (pin it) BEFORE re-reading pending/
        // decision under the lock, then re-check state and await. Because the
        // waiter is registered before the state re-read, a `resolve_pending`
        // that fires `notify_waiters()` in the (now-eliminated) window between
        // the read and the await is delivered to this registered waiter instead
        // of being dropped — so a resolved permission can no longer appear to
        // hang for the full wait window on an unlucky interleaving.
        let notify = {
            let mut m = lock(&state);
            m.permission_notify(id).map_err(session_error)?
        };
        // Register the waiter first. `Notify::notified()` only stores a permit
        // for an already-registered waiter, so this MUST precede the state read.
        let notified = notify.notified();
        tokio::pin!(notified);
        let (pending, decision) = {
            let m = lock(&state);
            let pending = m.pending(id).map_err(session_error)?;
            let decision = m.decision(id).map_err(session_error)?;
            (pending, decision)
        };
        // Only block when there is something pending and nothing resolved yet.
        // If a decision already landed (possibly during/after registration) we
        // skip the await entirely and fall through to the re-read below.
        if pending.is_some() && decision.is_none() {
            let wait = Duration::from_secs(q.wait.unwrap_or(0).min(30));
            let _ = tokio::time::timeout(wait, notified).await;
        }
    }

    let m = lock(&state);
    let pending = m.pending(id).map_err(session_error)?;
    let decision = m.decision(id).map_err(session_error)?;
    drop(m);
    let view = match (pending, decision) {
        // A pending request awaiting a human decision.
        (Some(p), _) => Some(PermissionView {
            request_id: Some(p.request_id),
            tool: Some(p.tool),
            input: Some(p.input),
            ts: Some(p.ts),
            decision: None,
        }),
        // No pending request, but a resolved decision the bridge can read.
        (None, Some(d)) => Some(PermissionView {
            request_id: Some(d.request_id),
            tool: None,
            input: None,
            ts: Some(d.ts),
            decision: Some(d.decision),
        }),
        // Nothing in flight and nothing resolved → null.
        (None, None) => None,
    };
    Ok(Json(view))
}

/// `POST /sessions/{id}/permission` body — dual-purpose (PERM-02):
///
/// - The **`permission-mcp` bridge** POSTs a request to register pending state:
///   `{request_id, tool, input, ts?}` (no `decision`). This sets the pending
///   permission the PWA then sees via GET.
/// - The **PWA/phone** POSTs a `{decision: allow|deny, scope?}` to resolve it.
///
/// The presence of `decision` selects the path. A `decision` value other than
/// `allow`/`deny` is a 400, NEVER treated as allow (V5 + deny-default, T-04-05).
/// A request POST missing both `decision` and `tool` is a 400.
///
/// WR-03: `scope` is accepted for forward-compatibility but is NOT enforced in
/// v0.7. Each `tools/call` mints a fresh `request_id`/pending request, so an
/// `{decision:"allow", scope:"session"}` only ever resolves the single in-flight
/// call — there is no session-scoped allow. Rich scope enforcement is deferred;
/// the field is parsed and discarded so a future client may send it, but nothing
/// reads it. It is deliberately NOT stored or echoed back (that would imply a
/// contract that does not exist).
#[derive(Deserialize)]
struct PermissionBody {
    // Decision path (PWA → resolve).
    decision: Option<String>,
    /// Accepted-but-ignored in v0.7 (WR-03): see the struct doc above. Parsed so
    /// a forward-compat client may send it; enforcement is deferred.
    #[allow(dead_code)]
    scope: Option<String>,
    // Request path (bridge → set pending).
    request_id: Option<String>,
    tool: Option<String>,
    input: Option<serde_json::Value>,
    ts: Option<u64>,
}

async fn post_permission(
    State(state): State<Shared>,
    Path(id): Path<u64>,
    Json(body): Json<PermissionBody>,
) -> Result<StatusCode, ApiError> {
    use crate::manager::PendingPermission;
    use baude_core::meta::now_unix_ms;

    if let Some(decision) = body.decision {
        // ---- Decision path: resolve the pending request --------------------
        if decision != "allow" && decision != "deny" {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("decision must be \"allow\" or \"deny\", got {decision:?}"),
            ));
        }
        // WR-03: `body.scope` is intentionally dropped — scope is accepted for
        // forward-compat but not enforced/stored in v0.7 (see PermissionBody).
        lock(&state)
            .resolve_pending(id, &decision)
            .map_err(session_error)?;
        return Ok(StatusCode::ACCEPTED);
    }

    // ---- Request path: the bridge registers pending state ------------------
    let Some(tool) = body.tool else {
        return Err((
            StatusCode::BAD_REQUEST,
            "permission POST needs either a decision or a tool request".into(),
        ));
    };
    let pending = PendingPermission {
        request_id: body.request_id.unwrap_or_default(),
        tool,
        input: body.input.unwrap_or(serde_json::Value::Null),
        ts: body.ts.unwrap_or_else(now_unix_ms),
    };
    lock(&state)
        .set_pending(id, pending)
        .map_err(session_error)?;
    Ok(StatusCode::ACCEPTED)
}

/// Messages typed while Claude was busy that it hasn't picked up yet.
async fn get_queue(
    State(state): State<Shared>,
    Path(id): Path<u64>,
) -> Result<Json<Vec<String>>, ApiError> {
    let path = lock(&state).transcript_path(id).map_err(session_error)?;
    Ok(Json(match path {
        Some(p) => transcript::queued(&p),
        None => vec![],
    }))
}

async fn get_screen(
    State(state): State<Shared>,
    Path(id): Path<u64>,
) -> Result<Json<crate::manager::Screenshot>, ApiError> {
    lock(&state).screen(id).map(Json).map_err(session_error)
}

#[derive(Deserialize)]
struct KeysBody {
    /// Named keys (up/down/left/right/enter/esc/tab/shift+tab/space/
    /// backspace/ctrl+x) or literal text to type.
    keys: Vec<String>,
}

async fn post_keys(
    State(state): State<Shared>,
    Path(id): Path<u64>,
    Json(body): Json<KeysBody>,
) -> Result<StatusCode, ApiError> {
    if body.keys.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "no keys".into()));
    }
    lock(&state)
        .send_keys(id, &body.keys)
        .map_err(session_error)?;
    Ok(StatusCode::ACCEPTED)
}

/// Raw terminal attach over websocket: first frame out is a redraw snapshot,
/// then live output bytes (binary). Inbound: binary frames are keystrokes,
/// text frames carry control JSON (`{"resize":{"rows":40,"cols":120}}`).
/// The stream ends when the session exits or is deleted.
async fn pty_ws(
    State(state): State<Shared>,
    Path(id): Path<u64>,
    ws: axum::extract::ws::WebSocketUpgrade,
) -> Result<axum::response::Response, ApiError> {
    // Validate before upgrading so a bad id is a clean 404, not a dead socket.
    lock(&state).transcript_path(id).map_err(session_error)?;
    Ok(ws.on_upgrade(move |socket| pty_session(socket, state, id)))
}

#[derive(Deserialize)]
struct PtyControl {
    resize: Option<[u16; 2]>, // [rows, cols]
}

async fn pty_session(mut socket: axum::extract::ws::WebSocket, state: Shared, id: u64) {
    use axum::extract::ws::Message;

    // Bind before matching: the guard must drop before any await.
    let attached = lock(&state).attach(id);
    let (snapshot, rx) = match attached {
        Ok(x) => x,
        Err(_) => {
            let _ = socket.send(Message::Close(None)).await;
            return;
        }
    };
    if socket.send(Message::Binary(snapshot.into())).await.is_err() {
        return;
    }

    // Bridge the sync subscriber channel into async. The thread ends when
    // the PTY drops the sender (exit/kill) or the websocket side hangs up.
    let (tx, mut out) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    std::thread::spawn(move || {
        while let Ok(chunk) = rx.recv() {
            if tx.blocking_send(chunk).is_err() {
                break;
            }
        }
    });

    loop {
        tokio::select! {
            chunk = out.recv() => match chunk {
                Some(bytes) => {
                    if socket.send(Message::Binary(bytes.into())).await.is_err() {
                        break;
                    }
                }
                None => break, // PTY closed
            },
            msg = socket.recv() => match msg {
                Some(Ok(Message::Binary(bytes))) => {
                    if lock(&state).write_raw(id, &bytes).is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Text(text))) => {
                    if let Ok(ctl) = serde_json::from_str::<PtyControl>(&text) {
                        if let Some([rows, cols]) = ctl.resize {
                            let _ = lock(&state).resize_pty(id, rows, cols);
                        }
                    }
                }
                Some(Ok(Message::Close(_))) | None => break,
                Some(Ok(_)) => {} // ping/pong are handled by axum
                Some(Err(_)) => break,
            },
        }
    }
    let _ = socket.send(Message::Close(None)).await;
}

const STREAM_POLL_MS: u64 = 750;

/// SSE live tail: only messages appended after connect (fetch history via
/// `GET /messages` first). Each event's id is the message uuid. The stream
/// ends when the session is deleted.
async fn stream(
    State(state): State<Shared>,
    Path(id): Path<u64>,
) -> Result<Sse<impl futures_core::Stream<Item = Result<Event, Infallible>>>, ApiError> {
    lock(&state).transcript_path(id).map_err(session_error)?;

    let stream = async_stream::stream! {
        let mut current: Option<PathBuf> = None;
        let mut tail = Tail::default();
        loop {
            // Bound first, so the guard drops before any await below.
            let looked_up = lock(&state).transcript_path(id);
            let path = match looked_up {
                Ok(p) => p,
                // A removal holds the session for now and puts it back if it
                // fails, so the stream stays open through the busy window.
                Err(error) if is_session_busy(&error) => {
                    tokio::time::sleep(Duration::from_millis(STREAM_POLL_MS)).await;
                    continue;
                }
                Err(_) => break, // session deleted
            };
            if let Some(path) = path {
                if current.as_ref() != Some(&path) {
                    // First sighting of an existing transcript: skip its
                    // history. A transcript that changes mid-stream (claude
                    // restarted) is all new — read it from the top.
                    tail = if current.is_none() {
                        Tail::end_of(&path)
                    } else {
                        Tail::default()
                    };
                    current = Some(path.clone());
                }
                for m in tail.read_new(&path) {
                    let data = serde_json::to_string(&m).unwrap_or_default();
                    yield Ok(Event::default().event("message").id(m.uuid.clone()).data(data));
                }
            }
            tokio::time::sleep(Duration::from_millis(STREAM_POLL_MS)).await;
        }
    };
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

/// `GET /events`: the daemon-wide stream. One named `rows_removed` message per
/// committed `POST /removals`, its data the report that call returned. No
/// history and no replay: a subscriber that connects late, or falls more than
/// `EVENTS_CAPACITY` events behind, reconciles through `GET /rows`.
async fn events(
    State(state): State<Shared>,
) -> Sse<impl futures_core::Stream<Item = Result<Event, Infallible>>> {
    // Subscribed before the stream is built, so the subscription exists when
    // this handler returns and the guard is gone before any await.
    let mut receiver = lock(&state).subscribe_events();

    let stream = async_stream::stream! {
        loop {
            match receiver.recv().await {
                Ok(event) => {
                    // A report that cannot be serialized is not sent as an
                    // empty message: the subscriber's poll covers the gap.
                    let Ok(data) = event.data() else { continue };
                    yield Ok(Event::default().event(event.name()).data(data));
                }
                // A slow subscriber loses the oldest events and keeps its
                // stream. Ending here would drop every client that lags.
                Err(RecvError::Lagged(_)) => continue,
                // The manager is gone: the daemon is shutting down.
                Err(RecvError::Closed) => break,
            }
        }
    };
    Sse::new(stream).keep_alive(KeepAlive::default())
}

/// SSE live tail of the session's hook-event file — a standalone channel,
/// independent of the chat `/stream`. Offset-tails `/tmp/baude-events-<sid>.jsonl`
/// via the dedicated `EventTail` (Pitfall 1: NOT the ChatMessage `Tail`, which
/// would yield zero events). Recent history is served by `GET /activity`; this
/// stream carries only events appended after connect. Unknown id → 404 via the
/// up-front guard. Hook events have no uuid, so no `Event::id` is set (Pitfall 2);
/// ordering is append-only and the PWA does GET-then-buffer.
async fn activity_stream(
    State(state): State<Shared>,
    Path(id): Path<u64>,
) -> Result<Sse<impl futures_core::Stream<Item = Result<Event, Infallible>>>, ApiError> {
    lock(&state).event_path(id).map_err(session_error)?;

    let stream = async_stream::stream! {
        let mut current: Option<PathBuf> = None;
        let mut tail = EventTail::default();
        loop {
            // Bound first, so the guard drops before any await below.
            let looked_up = lock(&state).event_path(id);
            let path = match looked_up {
                Ok(p) => p,
                // As in `stream`: a busy session stays streamed.
                Err(error) if is_session_busy(&error) => {
                    tokio::time::sleep(Duration::from_millis(STREAM_POLL_MS)).await;
                    continue;
                }
                Err(_) => break, // session deleted
            };
            if let Some(path) = path {
                if current.as_ref() != Some(&path) {
                    // First sighting of an existing event file: skip its
                    // history. A rotated path (resumed/rotated Claude session)
                    // is all new — read it from the top.
                    tail = if current.is_none() {
                        EventTail::end_of(&path)
                    } else {
                        EventTail::default()
                    };
                    current = Some(path.clone());
                }
                for ev in tail.read_new(&path) {
                    let data = serde_json::to_string(&ev).unwrap_or_default();
                    yield Ok(Event::default().event("message").data(data));
                }
            }
            tokio::time::sleep(Duration::from_millis(STREAM_POLL_MS)).await;
        }
    };
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use axum::Router;
    use baude_core::removal::{RemovalError, RemovalTarget, RowKey};
    use baude_core::repository::CheckoutKey;
    use baude_core::testing::FixtureRoot;
    use baude_core::workspace::Workspace;
    use std::path::PathBuf;

    use crate::manager::{Manager, Shared};

    /// The minimal API isolation owner: a unique synthetic root, the redirect
    /// that pins every resolved path inside it, and the literal workspace
    /// identity resolved under that root. For router cases that need no
    /// repository fixture — they still reach `workspace::active()` through the
    /// handlers.
    ///
    /// `pub(super)` so the sibling `pty_ws_tests` module can own one too: the
    /// websocket case drives the same handlers over a real socket and reaches
    /// the same ambient config reads.
    pub(super) struct ApiScope {
        /// Struct fields drop in declaration order, so the identity is restored
        /// while its own root is still installed, and the root directory is
        /// removed only after both redirects are restored.
        _identity: baude_core::testing::TestRedirect,
        _redirect: baude_core::testing::TestRedirect,
        _root: baude_core::testing::FixtureRoot,
    }

    #[must_use = "the returned ApiScope owns this case's root and identity; bind it to a named \
                  local that outlives every handler await"]
    pub(super) fn api_scope(label: &str) -> ApiScope {
        let root = baude_core::testing::FixtureRoot::new(&format!("bauded-scope-{label}"));
        let redirect = baude_core::testing::TestRedirect::new(&root);
        let identity = baude_core::workspace::override_for_test(
            &baude_core::persist::Config {
                workspace: Some(label.to_string()),
                ..baude_core::persist::Config::default()
            },
            None,
        );
        ApiScope {
            _identity: identity,
            _redirect: redirect,
            _root: root,
        }
    }

    /// The router together with the scope that isolates it.
    ///
    /// Every handler resolves the active workspace and names its state file
    /// from it, so the scope must be retained for the whole test body —
    /// including across every `await`, which is where session creation reaches
    /// managed worktree allocation. Returning the bare router would compile and
    /// run the case against the developer's real workspace and data dir.
    #[must_use = "the leading ApiScope isolates this router; bind it to a named local that \
                  outlives every handler await"]
    fn app() -> (ApiScope, axum::Router) {
        let scope = api_scope("router");
        let router = super::router(Arc::new(Mutex::new(Manager::new(
            "sh -c 'sleep 30'".into(),
            false,
        ))));
        (scope, router)
    }

    async fn body_json(res: axum::response::Response) -> serde_json::Value {
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn get(path: &str) -> Request<Body> {
        Request::get(path).body(Body::empty()).unwrap()
    }

    fn post_json(path: &str, json: &str) -> Request<Body> {
        Request::post(path)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json.to_string()))
            .unwrap()
    }

    /// Run git in `repo`, asserting success. Output is captured and shown
    /// only on failure: an inherited stdout lands in the middle of libtest's
    /// own `test name ... ok` line and splits it across lines.
    fn git(repo: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?} exited {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A real repository with one commit under `root`, with no redirect of its
    /// own: for a test that already holds a scope and needs a path git reports
    /// as a repository, so the admitted row is a checkout.
    fn committed_repo(root: &Path) -> PathBuf {
        let repo = root.join("repo");
        baude_core::testing::committed_repo(&repo, &FIXTURE_REPO);
        repo
    }

    /// The one-commit repository [`committed_repo`] and
    /// [`initialized_repo_in_workspace`] build: `file` committed on `main`.
    const FIXTURE_REPO: baude_core::testing::CommittedRepo<'static> =
        baude_core::testing::CommittedRepo {
            branch: Some("main"),
            file: "file",
            contents: b"one",
            name: "Test",
            email: "test@example.com",
            message: "initial",
        };

    /// A fixture repository together with the redirect that contains it.
    ///
    /// The redirect is thread-local and drops with this value, so the owner must
    /// be held in a NAMED binding for the whole test body — including across
    /// every handler `await`, since that is where session creation reaches
    /// managed worktree allocation. Returning a bare `TestRedirect` from the
    /// helper, or letting the owner live only as a temporary, would compile and
    /// leave the fixture running completely unredirected (issue #72).
    struct FixtureRepo {
        repo: std::path::PathBuf,
        /// Struct fields drop in DECLARATION order, the reverse of locals, so
        /// the identity scope is declared before the root redirect and is
        /// therefore restored while its own root is still installed — mirroring
        /// the acquisition order in `initialized_repo_in_workspace` (root
        /// first, identity second).
        _identity: baude_core::testing::TestRedirect,
        _redirect: baude_core::testing::TestRedirect,
    }

    impl FixtureRepo {
        fn path(&self) -> &Path {
            &self.repo
        }
    }

    /// The default fixture identity is the literal `claude` workspace, which is
    /// exactly the identity these tests were written against and the one the
    /// `persist_at_for_test` call sites pair their state with. It is a literal,
    /// never the developer's configured workspace.
    #[must_use = "the returned FixtureRepo owns the redirect that contains this fixture; bind it \
                  to a named local that outlives every handler await"]
    fn initialized_repo(root: &Path, name: &str) -> FixtureRepo {
        initialized_repo_in_workspace(root, name, "claude")
    }

    /// The same fixture under an explicitly chosen literal workspace, for cases
    /// that need two fixtures to be distinguishable by identity alone.
    #[must_use = "the returned FixtureRepo owns the redirect that contains this fixture; bind it \
                  to a named local that outlives every handler await"]
    fn initialized_repo_in_workspace(root: &Path, name: &str, workspace: &str) -> FixtureRepo {
        // Contain managed worktree allocation (issue #72): every API test that
        // restarts or activates a session can reach worktree creation.
        let redirect = baude_core::testing::TestRedirect::new(root);
        // Identity second, under the root just installed. Held by the returned
        // owner so it survives every handler `await`, which is where session
        // creation reaches managed worktree allocation.
        let identity = baude_core::workspace::override_for_test(
            &baude_core::persist::Config {
                workspace: Some(workspace.to_string()),
                ..baude_core::persist::Config::default()
            },
            None,
        );
        let repo = root.join(name);
        baude_core::testing::committed_repo(&repo, &FIXTURE_REPO);
        FixtureRepo {
            repo,
            _identity: identity,
            _redirect: redirect,
        }
    }

    /// Owner-only workspace-identity isolation.
    ///
    /// These cases resolve identity and compose managed paths only: no router
    /// is driven, no Manager is created, no PTY is spawned. Session workers are
    /// not isolated until plan 08.
    mod fixture_identity_isolation {
        use super::*;
        use std::sync::Barrier;

        /// Two API fixtures built on two threads under two explicit literal
        /// workspaces keep independent identities and managed paths after their
        /// helpers returned.
        #[test]
        fn concurrent_api_fixtures_keep_independent_identities() {
            let barrier = Arc::new(Barrier::new(2));
            let mut threads = Vec::new();
            for workspace in ["api-identity-alpha", "api-identity-beta"] {
                let barrier = Arc::clone(&barrier);
                threads.push(std::thread::spawn(move || {
                    let root = FixtureRoot::new(&format!("bauded-{workspace}"));
                    let fixture = initialized_repo_in_workspace(&root, "repo", workspace);
                    barrier.wait();
                    let resolved = baude_core::workspace::active().name.clone();
                    let managed = baude_core::git::managed_default_worktree_path("7", 11);
                    barrier.wait();
                    assert_eq!(resolved, workspace);
                    assert!(
                        managed.starts_with(&root),
                        "{} escaped the fixture root {}",
                        managed.display(),
                        root.display()
                    );
                    assert!(
                        managed
                            .components()
                            .any(|c| c.as_os_str() == std::ffi::OsStr::new(workspace)),
                        "{} does not carry the fixture's own workspace {workspace}",
                        managed.display()
                    );
                    assert!(fixture.path().exists());
                    drop(fixture);
                }));
            }
            for thread in threads {
                thread.join().expect("identity thread panicked");
            }
        }

        /// An override-free thread cannot inherit a live API fixture identity.
        #[test]
        fn an_override_free_probe_cannot_inherit_a_fixture_identity() {
            let root = FixtureRoot::new("bauded-identity-escape");
            let _fixture = initialized_repo(&root, "repo");
            let probe = std::thread::spawn(|| baude_core::workspace::active().name.clone()).join();
            let payload = probe.expect_err("an override-free reader must not resolve an identity");
            let message = payload
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| payload.downcast_ref::<&str>().copied())
                .unwrap_or_default()
                .to_string();
            assert!(
                message.contains(baude_core::workspace::IDENTITY_ESCAPE_PANIC_MARKER),
                "expected the identity-escape panic, got {message:?}"
            );
        }
    }

    /// Requires a caller-owned isolation scope established BEFORE the call:
    /// the manager it returns polls session metadata through
    /// `backend::active()` and names its state file from `workspace::active()`.
    /// Every caller already binds an `initialized_repo` owner first; this
    /// assertion is what keeps the next one from forgetting.
    fn exited_tracked_manager(repo: &Path) -> (crate::manager::Shared, u64) {
        assert!(
            baude_core::testing::workspace_override().is_some(),
            "exited_tracked_manager requires a caller-owned isolation scope: bind an \
             initialized_repo (or api_scope) owner before calling it"
        );
        let state = Arc::new(Mutex::new(Manager::new("true".into(), false)));
        let id = crate::manager::lock(&state)
            .create(repo.to_str().unwrap(), None, None)
            .unwrap()
            .id;
        crate::manager::lock(&state).track_runtime_for_test(id);
        let deadline = Instant::now() + Duration::from_secs(10);
        while crate::manager::lock(&state).info(id).unwrap().status != "exited" {
            assert!(Instant::now() < deadline, "stub never exited");
            std::thread::sleep(Duration::from_millis(50));
        }
        (state, id)
    }

    #[tokio::test]
    async fn list_starts_empty() {
        let (_scope, router) = app();
        let res = router.oneshot(get("/sessions")).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(body_json(res).await, serde_json::json!([]));
    }

    #[tokio::test]
    async fn flat_session_api_remains_a_non_hierarchical_compatibility_projection() {
        let root = FixtureRoot::new("bauded-flat-api-compatibility");
        let fixture = initialized_repo(&root, "repo");
        let repo = fixture.path().canonicalize().unwrap();
        let workspace = baude_core::workspace::resolve(
            Some("claude"),
            None,
            &baude_core::persist::Config::default(),
            |_| {},
        );
        let state = Arc::new(Mutex::new(Manager::new("sh -c 'sleep 30'".into(), true)));
        crate::manager::lock(&state).persist_at_for_test(&root, &workspace, None);
        let app = super::router(Arc::clone(&state));

        let create = app
            .clone()
            .oneshot(post_json(
                "/sessions",
                &serde_json::json!({ "repo": repo, "name": "flat-main" }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(create.status(), StatusCode::CREATED);
        let created = body_json(create).await;
        let id = created["id"].as_u64().unwrap();

        let listed = app.clone().oneshot(get("/sessions")).await.unwrap();
        assert_eq!(listed.status(), StatusCode::OK);
        let listed = body_json(listed).await;
        let rows = listed.as_array().expect("flat SessionInfo array");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["id"], id);
        for forbidden in [
            "repository",
            "repository_key",
            "checkout",
            "checkout_key",
            "parent",
            "children",
            "hierarchy",
            "worktrees",
        ] {
            assert!(rows[0].get(forbidden).is_none(), "unexpected {forbidden}");
        }

        for request in [
            get("/repositories"),
            get(&format!("/sessions/{id}/children")),
            Request::delete(format!("/sessions/{id}/remove-worktree"))
                .body(Body::empty())
                .unwrap(),
            Request::delete(format!("/worktrees/{id}"))
                .body(Body::empty())
                .unwrap(),
        ] {
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            assert!(crate::manager::lock(&state).info(id).is_some());
        }

        let _reapers = crate::manager::lock(&state).runtime_reapers_for_test();
        let deleted = app
            .clone()
            .oneshot(
                Request::delete(format!("/sessions/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            body_json(app.clone().oneshot(get("/sessions")).await.unwrap()).await,
            serde_json::json!([])
        );

        let retained =
            baude_core::persist::load_current_at(&root, &workspace.state_file("daemon-state"))
                .unwrap()
                .state;
        assert_eq!(retained.repositories.len(), 1);
        assert_eq!(retained.checkouts.len(), 1);
        assert!(!retained.checkouts[0].active_intent());
        assert_eq!(retained.checkouts[0].observed_path.to_path_buf(), repo);
        assert!(repo.join("file").is_file());
        let inventory = baude_core::git::discover_repository(&repo).unwrap();
        assert_eq!(inventory.worktrees.len(), 1);
        assert_eq!(inventory.worktrees[0].path, repo);
        assert!(Command::new("git")
            .args(["show-ref", "--verify", "--quiet", "--", "refs/heads/main"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success());

        crate::manager::lock(&state).kill_all_and_reap_for_test();
    }

    #[tokio::test]
    async fn unknown_session_is_404() {
        let (_scope, app) = app();
        for req in [
            get("/sessions/9"),
            get("/sessions/9/messages"),
            get("/sessions/9/screen"),
            Request::delete("/sessions/9").body(Body::empty()).unwrap(),
            post_json("/sessions/9/interrupt", ""),
            post_json("/sessions/9/restart", ""),
            post_json("/sessions/9/archive", ""),
            post_json("/sessions/9/unarchive", ""),
            post_json("/sessions/9/keys", r#"{"keys":["enter"]}"#),
        ] {
            let res = app.clone().oneshot(req).await.unwrap();
            assert_eq!(res.status(), StatusCode::NOT_FOUND, "{:?}", res);
        }
    }

    #[tokio::test]
    async fn bad_requests_are_400() {
        let (_scope, app) = app();
        let res = app
            .clone()
            .oneshot(post_json("/sessions", r#"{"repo":"/nonexistent-xyz"}"#))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        let res = app
            .clone()
            .oneshot(post_json("/sessions/9/messages", r#"{"text":"  "}"#))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        let res = app
            .oneshot(post_json("/sessions/9/keys", r#"{"keys":[]}"#))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    }

    /// Assert a mutation's status and carry the response body into the
    /// failure message. A bare status comparison hides which error the handler
    /// mapped: `delete_session` turns every `MutationError::Domain` into 404,
    /// so "404" alone cannot distinguish a missing session from a failed
    /// runtime teardown.
    async fn assert_status(
        response: axum::response::Response,
        expected: StatusCode,
        leg: &str,
        failure: &baude_core::persist::AtomicFailure,
    ) {
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(
            status,
            expected,
            "{leg} under {failure:?}: body={}",
            String::from_utf8_lossy(&body)
        );
    }

    #[tokio::test]
    async fn real_atomic_persistence_failures_are_503_for_every_mutation() {
        use baude_core::persist::{self, AtomicFailure};

        // Declared first so it drops last: every `Manager::new` below reads
        // config ambiently even though the state roots are passed explicitly.
        let _scope = api_scope("atomic-persistence");

        for (failure, committed) in [
            (AtomicFailure::Rename, false),
            (AtomicFailure::DirectorySync, true),
        ] {
            let suffix = format!("{failure:?}");
            let workspace = baude_core::workspace::resolve(
                Some("claude"),
                None,
                &persist::Config::default(),
                |_| {},
            );

            let create_root = FixtureRoot::new(&format!("bauded-api-create-{suffix}"));
            let create_state = Arc::new(Mutex::new(Manager::new("sh -c 'sleep 30'".into(), true)));
            crate::manager::lock(&create_state).persist_at_for_test(
                &create_root,
                &workspace,
                Some(failure),
            );
            let create_repo = committed_repo(&create_root);
            let response = super::router(Arc::clone(&create_state))
                .oneshot(post_json(
                    "/sessions",
                    &serde_json::json!({ "repo": create_repo }).to_string(),
                ))
                .await
                .unwrap();
            assert_status(
                response,
                StatusCode::SERVICE_UNAVAILABLE,
                "POST /sessions",
                &failure,
            )
            .await;
            assert!(crate::manager::lock(&create_state).list().is_empty());
            let create_file = create_root.join(workspace.state_file("daemon-state"));
            assert_eq!(create_file.exists(), committed);
            if committed {
                assert_eq!(
                    persist::load_current_at(&create_root, &workspace.state_file("daemon-state"))
                        .unwrap()
                        .state
                        .checkouts
                        .len(),
                    1
                );
            }

            let delete_root = FixtureRoot::new(&format!("bauded-api-delete-{suffix}"));
            let delete_state = Arc::new(Mutex::new(Manager::new("sh -c 'sleep 30'".into(), true)));
            let delete_id = {
                let mut manager = crate::manager::lock(&delete_state);
                manager.persist_at_for_test(&delete_root, &workspace, None);
                let repo = committed_repo(&delete_root);
                let id = manager
                    .create(repo.to_str().unwrap(), None, None)
                    .unwrap()
                    .id;
                manager.persist_at_for_test(&delete_root, &workspace, Some(failure));
                id
            };
            let _delete_reapers = crate::manager::lock(&delete_state).runtime_reapers_for_test();
            let response = super::router(Arc::clone(&delete_state))
                .oneshot(
                    Request::delete(format!("/sessions/{delete_id}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_status(
                response,
                StatusCode::SERVICE_UNAVAILABLE,
                "DELETE /sessions/{id}",
                &failure,
            )
            .await;
            assert_eq!(
                crate::manager::lock(&delete_state)
                    .info(delete_id)
                    .is_none(),
                committed
            );
            let retained =
                persist::load_current_at(&delete_root, &workspace.state_file("daemon-state"))
                    .unwrap()
                    .state;
            assert_eq!(retained.repositories.len(), 1);
            assert_eq!(retained.checkouts.len(), 1);
            assert_eq!(retained.checkouts[0].active_intent(), !committed);

            let archive_root = FixtureRoot::new(&format!("bauded-api-archive-{suffix}"));
            let archive_state = Arc::new(Mutex::new(Manager::new("sh -c 'sleep 30'".into(), true)));
            let archive_id = {
                let mut manager = crate::manager::lock(&archive_state);
                manager.persist_at_for_test(&archive_root, &workspace, None);
                let repo = committed_repo(&archive_root);
                let id = manager
                    .create(repo.to_str().unwrap(), None, None)
                    .unwrap()
                    .id;
                manager.persist_at_for_test(&archive_root, &workspace, Some(failure));
                id
            };
            let response = super::router(Arc::clone(&archive_state))
                .oneshot(post_json(&format!("/sessions/{archive_id}/archive"), ""))
                .await
                .unwrap();
            assert_status(
                response,
                StatusCode::SERVICE_UNAVAILABLE,
                "POST /sessions/{id}/archive",
                &failure,
            )
            .await;
            assert_eq!(
                crate::manager::lock(&archive_state)
                    .info(archive_id)
                    .unwrap()
                    .archived,
                committed
            );
            assert_eq!(
                persist::load_current_at(&archive_root, &workspace.state_file("daemon-state"))
                    .unwrap()
                    .state
                    .checkouts[0]
                    .session
                    .archived,
                committed
            );

            let restart_root = FixtureRoot::new(&format!("bauded-api-restart-{suffix}"));
            let restart_fixture = initialized_repo(&restart_root, "repo");
            let repo = restart_fixture.path().to_path_buf();
            let restart_state = Arc::new(Mutex::new(Manager::new("true".into(), true)));
            let restart_id = {
                let mut manager = crate::manager::lock(&restart_state);
                manager.persist_at_for_test(&restart_root, &workspace, None);
                manager
                    .create(repo.to_str().unwrap(), None, None)
                    .unwrap()
                    .id
            };
            let deadline = Instant::now() + Duration::from_secs(10);
            while crate::manager::lock(&restart_state)
                .info(restart_id)
                .unwrap()
                .status
                != "exited"
            {
                assert!(Instant::now() < deadline, "stub never exited");
                std::thread::sleep(Duration::from_millis(50));
            }
            crate::manager::lock(&restart_state).persist_at_for_test(
                &restart_root,
                &workspace,
                Some(failure),
            );
            let _restart_reapers = crate::manager::lock(&restart_state).runtime_reapers_for_test();
            let response = super::router(Arc::clone(&restart_state))
                .oneshot(post_json(&format!("/sessions/{restart_id}/restart"), ""))
                .await
                .unwrap();
            assert_status(
                response,
                StatusCode::SERVICE_UNAVAILABLE,
                "POST /sessions/{id}/restart",
                &failure,
            )
            .await;
            assert_eq!(
                crate::manager::lock(&restart_state)
                    .info(restart_id)
                    .unwrap()
                    .status,
                "exited"
            );

            for state in [&create_state, &delete_state, &archive_state, &restart_state] {
                crate::manager::lock(state).kill_all_and_reap_for_test();
            }
        }
    }

    /// A runtime that will not stop is a server failure, not "no such
    /// session". Before SQ-6 `remove` classified teardown errors as
    /// `MutationError::Domain`, which `delete_session` reports as 404 — the
    /// exact status of the macOS CI flake in the atomic-persistence test.
    #[tokio::test]
    async fn delete_teardown_failure_is_500_and_unknown_id_stays_404() {
        use baude_core::persist;

        let _scope = api_scope("delete-teardown-failure");
        let workspace = baude_core::workspace::resolve(
            Some("claude"),
            None,
            &persist::Config::default(),
            |_| {},
        );
        let root = FixtureRoot::new("bauded-api-delete-teardown");
        let state = Arc::new(Mutex::new(Manager::new("sh -c 'sleep 30'".into(), true)));
        let id = {
            let mut manager = crate::manager::lock(&state);
            manager.persist_at_for_test(&root, &workspace, None);
            let repo = committed_repo(&root);
            let id = manager
                .create(repo.to_str().unwrap(), None, None)
                .unwrap()
                .id;
            manager.fail_next_agent_teardown_for_test(id, "agent stop refused once");
            id
        };
        let _reapers = crate::manager::lock(&state).runtime_reapers_for_test();
        let delete = |id: u64| {
            super::router(Arc::clone(&state)).oneshot(
                Request::delete(format!("/sessions/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
        };

        let response = delete(id).await.unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let body = String::from_utf8_lossy(&body);
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "body={body}");
        assert!(body.contains("agent stop refused once"), "body={body}");
        assert!(
            crate::manager::lock(&state).info(id).is_some(),
            "a failed teardown must keep the session"
        );

        // The failure is retryable: the next DELETE stops it for real.
        assert_eq!(delete(id).await.unwrap().status(), StatusCode::NO_CONTENT);
        // A genuinely unknown id is still 404.
        assert_eq!(delete(id).await.unwrap().status(), StatusCode::NOT_FOUND);

        crate::manager::lock(&state).kill_all_and_reap_for_test();
    }

    /// End a fixture runtime the way a crashed agent does, by signalling its
    /// process from outside, and wait until the daemon reports the session
    /// as exited. Restart refuses a session whose agent is still running, so
    /// a restart test over a live fixture would get its 409 for that reason
    /// and prove nothing about the branch.
    async fn exit_fixture_runtime(fixture: &TwoCheckoutFixture, id: u64, key: CheckoutKey) {
        let report = preview_report(&fixture.app, key).await;
        let pid = previewed_agent_pid(&report, key);
        assert!(Command::new("kill")
            .arg(pid.to_string())
            .status()
            .unwrap()
            .success());
        let deadline = Instant::now() + Duration::from_secs(10);
        while crate::manager::lock(&fixture.shared)
            .info(id)
            .unwrap()
            .status
            != "exited"
        {
            assert!(
                Instant::now() < deadline,
                "runtime {pid} never read as exited"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// A managed worktree row is pinned to its branch, so a restart after a
    /// real branch switch in that worktree is refused and nothing moves.
    /// Until 21-09 this ran on a main checkout, which the daemon mis-roled as
    /// `managed_branch`; the subject is now a row that is pinned by design.
    #[tokio::test]
    async fn restart_api_refuses_checkout_branch_change() {
        let fixture = removal_fixture_two_checkouts("restart-pinned").await;
        let app = &fixture.app;
        let stored = crate::manager::lock(&fixture.shared)
            .stored_observed_branch_for_test(fixture.worktree_key);
        exit_fixture_runtime(&fixture, fixture.worktree_id, fixture.worktree_key).await;
        git(&fixture.worktree_path, &["checkout", "-b", "changed"]);
        let before = rows_body(app).await["repositories"][0]["checkouts"].clone();

        let (status, body) = removal_call(
            app,
            &format!("/sessions/{}/restart", fixture.worktree_id),
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "body={body}");
        assert!(
            !body.contains("still running"),
            "the refusal must be about the branch, not a live agent: {body}"
        );
        assert!(body.contains("BranchChanged"), "body={body}");

        // The refusal records the repository as unavailable, which is the
        // one thing allowed to move; both checkout rows read as they did.
        assert_eq!(rows_body(app).await["repositories"][0]["checkouts"], before);
        assert_eq!(
            crate::manager::lock(&fixture.shared)
                .stored_observed_branch_for_test(fixture.worktree_key),
            stored
        );
        assert_eq!(
            crate::manager::lock(&fixture.shared)
                .info(fixture.worktree_id)
                .unwrap()
                .status,
            "exited"
        );
        removal_teardown(&fixture.shared, &fixture.root);
    }

    /// A main checkout follows its branch: after a real `git switch` in the
    /// main checkout, restart is accepted and the stored observed branch is
    /// the new branch's full ref, read back from the fixture.
    #[tokio::test]
    async fn restart_api_follows_a_branch_switch_on_a_main_checkout() {
        let fixture = removal_fixture_two_checkouts("restart-follows").await;
        let main_path = fixture.repo.path().canonicalize().unwrap();
        let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        exit_fixture_runtime(&fixture, fixture.main_id, fixture.main_key).await;
        git(&main_path, &["switch", "-c", "changed"]);
        let expected = git_read(&main_path, &["symbolic-ref", "-q", "HEAD"])
            .expect("the main checkout sits on a branch");
        assert_ne!(
            crate::manager::lock(&fixture.shared).stored_observed_branch_for_test(fixture.main_key),
            Some(expected.clone()),
            "the switch must be something the daemon has not yet observed"
        );

        let (status, body) = removal_call(
            &fixture.app,
            &format!("/sessions/{}/restart", fixture.main_id),
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "body={body}");
        assert_eq!(
            crate::manager::lock(&fixture.shared).stored_observed_branch_for_test(fixture.main_key),
            Some(expected)
        );
        let rows = rows_body(&fixture.app).await;
        let main_row = rows_checkout_for_session(&rows, fixture.main_id);
        assert_eq!(main_row["role"], "main", "{rows}");
        removal_teardown(&fixture.shared, &fixture.root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn restart_api_refuses_replaced_repository_path() {
        use std::os::unix::fs::symlink;

        let root = FixtureRoot::new("bauded-api-restart-replaced");
        let fixture = initialized_repo(&root, "repo");
        let repo = fixture.path().to_path_buf();
        let replacement_fixture = initialized_repo(&root, "replacement");
        let replacement = replacement_fixture.path().to_path_buf();
        let (state, id) = exited_tracked_manager(&repo);
        std::fs::rename(&repo, root.join("original")).unwrap();
        symlink(&replacement, &repo).unwrap();

        let response = super::router(Arc::clone(&state))
            .oneshot(post_json(&format!("/sessions/{id}/restart"), ""))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_eq!(
            crate::manager::lock(&state).info(id).unwrap().status,
            "exited"
        );
    }

    #[tokio::test]
    async fn post_event_appends_and_404s_unknown() {
        use crate::manager::lock;

        let _scope = api_scope("post-event");
        let state = Arc::new(Mutex::new(Manager::new("sh -c 'sleep 30'".into(), false)));
        let id = lock(&state).create("/tmp", None, None).unwrap().id;
        // Pin a deterministic claude session_id so the /tmp path is isolated.
        let sid = format!("api-event-test-{}", std::process::id());
        let path = baude_core::hook::event_path(&sid);
        let _ = std::fs::remove_file(&path);
        {
            let mut m = lock(&state);
            m.session_id_for_test(id, &sid);
        }
        let app = super::router(Arc::clone(&state));

        // Known session: 204 and the line lands in the /tmp event file.
        let res = app
            .clone()
            .oneshot(
                Request::post(format!("/sessions/{id}/event"))
                    .body(Body::from(r#"{"schema":1,"event":"UserPromptSubmit"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NO_CONTENT);
        let contents = std::fs::read_to_string(&path).unwrap();
        assert!(contents.contains("UserPromptSubmit"), "got: {contents}");

        // Bogus id: 404, never 500.
        let res = app
            .oneshot(
                Request::post("/sessions/9999/event")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);

        let _ = std::fs::remove_file(&path);
        lock(&state).kill_all_and_reap_for_test();
    }

    #[tokio::test]
    async fn activity_returns_events_clamps_limit_and_404s_unknown() {
        use crate::manager::lock;

        let _scope = api_scope("activity-events");
        let state = Arc::new(Mutex::new(Manager::new("sh -c 'sleep 30'".into(), false)));
        let id = lock(&state).create("/tmp", None, None).unwrap().id;
        let sid = format!("api-activity-test-{}", std::process::id());
        let path = baude_core::hook::event_path(&sid);
        let _ = std::fs::remove_file(&path);
        // Seed a few events onto the on-disk file, then drive the ring.
        std::fs::write(
            &path,
            concat!(
                r#"{"event":"UserPromptSubmit","ts":1}"#,
                "\n",
                r#"{"event":"PostToolUse","tool":"Read","ts":2}"#,
                "\n",
                r#"{"event":"Stop","ts":3}"#,
                "\n",
            ),
        )
        .unwrap();
        {
            let mut m = lock(&state);
            m.session_id_for_test(id, &sid);
            m.poll_claude_meta_for_test(id);
        }
        let app = super::router(Arc::clone(&state));

        // Default: full recent set as a JSON array, newest at back.
        let res = app
            .clone()
            .oneshot(get(&format!("/sessions/{id}/activity")))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = body_json(res).await;
        let arr = body.as_array().unwrap();
        assert_eq!(arr.len(), 3);
        assert_eq!(arr.last().unwrap()["event"], "Stop");
        // PostToolUse carries `tool`; events without it omit the field.
        assert_eq!(arr[1]["tool"], "Read");

        // ?limit=1 returns exactly the newest event.
        let res = app
            .clone()
            .oneshot(get(&format!("/sessions/{id}/activity?limit=1")))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let arr = body_json(res).await;
        let arr = arr.as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["event"], "Stop");

        // An oversized ?limit is clamped (no 500, no oversized response).
        let res = app
            .clone()
            .oneshot(get(&format!("/sessions/{id}/activity?limit=100000")))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(body_json(res).await.as_array().unwrap().len(), 3);

        // Unknown id → 404, never 500.
        let res = app
            .clone()
            .oneshot(get("/sessions/9999/activity"))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);

        let _ = std::fs::remove_file(&path);
        lock(&state).kill_all_and_reap_for_test();
    }

    #[tokio::test]
    async fn activity_stream_guards_known_and_unknown() {
        use crate::manager::lock;

        let _scope = api_scope("activity-stream");
        let state = Arc::new(Mutex::new(Manager::new("sh -c 'sleep 30'".into(), false)));
        let id = lock(&state).create("/tmp", None, None).unwrap().id;
        let app = super::router(Arc::clone(&state));

        // Known id: the route exists and returns an SSE stream (200 +
        // text/event-stream). A full live-tail assertion is covered by the
        // EventTail unit test; here we assert the route + content-type.
        let res = app
            .clone()
            .oneshot(get(&format!("/sessions/{id}/activity-stream")))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let ct = res.headers()[header::CONTENT_TYPE].to_str().unwrap();
        assert!(ct.starts_with("text/event-stream"), "got: {ct}");

        // Unknown id → 404 via the up-front event_path guard.
        let res = app
            .oneshot(get("/sessions/9999/activity-stream"))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);

        lock(&state).kill_all_and_reap_for_test();
    }

    #[tokio::test]
    async fn permission_get_post_round_trip_and_validation() {
        use crate::manager::{lock, PendingPermission};

        let _scope = api_scope("permission-round-trip");
        let state = Arc::new(Mutex::new(Manager::new("sh -c 'sleep 30'".into(), false)));
        let id = lock(&state).create("/tmp", None, None).unwrap().id;
        let app = super::router(Arc::clone(&state));

        // No pending yet -> GET returns null (200).
        let res = app
            .clone()
            .oneshot(get(&format!("/sessions/{id}/permission")))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(body_json(res).await, serde_json::Value::Null);

        // Set a pending request directly on the manager (the bridge POSTs it).
        {
            let mut m = lock(&state);
            m.set_pending(
                id,
                PendingPermission {
                    request_id: "r1".into(),
                    tool: "Bash".into(),
                    input: serde_json::json!({"command": "ls"}),
                    ts: 1,
                },
            )
            .unwrap();
        }

        // GET now returns the pending request as JSON.
        let res = app
            .clone()
            .oneshot(get(&format!("/sessions/{id}/permission")))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = body_json(res).await;
        assert_eq!(body["request_id"], "r1");
        assert_eq!(body["tool"], "Bash");
        assert!(body["decision"].is_null(), "no decision while pending");

        // Unknown decision -> 400, NEVER treated as allow.
        let res = app
            .clone()
            .oneshot(post_json(
                &format!("/sessions/{id}/permission"),
                r#"{"decision":"maybe"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        // The pending request is untouched by the rejected decision.
        let res = app
            .clone()
            .oneshot(get(&format!("/sessions/{id}/permission")))
            .await
            .unwrap();
        assert_eq!(body_json(res).await["request_id"], "r1");

        // Valid allow -> 202 and resolves.
        let res = app
            .clone()
            .oneshot(post_json(
                &format!("/sessions/{id}/permission"),
                r#"{"decision":"allow","scope":"session"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::ACCEPTED);

        // GET now exposes the decision for the bridge poll; pending is cleared.
        let res = app
            .clone()
            .oneshot(get(&format!("/sessions/{id}/permission")))
            .await
            .unwrap();
        let body = body_json(res).await;
        assert_eq!(body["decision"], "allow");

        // Unknown id -> 404 for both GET and POST, never 500.
        let res = app
            .clone()
            .oneshot(get("/sessions/9999/permission"))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        let res = app
            .oneshot(post_json(
                "/sessions/9999/permission",
                r#"{"decision":"deny"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);

        lock(&state).kill_all_and_reap_for_test();
    }

    #[tokio::test]
    async fn permission_post_deny_resolves_deny() {
        use crate::manager::{lock, PendingPermission};

        let _scope = api_scope("permission-deny");
        let state = Arc::new(Mutex::new(Manager::new("sh -c 'sleep 30'".into(), false)));
        let id = lock(&state).create("/tmp", None, None).unwrap().id;
        {
            let mut m = lock(&state);
            m.set_pending(
                id,
                PendingPermission {
                    request_id: "r9".into(),
                    tool: "Write".into(),
                    input: serde_json::json!({}),
                    ts: 1,
                },
            )
            .unwrap();
        }
        let app = super::router(Arc::clone(&state));
        let res = app
            .clone()
            .oneshot(post_json(
                &format!("/sessions/{id}/permission"),
                r#"{"decision":"deny"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::ACCEPTED);
        let res = app
            .oneshot(get(&format!("/sessions/{id}/permission")))
            .await
            .unwrap();
        assert_eq!(body_json(res).await["decision"], "deny");
        lock(&state).kill_all_and_reap_for_test();
    }

    /// WR-04: a decision that lands while a long-poll GET is in flight must wake
    /// the registered waiter promptly — the response returns with the decision
    /// well before the (generous) `wait` window would otherwise elapse. Because
    /// the `Notified` future is registered before the in-handler state re-read,
    /// the `notify_waiters()` fired by `resolve_pending` is delivered rather than
    /// dropped, so there is no missed-wakeup hang.
    #[tokio::test]
    async fn permission_long_poll_wakes_on_decision() {
        use std::time::{Duration, Instant};

        use crate::manager::{lock, PendingPermission};

        let _scope = api_scope("permission-long-poll");
        let state = Arc::new(Mutex::new(Manager::new("sh -c 'sleep 30'".into(), false)));
        let id = lock(&state).create("/tmp", None, None).unwrap().id;
        {
            let mut m = lock(&state);
            m.set_pending(
                id,
                PendingPermission {
                    request_id: "rw".into(),
                    tool: "Bash".into(),
                    input: serde_json::json!({}),
                    ts: 1,
                },
            )
            .unwrap();
        }
        let app = super::router(Arc::clone(&state));

        // Start the long-poll with a generous wait window (clamped to 30s in the
        // handler). If the wakeup were lost, this GET would block for ~the full
        // window; the assertion below proves it returns near-immediately.
        let poll = tokio::spawn({
            let app = app.clone();
            async move {
                let started = Instant::now();
                let res = app
                    .oneshot(get(&format!("/sessions/{id}/permission?wait=30")))
                    .await
                    .unwrap();
                (res, started.elapsed())
            }
        });

        // Give the handler a beat to register the waiter and reach the await,
        // then resolve the decision (the PWA → resolve path).
        tokio::time::sleep(Duration::from_millis(50)).await;
        app.clone()
            .oneshot(post_json(
                &format!("/sessions/{id}/permission"),
                r#"{"decision":"allow"}"#,
            ))
            .await
            .unwrap();

        let (res, elapsed) = poll.await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(body_json(res).await["decision"], "allow");
        // The long-poll must have woken promptly (well under the 30s window),
        // not blocked on a missed wakeup.
        assert!(
            elapsed < Duration::from_secs(5),
            "long-poll did not wake promptly on decision: took {elapsed:?}"
        );

        lock(&state).kill_all_and_reap_for_test();
    }

    #[tokio::test]
    async fn serves_the_pwa() {
        let (_scope, router) = app();
        let res = router.oneshot(get("/")).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let ct = res.headers()[header::CONTENT_TYPE].to_str().unwrap();
        assert!(ct.starts_with("text/html"));
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        assert!(std::str::from_utf8(&bytes).unwrap().contains("baude"));
    }

    #[tokio::test]
    async fn session_lifecycle_over_http() {
        // `app()` spelled out, so the case keeps the manager it needs to bind
        // a reaper before its own DELETE drops the runtime.
        let _scope = api_scope("router");
        let state: Shared = Arc::new(Mutex::new(Manager::new("sh -c 'sleep 30'".into(), false)));
        let app = super::router(Arc::clone(&state));
        // create
        let res = app
            .clone()
            .oneshot(post_json("/sessions", r#"{"repo":"/tmp","name":"t"}"#))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CREATED);
        let created = body_json(res).await;
        assert_eq!(created["name"], "t");
        let id = created["id"].as_u64().unwrap();

        // it lists, and the single-session endpoint agrees
        let res = app
            .clone()
            .oneshot(get(&format!("/sessions/{id}")))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        // message while the stub never registers → 409
        let res = app
            .clone()
            .oneshot(post_json(
                &format!("/sessions/{id}/messages"),
                r#"{"text":"hi"}"#,
            ))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CONFLICT);

        // keys + screen + interrupt work on a live PTY
        let res = app
            .clone()
            .oneshot(post_json(
                &format!("/sessions/{id}/keys"),
                r#"{"keys":["enter"]}"#,
            ))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::ACCEPTED);
        let res = app
            .clone()
            .oneshot(get(&format!("/sessions/{id}/screen")))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let shot = body_json(res).await;
        assert_eq!(shot["rows"], 40);
        let res = app
            .clone()
            .oneshot(post_json(&format!("/sessions/{id}/interrupt"), ""))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::ACCEPTED);

        // delete
        let _reapers = crate::manager::lock(&state).runtime_reapers_for_test();
        let res = app
            .clone()
            .oneshot(
                Request::delete(format!("/sessions/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NO_CONTENT);
        let res = app.oneshot(get("/sessions")).await.unwrap();
        assert_eq!(body_json(res).await, serde_json::json!([]));
    }

    #[tokio::test]
    async fn info_endpoint_includes_workspace_source() {
        let _scope = api_scope("info-test");
        let state = Arc::new(Mutex::new(Manager::new("claude".to_string(), true)));
        let app = super::router(Arc::clone(&state));

        // Test that /info includes workspace_source field
        let req = Request::builder().uri("/info").body(Body::empty()).unwrap();

        let response = app.clone().oneshot(req).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

        // Verify /info response includes required fields
        assert!(
            json["workspace"].is_string(),
            "workspace field must be a string"
        );
        assert!(
            json["backend"].is_string(),
            "backend field must be a string"
        );
        assert!(
            json["workspace_source"].is_string(),
            "workspace_source field must be a string"
        );
        assert!(
            json["version"].is_string(),
            "version field must be a string"
        );
        assert!(
            json["persistence"].is_object(),
            "persistence field must be an object"
        );

        // workspace_source should be one of the four valid source labels
        let source = json["workspace_source"].as_str().unwrap();
        assert!(
            ["explicit", "folder binding", "derived", "blank"].contains(&source),
            "workspace_source must be one of: explicit, folder binding, derived, blank (got: {})",
            source
        );
    }

    #[test]
    fn startup_timing_recorded_on_manager() {
        let _scope = api_scope("startup-timing");
        let manager = crate::manager::Manager::new("test".into(), false);
        // Manager should have a startup_timing field (even if empty for this test)
        assert_eq!(manager.startup_timing.total_ms, 0);
    }

    #[tokio::test]
    async fn info_reports_daemon_startup_ms() {
        let (_scope, app) = app();
        let request = Request::builder().uri("/info").body(Body::empty()).unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let body_bytes = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();

        // Check that startup_ms is present and is an object
        assert!(
            json["startup_ms"].is_object(),
            "startup_ms field must be an object"
        );

        // Check that it contains a total field
        assert!(
            json["startup_ms"]["total"].is_number(),
            "startup_ms.total field must be a number"
        );
    }

    /// The removal fixtures' agent command. The daemon appends a permission
    /// flag to every spawn, and a bare `sleep 30` rejects it and exits, so the
    /// runtime would be dead before any removal ran. The shell wrapper takes
    /// the appended argument as `$0` and keeps sleeping, which is the double
    /// the Docker smoke in `ci.yml` uses for the same reason.
    const REMOVAL_AGENT_CMD: &str = "sh -c \"sleep 30\"";

    /// Whether `pid` is a live process, asked of `ps` rather than inferred
    /// from a non-zero persisted pid.
    fn pid_is_alive(pid: u64) -> bool {
        Command::new("ps")
            .args(["-o", "pid=", "-p", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    }

    /// Poll until `pid` is gone, bounded at five seconds.
    fn wait_for_pid_gone(pid: u64) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if !pid_is_alive(pid) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// The setup every removal fixture shares: an isolated root, one
    /// initialized fixture repository, and a persisting daemon whose state
    /// file lives under that root. No session is admitted yet.
    fn removal_setup(label: &str) -> (FixtureRoot, FixtureRepo, Workspace, Shared, Router) {
        let root = removal_root(label);
        let fixture = initialized_repo(&root, "repo");
        let (workspace, shared, app) = removal_daemon(&root);
        (root, fixture, workspace, shared, app)
    }

    /// A fresh, empty, isolated root for one removal fixture, removed when the
    /// returned guard drops.
    fn removal_root(label: &str) -> FixtureRoot {
        FixtureRoot::new(&format!("bauded-removal-{label}"))
    }

    /// A persisting daemon whose state file lives under `root`, over
    /// whatever repositories the caller already built there. Requires the
    /// caller to hold a `FixtureRepo` for `root` first: the workspace is
    /// resolved under the identity scope that owner installed.
    fn removal_daemon(root: &Path) -> (Workspace, Shared, Router) {
        let workspace = baude_core::workspace::resolve(
            Some("claude"),
            None,
            &baude_core::persist::Config::default(),
            |_| {},
        );
        let shared: Shared = Arc::new(Mutex::new(Manager::new(REMOVAL_AGENT_CMD.into(), true)));
        crate::manager::lock(&shared).persist_at_for_test(root, &workspace, None);
        let app = super::router(Arc::clone(&shared));
        (workspace, shared, app)
    }

    /// One fixture repository whose main checkout carries a live runtime,
    /// behind a persisting daemon whose state file lives under the returned
    /// root. Returns the root, the fixture owner, the workspace, the shared
    /// manager, the router, the session id and the checkout key.
    #[must_use = "the returned FixtureRepo owns the redirect that contains this fixture; bind it \
                  to a named local that outlives every handler await"]
    async fn removal_fixture(
        label: &str,
    ) -> (
        FixtureRoot,
        FixtureRepo,
        Workspace,
        Shared,
        Router,
        u64,
        CheckoutKey,
    ) {
        let (root, fixture, workspace, shared, app) = removal_setup(label);
        let repo = fixture.path().canonicalize().unwrap();
        let (id, key, _) = admit_removal_session(&shared, &app, &repo, None).await;
        (root, fixture, workspace, shared, app, id, key)
    }

    /// One fixture repository with two checkouts, each owning a live runtime:
    /// the main checkout and a managed worktree on branch `topic`.
    struct TwoCheckoutFixture {
        repo: FixtureRepo,
        workspace: Workspace,
        shared: Shared,
        app: Router,
        main_id: u64,
        main_key: CheckoutKey,
        worktree_id: u64,
        worktree_key: CheckoutKey,
        worktree_path: PathBuf,
        /// Declared last so the directory goes after the redirects and the
        /// manager above it have dropped.
        root: FixtureRoot,
    }

    /// The two-checkout fixture, built on `removal_setup`. Both sessions are
    /// admitted by `POST /sessions` through the router, the worktree with
    /// `"worktree": "topic"`, and both runtimes are seen alive by `ps` before
    /// this returns.
    async fn removal_fixture_two_checkouts(label: &str) -> TwoCheckoutFixture {
        let (root, repo, workspace, shared, app) = removal_setup(label);
        // A managed worktree needs a repository default the daemon can
        // verify, which a bare `git init` cannot give. Stops at `push -u`,
        // the shape `gh repo create` leaves behind and the one the manager's
        // own worktree fixtures use, so admission is not helped by a
        // hand-written `refs/remotes/origin/HEAD`.
        push_to_bare_origin(&root, repo.path());
        let repo_path = repo.path().canonicalize().unwrap();
        let (main_id, main_key, _) = admit_removal_session(&shared, &app, &repo_path, None).await;
        let (worktree_id, worktree_key, worktree_info) =
            admit_removal_session(&shared, &app, &repo_path, Some("topic")).await;
        assert_ne!(main_key, worktree_key);
        let worktree_path = PathBuf::from(worktree_info["cwd"].as_str().unwrap());
        assert!(worktree_path.is_dir(), "{}", worktree_path.display());
        assert_ne!(worktree_path.canonicalize().unwrap(), repo_path);
        for key in [main_key, worktree_key] {
            let report = preview_report(&app, key).await;
            let agent_pid = previewed_agent_pid(&report, key);
            assert!(
                pid_is_alive(agent_pid),
                "runtime {agent_pid} must be live before the fixture is handed out"
            );
        }
        TwoCheckoutFixture {
            root,
            repo,
            workspace,
            shared,
            app,
            main_id,
            main_key,
            worktree_id,
            worktree_key,
            worktree_path,
        }
    }

    /// Give `repo` a real bare `origin` under `root` and push `main` to it
    /// with upstream tracking.
    fn push_to_bare_origin(root: &Path, repo: &Path) {
        let origin = root.join("origin.git");
        std::fs::create_dir_all(&origin).unwrap();
        git(&origin, &["init", "--bare", "-b", "main"]);
        git(repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
        git(repo, &["push", "-u", "origin", "main"]);
    }

    /// `POST /sessions` through the router, returning the created session id
    /// and the durable checkout key its runtime is registered under.
    async fn admit_removal_session(
        shared: &Shared,
        app: &Router,
        repo: &Path,
        worktree: Option<&str>,
    ) -> (u64, CheckoutKey, serde_json::Value) {
        let body = match worktree {
            Some(branch) => serde_json::json!({ "repo": repo, "worktree": branch }),
            None => serde_json::json!({ "repo": repo }),
        };
        let create = app
            .clone()
            .oneshot(post_json("/sessions", &body.to_string()))
            .await
            .unwrap();
        let status = create.status();
        let bytes = create.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(
            status,
            StatusCode::CREATED,
            "POST /sessions {body}: {}",
            String::from_utf8_lossy(&bytes)
        );
        let info: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let id = info["id"].as_u64().unwrap();
        let key = crate::manager::lock(shared)
            .checkout_key_for_runtime_for_test(id)
            .expect("a created session is registered under a checkout key");
        (id, key, info)
    }

    /// Preview `key` and execute the previewed report echoed verbatim.
    async fn execute_previewed(app: &Router, key: CheckoutKey) -> axum::response::Response {
        let report = preview_report(app, key).await;
        app.clone()
            .oneshot(post_json("/removals", &report.to_string()))
            .await
            .unwrap()
    }

    /// The state file a persisting removal fixture writes.
    fn removal_state_file(root: &Path, workspace: &Workspace) -> PathBuf {
        root.join(workspace.state_file("daemon-state"))
    }

    /// Stop every runtime the fixture still owns. The root itself is removed
    /// by its `FixtureRoot` when the fixture drops, also on panic.
    fn removal_teardown(shared: &Shared, _root: &Path) {
        crate::manager::lock(shared).kill_all_and_reap_for_test();
    }

    async fn preview_report(app: &Router, key: CheckoutKey) -> serde_json::Value {
        let preview = app
            .clone()
            .oneshot(post_json(
                "/removals/preview",
                &serde_json::json!({ "checkout": key }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(preview.status(), StatusCode::OK);
        body_json(preview).await
    }

    /// The agent pid a preview report names for `key`'s one live runtime.
    fn previewed_agent_pid(report: &serde_json::Value, key: CheckoutKey) -> u64 {
        let killed = report["runtimes_killed"].as_array().unwrap();
        assert_eq!(killed.len(), 1, "{report}");
        assert_eq!(killed[0]["row"], serde_json::json!({ "checkout": key }));
        let agent_pid = killed[0]["agent_pid"].as_u64().unwrap();
        assert_ne!(agent_pid, 0);
        agent_pid
    }

    /// What a window probe saw while removals were parked at the start of
    /// their slow stage.
    struct WindowProbe<T> {
        /// How many removals had entered the slow stage when the probe looked.
        entered: usize,
        /// Whether `try_lock` found the manager mutex free while the removals
        /// were parked, looking for up to a second. Only `WouldBlock` at
        /// every look counts as held.
        mutex_free: bool,
        /// The probe's own result, `None` unless every awaited removal entered
        /// and the mutex was free.
        outcome: Option<T>,
    }

    /// Releases the gate when dropped, so a probe that panics never leaves a
    /// removal waiting out its bound.
    struct ReleaseOnDrop(crate::manager::RemovalPauseForTest);

    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            self.0.release();
        }
    }

    /// Start a thread that waits until `entrants` removals are parked at
    /// `pause`, records whether the manager mutex is free, then, only if it
    /// is, runs `probe` on a current-thread runtime of its own, and finally
    /// releases the gate. The test thread's redirects are captured here and
    /// installed first on the thread. The removal itself is driven from the
    /// test body, so its handler captures the test thread's redirects too.
    ///
    /// Run this way, a removal that held the mutex across its slow stage
    /// cannot hang the test: the probe sees `WouldBlock`, skips its requests
    /// and releases the gate, and the test then fails on `mutex_free`.
    fn probe_slow_stage<T, F, Fut>(
        shared: &Shared,
        pause: &crate::manager::RemovalPauseForTest,
        entrants: usize,
        probe: F,
    ) -> std::thread::JoinHandle<WindowProbe<T>>
    where
        T: Send + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: std::future::Future<Output = T>,
    {
        let redirects = baude_core::testing::capture();
        let shared = Arc::clone(shared);
        let pause = pause.clone();
        std::thread::spawn(move || {
            let _redirect = baude_core::testing::TestRedirect::install(redirects);
            let release = ReleaseOnDrop(pause.clone());
            let all_entered = pause.wait_entered(entrants, Duration::from_secs(10));
            let entered = pause.entered();
            // Another request, such as an open stream's poll, can hold the
            // mutex for an instant, so the probe looks for up to a second. A
            // removal that held it across its slow stage, where it stays
            // parked until this thread releases it, holds it at every look.
            let looking = Instant::now() + Duration::from_secs(1);
            let mutex_free = loop {
                match shared.try_lock() {
                    Ok(_) | Err(std::sync::TryLockError::Poisoned(_)) => break true,
                    Err(std::sync::TryLockError::WouldBlock) if Instant::now() < looking => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(std::sync::TryLockError::WouldBlock) => break false,
                }
            };
            let outcome = (all_entered && mutex_free).then(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(probe())
            });
            drop(release);
            WindowProbe {
                entered,
                mutex_free,
                outcome,
            }
        })
    }

    /// One request made during a removal's slow stage.
    #[derive(Debug)]
    struct WindowRead {
        what: String,
        /// `None` when no answer came within two seconds.
        status: Option<StatusCode>,
        body: Vec<u8>,
        elapsed: Duration,
    }

    impl WindowRead {
        /// Pin the read to 200 within two seconds and return its body.
        fn served(&self) -> serde_json::Value {
            self.answered(StatusCode::OK);
            serde_json::from_slice(&self.body).unwrap()
        }

        /// Pin the request to `expected` within two seconds.
        fn answered(&self, expected: StatusCode) {
            assert_eq!(
                self.status,
                Some(expected),
                "22.1-10 window pin: {} during the slow stage: {self:?}, body {}",
                self.what,
                String::from_utf8_lossy(&self.body)
            );
            assert!(
                self.elapsed < Duration::from_secs(2),
                "22.1-10 window pin: {} took {:?} during the slow stage",
                self.what,
                self.elapsed
            );
        }
    }

    /// Two unrelated repositories under one root, the shape of
    /// `row_kinds_parent_removal_leaves_a_sibling_repository_untouched`: the
    /// fixture repository and `repo-sibling`, whose directory name extends
    /// it, each with a live main checkout session admitted through the
    /// router. Returns the root, the fixture owner, the workspace, the shared
    /// manager, the router, and the session id and checkout key of each.
    #[allow(clippy::type_complexity)]
    async fn two_repository_fixture(
        label: &str,
    ) -> (
        FixtureRoot,
        FixtureRepo,
        Workspace,
        Shared,
        Router,
        (u64, CheckoutKey),
        (u64, CheckoutKey),
    ) {
        let (root, fixture, workspace, shared, app) = removal_setup(label);
        let repo = fixture.path().canonicalize().unwrap();
        let sibling = sibling_repo(&root);
        let (first_id, first_key, _) = admit_removal_session(&shared, &app, &repo, None).await;
        let (second_id, second_key, _) = admit_removal_session(&shared, &app, &sibling, None).await;
        let rows = rows_body(&app).await;
        assert_eq!(rows["repositories"].as_array().unwrap().len(), 2, "{rows}");
        (
            root,
            fixture,
            workspace,
            shared,
            app,
            (first_id, first_key),
            (second_id, second_key),
        )
    }

    /// A `git init` repository named `repo-sibling` under `root`, beside the
    /// fixture repository whose name it extends, not admitted anywhere.
    fn sibling_repo(root: &Path) -> PathBuf {
        let sibling = root.join("repo-sibling");
        std::fs::create_dir_all(&sibling).unwrap();
        git(&sibling, &["init", "-b", "main"]);
        baude_core::testing::set_git_identity(&sibling, "Test", "test@example.com");
        std::fs::write(sibling.join("file"), b"one").unwrap();
        git(&sibling, &["add", "file"]);
        git(&sibling, &["commit", "-m", "initial"]);
        sibling.canonicalize().unwrap()
    }

    /// `GET /rows` of a manager restored fresh from the state file under
    /// `root`, its relaunched runtimes stopped and reaped before returning.
    fn restored_rows(root: &Path, workspace: &Workspace) -> serde_json::Value {
        let mut restored = Manager::new(REMOVAL_AGENT_CMD.into(), true);
        restored.restore_at(root, workspace);
        let rows = serde_json::to_value(restored.rows()).unwrap();
        restored.kill_all_and_reap_for_test();
        rows
    }

    /// Send `request` under a two-second bound, timing it.
    async fn window_request(app: &Router, what: &str, request: Request<Body>) -> WindowRead {
        let started = Instant::now();
        let answered = tokio::time::timeout(Duration::from_secs(2), async {
            let response = app.clone().oneshot(request).await.unwrap();
            let status = response.status();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            (status, bytes.to_vec())
        })
        .await;
        let elapsed = started.elapsed();
        let (status, body) = match answered {
            Ok((status, body)) => (Some(status), body),
            Err(_) => (None, Vec::new()),
        };
        WindowRead {
            what: what.to_string(),
            status,
            body,
            elapsed,
        }
    }

    /// WR-06: while a removal is parked between prepare and the kill, the
    /// manager mutex is free and other requests are served. The window is
    /// observed from another thread, not raced: the probe looks only after
    /// the removal reported that it entered its slow stage, and the removal
    /// moves on only once the probe released it.
    #[tokio::test]
    async fn removals_serve_other_requests_during_the_slow_stage() {
        let (root, _fixture, _workspace, shared, app, _id, key) =
            removal_fixture("window-serve").await;
        let report = preview_report(&app, key).await;
        let agent_pid = previewed_agent_pid(&report, key);
        assert!(pid_is_alive(agent_pid));

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let pause = crate::manager::lock(&shared).pause_removals_for_test();
        let probe_app = app.clone();
        let probe = probe_slow_stage(&shared, &pause, 1, move || async move {
            let rows = window_request(&probe_app, "GET /rows", get("/rows")).await;
            let sessions = window_request(&probe_app, "GET /sessions", get("/sessions")).await;
            let info = window_request(&probe_app, "GET /info", get("/info")).await;
            (rows, sessions, info)
        });
        let executed = app
            .clone()
            .oneshot(post_json("/removals", &report.to_string()))
            .await
            .unwrap();
        let window = probe.join().expect("the probe thread");

        assert_eq!(window.entered, 1, "the removal reached its slow stage");
        assert!(
            window.mutex_free,
            "22.1-10 WR-06 pin: the manager mutex was held while the removal was in its slow stage"
        );
        let (rows, sessions, info) = window.outcome.expect("the probe ran");
        let rows = rows.served();
        assert!(
            rows_checkout(&rows, key).is_some(),
            "the doomed checkout is listed until the commit: {rows}"
        );
        sessions.served();
        info.served();

        assert_eq!(executed.status(), StatusCode::OK);
        let executed = body_json(executed).await;
        assert_eq!(
            executed["rows_removed"],
            serde_json::json!([{ "checkout": key }])
        );
        assert!(
            wait_for_pid_gone(agent_pid),
            "the removed runtime's agent process is still alive"
        );
        assert!(!pause.timed_out(), "the removal waited out its pause bound");

        removal_teardown(&shared, &root);
    }

    /// T-22.1-38: `GET /rows` during the window shows the doomed row exactly
    /// as before the removal, live metadata included, though its session is
    /// out of the registry; after the commit the row is gone.
    #[tokio::test]
    async fn removals_rows_shape_is_stable_during_the_slow_stage() {
        let (root, _fixture, _workspace, shared, app, id, key) =
            removal_fixture("window-shape").await;
        let archived = app
            .clone()
            .oneshot(post_json(&format!("/sessions/{id}/archive"), ""))
            .await
            .unwrap();
        assert_eq!(archived.status(), StatusCode::NO_CONTENT);
        let before = rows_checkout(&rows_body(&app).await, key).expect("the row before");
        assert_eq!(before["archived"], true, "{before}");
        assert_eq!(before["session_id"], id, "{before}");
        let report = preview_report(&app, key).await;

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let pause = crate::manager::lock(&shared).pause_removals_for_test();
        let probe_app = app.clone();
        let probe = probe_slow_stage(&shared, &pause, 1, move || async move {
            window_request(&probe_app, "GET /rows", get("/rows")).await
        });
        let executed = app
            .clone()
            .oneshot(post_json("/removals", &report.to_string()))
            .await
            .unwrap();
        let window = probe.join().expect("the probe thread");

        assert!(window.mutex_free, "the mutex was held in the slow stage");
        let rows = window.outcome.expect("the probe ran").served();
        let during = rows_checkout(&rows, key).expect("the doomed row is listed until the commit");
        assert_eq!(
            during["archived"], true,
            "22.1-10 shape pin: the doomed row read as un-archived during the slow stage: {during}"
        );
        assert_eq!(during["session_id"], id, "{during}");
        assert_eq!(
            during, before,
            "the doomed row changed shape during the window"
        );

        assert_eq!(executed.status(), StatusCode::OK);
        assert!(rows_checkout(&rows_body(&app).await, key).is_none());
        assert!(!pause.timed_out(), "the removal waited out its pause bound");

        removal_teardown(&shared, &root);
    }

    /// T-22.1-39: the commit saves the survivors' live metadata as it is at
    /// commit time. A session in another repository archived while the
    /// removal is in its slow stage stays archived in the state file.
    #[tokio::test]
    async fn removals_metadata_changed_during_the_slow_stage_is_saved() {
        let (root, _fixture, workspace, shared, app, (_, doomed), (survivor_id, survivor)) =
            two_repository_fixture("window-metadata").await;
        let report = preview_report(&app, doomed).await;

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let pause = crate::manager::lock(&shared).pause_removals_for_test();
        let probe_app = app.clone();
        let probe = probe_slow_stage(&shared, &pause, 1, move || async move {
            window_request(
                &probe_app,
                "POST archive of the other repository's session",
                post_json(&format!("/sessions/{survivor_id}/archive"), ""),
            )
            .await
        });
        let executed = app
            .clone()
            .oneshot(post_json("/removals", &report.to_string()))
            .await
            .unwrap();
        let window = probe.join().expect("the probe thread");

        assert!(window.mutex_free, "the mutex was held in the slow stage");
        window
            .outcome
            .expect("the probe ran")
            .answered(StatusCode::NO_CONTENT);
        assert_eq!(executed.status(), StatusCode::OK);
        assert!(!pause.timed_out(), "the removal waited out its pause bound");

        let restored = restored_rows(&root, &workspace);
        assert!(rows_checkout(&restored, doomed).is_none(), "{restored}");
        let saved = rows_checkout(&restored, survivor).expect("the survivor is restored");
        assert_eq!(
            saved["archived"], true,
            "22.1-10 metadata pin: the removal commit saved the survivor as it was before the \
             slow stage: {saved}"
        );

        removal_teardown(&shared, &root);
    }

    /// Whether `/rows` lists a repository parent at `path`.
    fn rows_has_repository_at(rows: &serde_json::Value, path: &Path) -> bool {
        rows["repositories"]
            .as_array()
            .unwrap()
            .iter()
            .any(|parent| parent["path"] == path.to_str().unwrap())
    }

    /// T-21-28 across the window: an admission into an unrelated repository
    /// while a removal is in its slow stage survives that removal's commit,
    /// because the commit rebuilds its candidate from the state as it is.
    #[tokio::test]
    async fn removals_admission_in_another_repository_survives_the_commit() {
        let (root, _fixture, workspace, shared, app, _id, key) =
            removal_fixture("window-admission").await;
        let other = sibling_repo(&root);
        let report = preview_report(&app, key).await;

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let pause = crate::manager::lock(&shared).pause_removals_for_test();
        let probe_app = app.clone();
        let body = serde_json::json!({ "repo": other }).to_string();
        let probe = probe_slow_stage(&shared, &pause, 1, move || async move {
            window_request(
                &probe_app,
                "POST /sessions into another repository",
                post_json("/sessions", &body),
            )
            .await
        });
        let executed = app
            .clone()
            .oneshot(post_json("/removals", &report.to_string()))
            .await
            .unwrap();
        let window = probe.join().expect("the probe thread");

        assert!(window.mutex_free, "the mutex was held in the slow stage");
        window
            .outcome
            .expect("the probe ran")
            .answered(StatusCode::CREATED);
        assert_eq!(executed.status(), StatusCode::OK);
        assert!(!pause.timed_out(), "the removal waited out its pause bound");

        let rows = rows_body(&app).await;
        assert!(rows_checkout(&rows, key).is_none(), "{rows}");
        assert!(
            rows_has_repository_at(&rows, &other),
            "22.1-10 candidate pin: the admission made during the slow stage is gone: {rows}"
        );
        let restored = restored_rows(&root, &workspace);
        assert!(rows_checkout(&restored, key).is_none(), "{restored}");
        assert!(
            rows_has_repository_at(&restored, &other),
            "22.1-10 candidate pin: the admission made during the slow stage was not saved: \
             {restored}"
        );

        removal_teardown(&shared, &root);
    }

    /// Two removals of checkouts in two repositories, parked in their slow
    /// stages together with the mutex free, both commit: each commit
    /// rebuilds its candidate from the state the other already committed.
    #[tokio::test]
    async fn removals_two_repositories_in_flight_both_commit() {
        let (root, _fixture, workspace, shared, app, (_, first), (_, second)) =
            two_repository_fixture("window-two").await;
        let mut events = open_events(&app).await;
        let first_report = preview_report(&app, first).await;
        let second_report = preview_report(&app, second).await;

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let pause = crate::manager::lock(&shared).pause_removals_for_test();
        let probe = probe_slow_stage(&shared, &pause, 2, || async {});
        let (first_executed, second_executed) = tokio::join!(
            removal_call(&app, "/removals", &first_report),
            removal_call(&app, "/removals", &second_report),
        );
        let window = probe.join().expect("the probe thread");

        assert_eq!(window.entered, 2, "both removals reached their slow stage");
        assert!(
            window.mutex_free,
            "the mutex was held with two removals in their slow stage"
        );
        assert!(!pause.timed_out(), "a removal waited out its pause bound");
        assert_eq!(first_executed.0, StatusCode::OK, "{}", first_executed.1);
        assert_eq!(second_executed.0, StatusCode::OK, "{}", second_executed.1);
        let mut executed: Vec<serde_json::Value> = [first_executed.1, second_executed.1]
            .iter()
            .map(|body| serde_json::from_str(body).unwrap())
            .collect();
        let mut announced = vec![
            expect_rows_removed(&mut events, "the first commit").await,
            expect_rows_removed(&mut events, "the second commit").await,
        ];
        expect_silence(&mut events, Duration::from_millis(300), "after two commits").await;
        executed.sort_by_key(|report| report["target"].to_string());
        announced.sort_by_key(|report| report["target"].to_string());
        assert_eq!(announced, executed);

        let rows = rows_body(&app).await;
        let restored = restored_rows(&root, &workspace);
        for key in [first, second] {
            assert!(rows_checkout(&rows, key).is_none(), "{rows}");
            assert!(
                rows_checkout(&restored, key).is_none(),
                "22.1-10 candidate pin: a removed row came back in the state file: {restored}"
            );
        }

        removal_teardown(&shared, &root);
    }

    /// T-22.1-37: a panic raised inside the slow stage, here by the test
    /// pause, which runs in the same `catch_unwind` closure as the kill and
    /// the delete, puts every runtime handle back and publishes nothing. The
    /// answer is the removal's own 500 naming the panic, not a lost task, and
    /// the released reservation lets a fresh preview commit.
    #[tokio::test]
    async fn removals_panic_in_the_slow_stage_restores_handles() {
        let (root, _fixture, _workspace, shared, app, id, key) =
            removal_fixture("window-panic").await;
        let mut events = open_events(&app).await;
        let report = preview_report(&app, key).await;
        let agent_pid = previewed_agent_pid(&report, key);

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let pause = crate::manager::lock(&shared).pause_removals_for_test();
        pause.panic_after_release("22.1-10 injected slow-stage panic");
        let probe = probe_slow_stage(&shared, &pause, 1, || async {});
        let (status, body) = removal_call(&app, "/removals", &report).await;
        let window = probe.join().expect("the probe thread");

        assert_eq!(window.entered, 1, "the removal reached its slow stage");
        assert!(!pause.timed_out(), "the removal waited out its pause bound");
        assert_eq!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "22.1-10 panic pin: {body}"
        );
        assert!(
            body.contains("22.1-10 injected slow-stage panic"),
            "22.1-10 panic pin: the 500 body does not name the panic: {body}"
        );
        assert!(
            !body.contains("removal task failed"),
            "22.1-10 panic pin: the panic escaped the slow stage and lost the task: {body}"
        );
        assert_eq!(
            session_ids(&app).await,
            [id],
            "22.1-10 panic pin: the session did not come back to the registry"
        );
        assert!(
            pid_is_alive(agent_pid),
            "the panic struck before the kill, so the agent must still run"
        );
        let rows = rows_body(&app).await;
        let row = rows_checkout(&rows, key).expect("the row stands after the panic");
        assert_eq!(row["session_id"], id, "{row}");
        expect_silence(&mut events, Duration::from_millis(500), "after the panic").await;

        let retried = preview_report(&app, key).await;
        let executed = assert_executed(&app, &retried, "the retry after a panic").await;
        expect_exactly_one(&mut events, &executed, "the retry after a panic").await;
        assert!(
            wait_for_pid_gone(agent_pid),
            "the retried removal's agent is still alive"
        );

        removal_teardown(&shared, &root);
    }

    /// Run one removal of the fixture's checkout with a panic armed at `at`
    /// in a locked stage, and return what it answered with the agent pid
    /// the preview named.
    async fn removal_with_panic_at(
        shared: &Shared,
        app: &Router,
        key: CheckoutKey,
        at: crate::manager::RemovalPanicForTest,
    ) -> (StatusCode, String, u64) {
        let report = preview_report(app, key).await;
        let agent_pid = previewed_agent_pid(&report, key);
        crate::manager::lock(shared).panic_in_removal_for_test(at);
        let (status, body) = removal_call(app, "/removals", &report).await;
        (status, body, agent_pid)
    }

    /// Pin a removal that panicked before its commit landed: a 500 naming
    /// the panic from the removal itself, the session back in the registry
    /// and still mapped to its row, the agent alive, no event; and the
    /// reservation released, so a fresh preview commits once.
    async fn assert_uncommitted_panic_restored(
        shared: &Shared,
        app: &Router,
        events: &mut EventsBody,
        (id, key): (u64, CheckoutKey),
        (status, body, agent_pid): (StatusCode, String, u64),
        message: &str,
        marker: &str,
    ) {
        assert_eq!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "WR-01 {marker} pin: {body}"
        );
        assert!(
            body.contains(message),
            "WR-01 {marker} pin: the 500 body does not name the panic: {body}"
        );
        assert!(
            !body.contains("removal task failed"),
            "WR-01 {marker} pin: the panic escaped the removal and lost the task: {body}"
        );
        assert_eq!(
            session_ids(app).await,
            [id],
            "WR-01 {marker} pin: the session did not come back to the registry"
        );
        assert_eq!(
            crate::manager::lock(shared).checkout_key_for_runtime_for_test(id),
            Some(key),
            "WR-01 {marker} pin: the row lost its runtime mapping"
        );
        assert!(pid_is_alive(agent_pid), "the panic struck before the kill");
        let rows = rows_body(app).await;
        let row = rows_checkout(&rows, key).expect("the row stands after the panic");
        assert_eq!(row["session_id"], id, "{row}");
        expect_silence(events, Duration::from_millis(500), "after the panic").await;

        let retried = preview_report(app, key).await;
        assert_eq!(
            previewed_agent_pid(&retried, key),
            agent_pid,
            "the restored handle is not the runtime the removal took"
        );
        let executed = assert_executed(app, &retried, "the retry after a panic").await;
        expect_exactly_one(events, &executed, "the retry after a panic").await;
        assert!(
            wait_for_pid_gone(agent_pid),
            "the retried removal's agent is still alive"
        );
    }

    /// WR-01: a panic in `begin_removal`, after the doomed session left the
    /// registry and while core's `prepare` runs, puts the handle back,
    /// releases the reservation and answers the removal's own 500.
    #[tokio::test]
    async fn removals_panic_while_preparing_restores_handles() {
        let (root, _fixture, _workspace, shared, app, id, key) =
            removal_fixture("panic-prepare").await;
        let mut events = open_events(&app).await;
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let message = "WR-01 injected prepare panic";
        let answered = removal_with_panic_at(
            &shared,
            &app,
            key,
            crate::manager::RemovalPanicForTest::Prepare(message.into()),
        )
        .await;
        assert_uncommitted_panic_restored(
            &shared,
            &app,
            &mut events,
            (id, key),
            answered,
            message,
            "prepare panic",
        )
        .await;
        removal_teardown(&shared, &root);
    }

    /// WR-01: a panic inside the save closure core's `commit` calls, after
    /// the kill, puts the handle back, releases the reservation and answers
    /// the removal's own 500. Nothing was saved, so the row stands.
    #[tokio::test]
    async fn removals_panic_in_the_save_restores_handles() {
        let (root, _fixture, workspace, shared, app, id, key) = removal_fixture("panic-save").await;
        let mut events = open_events(&app).await;
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let message = "WR-01 injected save panic";
        let report = preview_report(&app, key).await;
        let agent_pid = previewed_agent_pid(&report, key);
        crate::manager::lock(&shared)
            .panic_in_removal_for_test(crate::manager::RemovalPanicForTest::Save(message.into()));
        let (status, body) = removal_call(&app, "/removals", &report).await;

        assert_eq!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "WR-01 save panic pin: {body}"
        );
        assert!(
            body.contains(message),
            "WR-01 save panic pin: the 500 body does not name the panic: {body}"
        );
        assert!(
            !body.contains("removal task failed"),
            "WR-01 save panic pin: the panic escaped the removal and lost the task: {body}"
        );
        assert_eq!(
            session_ids(&app).await,
            [id],
            "WR-01 save panic pin: the session did not come back to the registry"
        );
        assert_eq!(
            crate::manager::lock(&shared).checkout_key_for_runtime_for_test(id),
            Some(key),
            "WR-01 save panic pin: the row lost its runtime mapping"
        );
        let rows = rows_body(&app).await;
        let row = rows_checkout(&rows, key).expect("the row stands after the panic");
        assert_eq!(row["session_id"], id, "{row}");
        let restored = restored_rows(&root, &workspace);
        assert!(
            rows_checkout(&restored, key).is_some(),
            "the panic struck before the save, so the file still holds the row: {restored}"
        );
        expect_silence(
            &mut events,
            Duration::from_millis(500),
            "after the save panic",
        )
        .await;

        // The kill ran before the save, so the restored handle is a stopped
        // runtime; the reservation is free again and a fresh removal commits.
        assert!(
            wait_for_pid_gone(agent_pid),
            "the slow stage ran before the save, so the agent is stopped"
        );
        let retried = preview_report(&app, key).await;
        let executed = assert_executed(&app, &retried, "the retry after a save panic").await;
        expect_exactly_one(&mut events, &executed, "the retry after a save panic").await;
        assert!(session_ids(&app).await.is_empty());

        removal_teardown(&shared, &root);
    }

    /// WR-01: a panic in `finish_removal` after core's `commit` returned
    /// `Ok` answers the removal's own 500 and publishes nothing. The commit
    /// stands, so the registry is reconciled to it: the removed row's
    /// runtime mapping is dropped, the session is not listed, and the
    /// released reservation lets the repository take a new session.
    #[tokio::test]
    async fn removals_panic_after_the_commit_keeps_the_registry_consistent() {
        let (root, fixture, workspace, shared, app, id, key) =
            removal_fixture("panic-after-commit").await;
        let repo = fixture.path().canonicalize().unwrap();
        let mut events = open_events(&app).await;
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let message = "WR-01 injected after-commit panic";
        let (status, body, agent_pid) = removal_with_panic_at(
            &shared,
            &app,
            key,
            crate::manager::RemovalPanicForTest::AfterCommit(message.into()),
        )
        .await;

        assert_eq!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "WR-01 after-commit panic pin: {body}"
        );
        assert!(
            body.contains(message),
            "WR-01 after-commit panic pin: the 500 body does not name the panic: {body}"
        );
        assert!(
            !body.contains("removal task failed"),
            "WR-01 after-commit panic pin: the panic escaped the removal and lost the task: {body}"
        );
        assert_eq!(
            crate::manager::lock(&shared).checkout_key_for_runtime_for_test(id),
            None,
            "WR-01 after-commit panic pin: the removed row is still mapped to its runtime"
        );
        assert!(
            session_ids(&app).await.is_empty(),
            "WR-01 after-commit panic pin: the removed session is still listed"
        );
        let rows = rows_body(&app).await;
        assert!(rows_checkout(&rows, key).is_none(), "{rows}");
        let restored = restored_rows(&root, &workspace);
        assert!(rows_checkout(&restored, key).is_none(), "{restored}");
        assert!(wait_for_pid_gone(agent_pid), "the removed agent is alive");
        expect_silence(
            &mut events,
            Duration::from_millis(500),
            "after the after-commit panic",
        )
        .await;

        let (readmitted, _, _) = admit_removal_session(&shared, &app, &repo, None).await;
        assert_ne!(readmitted, id);
        assert_eq!(session_ids(&app).await, [readmitted]);

        removal_teardown(&shared, &root);
    }

    /// T-22.1-36: a client that goes away while its removal is in the slow
    /// stage does not stop the removal. The handler's future is dropped once
    /// the pause reports the removal entered; the blocking closure still
    /// kills, commits and publishes.
    #[tokio::test]
    async fn removals_complete_after_the_client_goes_away() {
        let (root, _fixture, workspace, shared, app, _id, key) =
            removal_fixture("window-disconnect").await;
        let mut events = open_events(&app).await;
        let report = preview_report(&app, key).await;
        let agent_pid = previewed_agent_pid(&report, key);

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let pause = crate::manager::lock(&shared).pause_removals_for_test();
        let entered = pause.clone();
        let removal = app
            .clone()
            .oneshot(post_json("/removals", &report.to_string()));
        tokio::select! {
            answered = removal => {
                panic!("the removal answered while parked in its slow stage: {answered:?}")
            }
            entered = tokio::task::spawn_blocking(move || {
                entered.wait_entered(1, Duration::from_secs(10))
            }) => assert!(entered.unwrap(), "the removal never reached its slow stage"),
        }
        // The removal's future, the client's side of it, is gone here.
        pause.release();

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if rows_checkout(&rows_body(&app).await, key).is_none() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "22.1-10 disconnect pin: the row is still listed 5 s after the release"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            wait_for_pid_gone(agent_pid),
            "the removed runtime's agent process is still alive"
        );
        let announced = expect_rows_removed(&mut events, "a removal whose client went away").await;
        assert_eq!(
            announced["rows_removed"],
            serde_json::json!([{ "checkout": key }])
        );
        expect_silence(
            &mut events,
            Duration::from_millis(300),
            "after the one commit",
        )
        .await;
        assert!(!pause.timed_out(), "the removal waited out its pause bound");
        let restored = restored_rows(&root, &workspace);
        assert!(rows_checkout(&restored, key).is_none(), "{restored}");

        removal_teardown(&shared, &root);
    }

    /// `DELETE /sessions/{id}`, for a window probe.
    fn delete_request(id: u64) -> Request<Body> {
        Request::delete(format!("/sessions/{id}"))
            .body(Body::empty())
            .unwrap()
    }

    /// Pin every window read in `reads` to 503 with `expected` as its body.
    /// Every status is checked before any body, so a request the exclusion
    /// let through is named with all the others in one failure.
    fn assert_window_busy(reads: &[WindowRead], expected: &str, marker: &str) {
        let statuses: Vec<(&str, Option<StatusCode>)> = reads
            .iter()
            .map(|read| (read.what.as_str(), read.status))
            .collect();
        assert!(
            reads
                .iter()
                .all(|read| read.status == Some(StatusCode::SERVICE_UNAVAILABLE)),
            "22.1-11 {marker} busy pin: a request on the row being removed was not refused \
             with 503 during the slow stage: {statuses:?}"
        );
        for read in reads {
            read.answered(StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(
                String::from_utf8_lossy(&read.body),
                expected,
                "22.1-11 {marker} busy pin: {}",
                read.what
            );
        }
    }

    /// The ids of a `GET /sessions` body read during the window, sorted.
    fn window_session_ids(read: &WindowRead) -> Vec<u64> {
        let mut ids: Vec<u64> = read
            .served()
            .as_array()
            .unwrap()
            .iter()
            .map(|session| session["id"].as_u64().unwrap())
            .collect();
        ids.sort_unstable();
        ids
    }

    /// 22.1-11, T-22.1-42: while the removal of one checkout is parked in
    /// its slow stage with the mutex free, every request that would change
    /// the same repository answers 503 naming its main checkout: executing a
    /// fresh preview of the sibling checkout, a plain and a worktree
    /// `POST /sessions` into it, archive and DELETE of the sibling's session
    /// and DELETE of the doomed session, which is out of the registry. The
    /// removal then commits once, and the sibling is removable afterwards.
    #[tokio::test]
    async fn removals_same_repository_is_busy_during_the_slow_stage() {
        let fixture = removal_fixture_two_checkouts("window-busy-repo").await;
        let app = &fixture.app;
        let shared = &fixture.shared;
        let repo = fixture.repo.path().canonicalize().unwrap();
        let busy = format!("repository busy: {}", repo.display());
        let (main_id, main_key) = (fixture.main_id, fixture.main_key);
        let (doomed_id, doomed_key) = (fixture.worktree_id, fixture.worktree_key);
        let main_pid = previewed_agent_pid(&preview_report(app, main_key).await, main_key);
        let report = preview_report(app, doomed_key).await;
        let doomed_pid = previewed_agent_pid(&report, doomed_key);
        assert_eq!(session_ids(app).await, vec![main_id, doomed_id]);
        let mut events = open_events(app).await;

        let _reapers = crate::manager::lock(shared).runtime_reapers_for_test();
        let pause = crate::manager::lock(shared).pause_removals_for_test();
        let probe_app = app.clone();
        let probe_repo = repo.clone();
        let probe = probe_slow_stage(shared, &pause, 1, move || async move {
            let app = &probe_app;
            let preview = window_request(
                app,
                "POST /removals/preview of the main checkout",
                post_json(
                    "/removals/preview",
                    &serde_json::json!({ "checkout": main_key }).to_string(),
                ),
            )
            .await;
            let fresh = String::from_utf8_lossy(&preview.body).into_owned();
            let busy_reads = vec![
                window_request(
                    app,
                    "POST /removals of the main checkout's fresh preview",
                    post_json("/removals", &fresh),
                )
                .await,
                window_request(
                    app,
                    "POST /sessions on the main checkout path",
                    post_json(
                        "/sessions",
                        &serde_json::json!({ "repo": probe_repo }).to_string(),
                    ),
                )
                .await,
                window_request(
                    app,
                    "POST /sessions with worktree branch second",
                    post_json(
                        "/sessions",
                        &serde_json::json!({ "repo": probe_repo, "worktree": "second" })
                            .to_string(),
                    ),
                )
                .await,
                window_request(
                    app,
                    "POST archive of the main checkout's session",
                    post_json(&format!("/sessions/{main_id}/archive"), ""),
                )
                .await,
                window_request(
                    app,
                    "DELETE of the main checkout's session",
                    delete_request(main_id),
                )
                .await,
                window_request(
                    app,
                    "DELETE of the doomed session",
                    delete_request(doomed_id),
                )
                .await,
            ];
            let sessions = window_request(app, "GET /sessions", get("/sessions")).await;
            (preview, busy_reads, sessions)
        });
        let (status, body) = removal_call(app, "/removals", &report).await;
        let window = probe.join().expect("the probe thread");

        assert_eq!(window.entered, 1, "the removal reached its slow stage");
        assert!(window.mutex_free, "the mutex was held in the slow stage");
        assert!(!pause.timed_out(), "the removal waited out its pause bound");
        let (preview, busy_reads, sessions) = window.outcome.expect("the probe ran");
        preview.served();
        assert_window_busy(&busy_reads, &busy, "repository");
        assert_eq!(
            window_session_ids(&sessions),
            vec![main_id],
            "22.1-11 repository busy pin: a session was spawned or lost during the slow stage"
        );

        assert_eq!(status, StatusCode::OK, "{body}");
        let executed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            executed["rows_removed"],
            serde_json::json!([{ "checkout": doomed_key }])
        );
        expect_exactly_one(&mut events, &executed, "the removal of the worktree").await;
        assert!(wait_for_pid_gone(doomed_pid), "the removed agent is alive");
        assert!(pid_is_alive(main_pid), "a busy refusal stopped the sibling");
        assert_eq!(session_ids(app).await, vec![main_id]);
        let rows = rows_body(app).await;
        assert_eq!(checkout_entries(&rows).len(), 1, "{rows}");
        assert!(rows_checkout(&rows, main_key).is_some(), "{rows}");
        assert_eq!(
            git_read(
                &repo,
                &["branch", "--list", "--format=%(refname:short)", "second"]
            )
            .as_deref(),
            Some(""),
            "a busy worktree request created its branch"
        );

        let fresh = preview_report(app, main_key).await;
        let executed =
            assert_executed(app, &fresh, "the main checkout once the repository is free").await;
        expect_exactly_one(&mut events, &executed, "the main checkout's removal").await;
        assert!(
            wait_for_pid_gone(main_pid),
            "the main checkout's agent is alive"
        );

        removal_teardown(&fixture.shared, &fixture.root);
    }

    /// 22.1-11, T-22.1-42: while a folder's removal is parked in its slow
    /// stage with the mutex free, a second removal of the same report and a
    /// plain `POST /sessions` on the folder answer 503 naming the folder, and
    /// no runtime is spawned for it.
    #[tokio::test]
    async fn removals_standalone_is_busy_during_the_slow_stage() {
        let (root, _owner, folder, _workspace, shared, app) = folder_fixture("window-busy-folder");
        let id = opened_folder_id(&app, &folder).await;
        let entry = only_standalone_row(&app).await;
        let row = serde_json::json!({ "standalone": standalone_key_of(&entry) });
        let report = preview_target(&app, &row).await;
        let agent_pid = only_runtime_pid(&report);
        let before = session_ids(&app).await;
        assert_eq!(before, vec![id]);
        let busy = format!("folder busy: {}", folder.display());
        let mut events = open_events(&app).await;

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let pause = crate::manager::lock(&shared).pause_removals_for_test();
        let probe_app = app.clone();
        let probe_report = report.clone();
        let probe_folder = folder.clone();
        let probe = probe_slow_stage(&shared, &pause, 1, move || async move {
            let app = &probe_app;
            let busy_reads = vec![
                window_request(
                    app,
                    "POST /removals of the same report again",
                    post_json("/removals", &probe_report.to_string()),
                )
                .await,
                window_request(
                    app,
                    "POST /sessions on the folder",
                    post_json(
                        "/sessions",
                        &serde_json::json!({ "repo": probe_folder }).to_string(),
                    ),
                )
                .await,
            ];
            let sessions = window_request(app, "GET /sessions", get("/sessions")).await;
            (busy_reads, sessions)
        });
        let (status, body) = removal_call(&app, "/removals", &report).await;
        let window = probe.join().expect("the probe thread");

        assert_eq!(window.entered, 1, "the removal reached its slow stage");
        assert!(window.mutex_free, "the mutex was held in the slow stage");
        assert!(!pause.timed_out(), "the removal waited out its pause bound");
        let (busy_reads, sessions) = window.outcome.expect("the probe ran");
        assert_window_busy(&busy_reads, &busy, "folder");
        let during = window_session_ids(&sessions);
        assert!(
            during.iter().all(|listed| before.contains(listed)),
            "22.1-11 folder busy pin: a runtime was spawned during the slow stage: {during:?}, \
             before {before:?}"
        );

        assert_eq!(status, StatusCode::OK, "{body}");
        let executed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(executed["rows_removed"], serde_json::json!([row]));
        expect_exactly_one(&mut events, &executed, "the folder's removal").await;
        assert!(wait_for_pid_gone(agent_pid), "the removed agent is alive");
        assert_eq!(
            session_ids(&app).await,
            Vec::<u64>::new(),
            "22.1-11 folder busy pin: a runtime outlived the folder's removal"
        );
        assert_eq!(rows_body(&app).await["standalone"], serde_json::json!([]));
        assert_folder_untouched(&folder);

        removal_teardown(&shared, &root);
    }

    /// 22.1-11, T-22.1-43: a teardown failure hit inside the unlocked slow
    /// stage answers 500 and leaves the daemon as it was: `/rows` unchanged,
    /// the session back in the registry with its agent alive, no event. A
    /// fresh preview then commits once.
    ///
    /// The failure is armed before the removal starts, while the session is
    /// still registered: `fail_next_agent_teardown_for_test` finds it through
    /// the session list, which the removal empties for the window. The
    /// injection itself is keyed by the agent pid, so it fires in the kill on
    /// the removal's blocking thread, after the pause.
    #[tokio::test]
    async fn removals_failure_in_the_slow_stage_leaves_rows_and_handles() {
        let (root, _fixture, _workspace, shared, app, id, key) =
            removal_fixture("window-failure").await;
        let report = preview_report(&app, key).await;
        let agent_pid = previewed_agent_pid(&report, key);

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        crate::manager::lock(&shared)
            .fail_next_agent_teardown_for_test(id, "agent stop refused once");
        let rows_before = rows_body(&app).await;
        assert!(rows_checkout(&rows_before, key).is_some(), "{rows_before}");
        assert_eq!(session_ids(&app).await, vec![id]);
        let mut events = open_events(&app).await;

        let pause = crate::manager::lock(&shared).pause_removals_for_test();
        let probe_app = app.clone();
        let probe = probe_slow_stage(&shared, &pause, 1, move || async move {
            window_request(&probe_app, "GET /rows", get("/rows")).await
        });
        let (status, body) = removal_call(&app, "/removals", &report).await;
        let window = probe.join().expect("the probe thread");

        assert_eq!(window.entered, 1, "the removal reached its slow stage");
        assert!(window.mutex_free, "the mutex was held in the slow stage");
        assert!(!pause.timed_out(), "the removal waited out its pause bound");
        let during = window.outcome.expect("the probe ran").served();
        assert_eq!(
            during, rows_before,
            "/rows changed during the slow stage of a removal"
        );

        assert_eq!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "22.1-11 failure pin: a refused stop in the slow stage answered {status}: {body}"
        );
        assert!(
            body.contains("agent stop refused once"),
            "22.1-11 failure pin: the 500 body does not name the refused stop: {body}"
        );
        assert_eq!(
            rows_body(&app).await,
            rows_before,
            "22.1-11 failure pin: /rows changed after a failed removal"
        );
        assert_eq!(
            session_ids(&app).await,
            vec![id],
            "22.1-11 failure pin: the session did not come back to the registry"
        );
        assert!(
            pid_is_alive(agent_pid),
            "22.1-11 failure pin: the refused stop left the agent dead"
        );
        expect_silence(
            &mut events,
            Duration::from_millis(500),
            "after a failure in the slow stage",
        )
        .await;

        let retried = preview_report(&app, key).await;
        assert_eq!(
            previewed_agent_pid(&retried, key),
            agent_pid,
            "the restored handle is not the runtime the removal took"
        );
        let executed =
            assert_executed(&app, &retried, "the retry after a slow-stage failure").await;
        expect_exactly_one(
            &mut events,
            &executed,
            "the retry after a slow-stage failure",
        )
        .await;
        assert!(
            wait_for_pid_gone(agent_pid),
            "the retried removal's agent is still alive"
        );

        removal_teardown(&shared, &root);
    }

    /// A request on each single-session route of session `id` that looks the
    /// session up by id, apart from the four mutating routes the busy tests
    /// above cover and the PTY socket, whose upgrade a `oneshot` request
    /// cannot reach. Each is labelled for a window probe.
    fn session_route_requests(id: u64, hook_sid: &str) -> Vec<(String, Request<Body>)> {
        let path = |tail: &str| format!("/sessions/{id}{tail}");
        let hook = serde_json::json!({ "session_id": hook_sid, "event": "Stop" }).to_string();
        vec![
            ("GET /sessions/{id}".into(), get(&path(""))),
            ("GET messages".into(), get(&path("/messages"))),
            (
                "POST messages".into(),
                post_json(&path("/messages"), r#"{"text":"hello"}"#),
            ),
            ("GET queue".into(), get(&path("/queue"))),
            ("GET screen".into(), get(&path("/screen"))),
            (
                "POST keys".into(),
                post_json(&path("/keys"), r#"{"keys":["enter"]}"#),
            ),
            ("POST interrupt".into(), post_json(&path("/interrupt"), "")),
            ("GET permission".into(), get(&path("/permission"))),
            (
                "POST permission request".into(),
                post_json(&path("/permission"), r#"{"tool":"Bash"}"#),
            ),
            (
                "POST permission decision".into(),
                post_json(&path("/permission"), r#"{"decision":"deny"}"#),
            ),
            ("GET activity".into(), get(&path("/activity"))),
            (
                "POST hook event".into(),
                Request::post(path("/event"))
                    .body(Body::from(hook))
                    .unwrap(),
            ),
            ("GET stream".into(), get(&path("/stream"))),
            ("GET activity-stream".into(), get(&path("/activity-stream"))),
        ]
    }

    /// Send every request of `requests` under the window bound, in order.
    async fn window_requests(
        app: &Router,
        requests: Vec<(String, Request<Body>)>,
    ) -> Vec<WindowRead> {
        let mut reads = Vec::new();
        for (what, request) in requests {
            reads.push(window_request(app, &what, request).await);
        }
        reads
    }

    /// Owner decision on IN-04: while a removal is in its slow stage, every
    /// single-session route of a doomed session answers the same 503 as the
    /// four mutating routes, not the 404 of an unknown session. The probe
    /// runs only once the removal is parked and `try_lock` found the mutex
    /// free. Once the removal commits, the same routes answer 404.
    #[tokio::test]
    async fn removals_doomed_session_routes_are_busy_then_gone() {
        let (root, fixture, _workspace, shared, app, id, key) =
            removal_fixture("window-session-routes").await;
        let repo = fixture.path().canonicalize().unwrap();
        let busy = format!("repository busy: {}", repo.display());
        let hook_sid = format!("item4-busy-then-gone-{}", std::process::id());
        let hook_file = baude_core::hook::event_path(&hook_sid);
        let report = preview_report(&app, key).await;

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let pause = crate::manager::lock(&shared).pause_removals_for_test();
        let probe_app = app.clone();
        let probe_sid = hook_sid.clone();
        let probe = probe_slow_stage(&shared, &pause, 1, move || async move {
            window_requests(&probe_app, session_route_requests(id, &probe_sid)).await
        });
        let (status, body) = removal_call(&app, "/removals", &report).await;
        let window = probe.join().expect("the probe thread");

        assert_eq!(window.entered, 1, "the removal reached its slow stage");
        assert!(window.mutex_free, "the mutex was held in the slow stage");
        assert!(!pause.timed_out(), "the removal waited out its pause bound");
        let reads = window.outcome.expect("the probe ran");
        assert_window_busy(&reads, &busy, "doomed session route");
        assert!(
            !std::path::Path::new(&hook_file).exists(),
            "a hook event for a doomed session was appended during the window"
        );

        assert_eq!(status, StatusCode::OK, "{body}");
        for read in window_requests(&app, session_route_requests(id, &hook_sid)).await {
            read.answered(StatusCode::NOT_FOUND);
        }
        assert!(!std::path::Path::new(&hook_file).exists());

        removal_teardown(&shared, &root);
    }

    /// Owner decision on IN-04, the failure side: a folder session's routes
    /// answer 503 `folder busy: <folder>` during a removal that then fails,
    /// and serve the session again afterwards. A `stream` opened before the
    /// removal stays open through the window and the failure, and ends once
    /// a retried removal commits.
    #[tokio::test]
    async fn removals_doomed_session_routes_come_back_after_a_failure() {
        let (root, _owner, folder, _workspace, shared, app) =
            folder_fixture("window-session-routes-failure");
        let id = opened_folder_id(&app, &folder).await;
        let entry = only_standalone_row(&app).await;
        let row = serde_json::json!({ "standalone": standalone_key_of(&entry) });
        let report = preview_target(&app, &row).await;
        let agent_pid = only_runtime_pid(&report);
        let busy = format!("folder busy: {}", folder.display());
        let hook_sid = format!("item4-come-back-{}", std::process::id());
        let hook_file = baude_core::hook::event_path(&hook_sid);
        let _ = std::fs::remove_file(&hook_file);

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        crate::manager::lock(&shared)
            .fail_next_agent_teardown_for_test(id, "agent stop refused once");
        let stream = app
            .clone()
            .oneshot(get(&format!("/sessions/{id}/stream")))
            .await
            .unwrap();
        assert_eq!(stream.status(), StatusCode::OK);
        // Driven on this test's runtime, which is free while the removal
        // runs on the blocking pool, so the stream's loop keeps ticking
        // through the window. Finishes when the stream ends.
        let mut stream = stream.into_body();
        let driver = tokio::spawn(async move { while let Some(Ok(_)) = stream.frame().await {} });

        let pause = crate::manager::lock(&shared).pause_removals_for_test();
        let probe_app = app.clone();
        let probe_sid = hook_sid.clone();
        let probe = probe_slow_stage(&shared, &pause, 1, move || async move {
            // More than two ticks of the stream's poll, all inside the window.
            tokio::time::sleep(Duration::from_millis(1600)).await;
            let named = [
                "GET /sessions/{id}",
                "GET messages",
                "POST keys",
                "POST hook event",
            ];
            let requests = session_route_requests(id, &probe_sid)
                .into_iter()
                .filter(|(what, _)| named.contains(&what.as_str()))
                .collect();
            window_requests(&probe_app, requests).await
        });
        let (status, body) = removal_call(&app, "/removals", &report).await;
        let window = probe.join().expect("the probe thread");

        assert_eq!(window.entered, 1, "the removal reached its slow stage");
        assert!(window.mutex_free, "the mutex was held in the slow stage");
        assert!(!pause.timed_out(), "the removal waited out its pause bound");
        assert_window_busy(
            &window.outcome.expect("the probe ran"),
            &busy,
            "doomed folder session route",
        );
        assert!(
            !driver.is_finished(),
            "owner decision pin: a stream of the doomed session ended during the window"
        );
        assert_eq!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "the removal was armed to fail: {body}"
        );
        assert!(
            pid_is_alive(agent_pid),
            "the refused stop left the agent dead"
        );

        let path = |tail: &str| format!("/sessions/{id}{tail}");
        let info = window_request(&app, "GET /sessions/{id} after", get(&path(""))).await;
        assert_eq!(info.served()["id"], id);
        window_request(&app, "GET messages after", get(&path("/messages")))
            .await
            .served();
        window_request(
            &app,
            "POST keys after",
            post_json(&path("/keys"), r#"{"keys":["enter"]}"#),
        )
        .await
        .answered(StatusCode::ACCEPTED);
        let hook = serde_json::json!({ "session_id": hook_sid, "event": "Stop" }).to_string();
        window_request(
            &app,
            "POST hook event after",
            Request::post(path("/event"))
                .body(Body::from(hook))
                .unwrap(),
        )
        .await
        .answered(StatusCode::NO_CONTENT);
        let appended = std::fs::read_to_string(&hook_file).unwrap_or_default();
        let _ = std::fs::remove_file(&hook_file);
        assert!(
            appended.contains("Stop"),
            "the hook event was not appended: {appended}"
        );
        tokio::time::sleep(Duration::from_millis(1000)).await;
        assert!(
            !driver.is_finished(),
            "owner decision pin: the stream ended after the failed removal put the session back"
        );

        let retried = preview_target(&app, &row).await;
        let (status, body) = removal_call(&app, "/removals", &retried).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        tokio::time::timeout(Duration::from_secs(5), driver)
            .await
            .expect("the stream outlived the committed removal of its session")
            .unwrap();
        window_request(&app, "GET /sessions/{id} once committed", get(&path("")))
            .await
            .answered(StatusCode::NOT_FOUND);

        removal_teardown(&shared, &root);
    }

    #[tokio::test]
    async fn removals_execute_drops_a_checkout_row_in_one_save() {
        let (root, fixture, _workspace, shared, app, id, key) = removal_fixture("execute").await;
        let repo = fixture.path().canonicalize().unwrap();

        let report = preview_report(&app, key).await;
        assert_eq!(report["planned"], true);
        assert_eq!(
            report["rows_removed"],
            serde_json::json!([{ "checkout": key }])
        );
        let agent_pid = previewed_agent_pid(&report, key);
        assert_eq!(report["paths_deleted"], serde_json::json!([]));
        assert!(
            report["paths_kept"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!(repo)),
            "{report}"
        );
        let listed = body_json(app.clone().oneshot(get("/sessions")).await.unwrap()).await;
        assert_eq!(
            listed.as_array().unwrap().len(),
            1,
            "preview removed nothing"
        );

        assert!(
            pid_is_alive(agent_pid),
            "the fixture runtime must be live before the removal"
        );

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let executed = app
            .clone()
            .oneshot(post_json("/removals", &report.to_string()))
            .await
            .unwrap();
        assert_eq!(executed.status(), StatusCode::OK);
        let executed = body_json(executed).await;
        assert_eq!(executed["planned"], false);
        assert_eq!(
            executed["rows_removed"],
            serde_json::json!([{ "checkout": key }])
        );
        assert_eq!(
            executed["persistence"],
            serde_json::json!({ "outcome": "saved" })
        );

        assert!(
            wait_for_pid_gone(agent_pid),
            "the removed runtime's agent process is still alive"
        );
        let listed = body_json(app.clone().oneshot(get("/sessions")).await.unwrap()).await;
        assert_eq!(listed, serde_json::json!([]));
        {
            let manager = crate::manager::lock(&shared);
            assert_eq!(manager.checkout_key_for_runtime_for_test(id), None);
            assert!(manager.info(id).is_none());
        }
        removal_teardown(&shared, &root);
    }

    /// HIGH #1 regression: the removal save must carry the live metadata of
    /// every surviving row. Archiving reaches the state file only through the
    /// merged projection, so a save that wrote core's bare candidate would
    /// read back un-archived here.
    #[tokio::test]
    async fn removals_preserve_surviving_session_metadata() {
        let fixture = removal_fixture_two_checkouts("survivor").await;
        let app = &fixture.app;

        let archived = app
            .clone()
            .oneshot(post_json(
                &format!("/sessions/{}/archive", fixture.main_id),
                "",
            ))
            .await
            .unwrap();
        assert_eq!(archived.status(), StatusCode::NO_CONTENT);
        let live = crate::manager::lock(&fixture.shared)
            .info(fixture.main_id)
            .unwrap();
        assert!(live.archived);

        let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        let executed = execute_previewed(app, fixture.worktree_key).await;
        assert_eq!(executed.status(), StatusCode::OK);
        let executed = body_json(executed).await;
        assert_eq!(
            executed["rows_removed"],
            serde_json::json!([{ "checkout": fixture.worktree_key }])
        );
        assert!(
            crate::manager::lock(&fixture.shared)
                .info(fixture.worktree_id)
                .is_none(),
            "the removed worktree runtime is still registered"
        );

        let reloaded = baude_core::persist::load_current_at(
            &fixture.root,
            &fixture.workspace.state_file("daemon-state"),
        )
        .unwrap();
        assert_eq!(reloaded.state.checkouts.len(), 1, "{:?}", reloaded.state);
        let survivor = &reloaded.state.checkouts[0];
        assert_eq!(survivor.key, fixture.main_key);
        assert!(
            survivor.session.archived,
            "the removal save regressed the survivor's archived flag"
        );
        assert_eq!(survivor.session.name, live.name);
        assert_eq!(survivor.session.branch, live.branch);

        let mut restored = Manager::new(REMOVAL_AGENT_CMD.into(), true);
        restored.restore_at(&fixture.root, &fixture.workspace);
        assert!(restored
            .preview_removal(RemovalTarget::Checkout(fixture.main_key))
            .is_ok());
        assert!(matches!(
            restored.preview_removal(RemovalTarget::Checkout(fixture.worktree_key)),
            Err(RemovalError::UnknownTarget(_))
        ));
        let after_restore = baude_core::persist::load_current_at(
            &fixture.root,
            &fixture.workspace.state_file("daemon-state"),
        )
        .unwrap();
        let survivor = &after_restore.state.checkouts[0];
        assert_eq!(survivor.key, fixture.main_key);
        assert!(survivor.session.archived);
        assert_eq!(survivor.session.name, live.name);
        assert_eq!(survivor.session.branch, live.branch);

        restored.kill_all_and_reap_for_test();
        removal_teardown(&fixture.shared, &fixture.root);
    }

    #[tokio::test]
    async fn removals_persistence_bookkeeping_matches_save_checked() {
        use baude_core::persist::AtomicFailure;

        let fixture = removal_fixture_two_checkouts("bookkeeping").await;
        let app = &fixture.app;
        let repo_path = fixture.repo.path().canonicalize().unwrap();

        let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        let first = execute_previewed(app, fixture.worktree_key).await;
        assert_status(
            first,
            StatusCode::OK,
            "POST /removals for the managed worktree",
            &AtomicFailure::Rename,
        )
        .await;
        assert!(
            !fixture.worktree_path.exists(),
            "the managed worktree directory survived its removal"
        );
        assert!(repo_path.is_dir(), "the main checkout must be kept");
        let status = crate::manager::lock(&fixture.shared).persistence_status();
        assert!(!status.dirty, "{:?}", status.error);
        assert_eq!(status.error, None);

        let report = preview_report(app, fixture.main_key).await;
        let main_pid = previewed_agent_pid(&report, fixture.main_key);
        assert!(
            pid_is_alive(main_pid),
            "the main runtime must be live before the failing removal"
        );
        crate::manager::lock(&fixture.shared).persist_at_for_test(
            &fixture.root,
            &fixture.workspace,
            Some(AtomicFailure::Rename),
        );
        let second = app
            .clone()
            .oneshot(post_json("/removals", &report.to_string()))
            .await
            .unwrap();
        assert_status(
            second,
            StatusCode::SERVICE_UNAVAILABLE,
            "POST /removals for the main checkout",
            &AtomicFailure::Rename,
        )
        .await;

        {
            let manager = crate::manager::lock(&fixture.shared);
            let status = manager.persistence_status();
            assert!(status.dirty);
            assert!(status.error.is_some_and(|error| !error.is_empty()));
            assert!(manager
                .preview_removal(RemovalTarget::Checkout(fixture.main_key))
                .is_ok());
            assert_eq!(
                manager.checkout_key_for_runtime_for_test(fixture.main_id),
                Some(fixture.main_key)
            );
        }
        let listed = body_json(app.clone().oneshot(get("/sessions")).await.unwrap()).await;
        let listed_ids: Vec<u64> = listed
            .as_array()
            .unwrap()
            .iter()
            .map(|session| session["id"].as_u64().unwrap())
            .collect();
        assert_eq!(listed_ids, vec![fixture.main_id]);
        // Restored is not running: core kills before it persists, so the
        // handle that came back belongs to a runtime that is already gone.
        assert!(
            wait_for_pid_gone(main_pid),
            "core kills before it persists, so the restored handle must be dead"
        );

        removal_teardown(&fixture.shared, &fixture.root);
    }

    #[tokio::test]
    async fn removals_execute_survives_a_fresh_restore() {
        let (root, _fixture, workspace, shared, app, _id, key) = removal_fixture("restore").await;
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let executed = execute_previewed(&app, key).await;
        assert_eq!(executed.status(), StatusCode::OK);

        let mut restored = Manager::new(REMOVAL_AGENT_CMD.into(), true);
        assert_eq!(restored.restore_at(&root, &workspace), 0);
        assert_eq!(restored.list().len(), 0);
        assert!(matches!(
            restored.preview_removal(RemovalTarget::Checkout(key)),
            Err(RemovalError::UnknownTarget(_))
        ));

        removal_teardown(&shared, &root);
    }

    /// Remove `target` over the two removal routes, asserting 200 on both,
    /// and return the executed report as core's own type.
    async fn removed_over_routes(
        app: &Router,
        target: &serde_json::Value,
    ) -> baude_core::removal::RemovalReport {
        let preview = preview_target(app, target).await;
        let (status, body) = removal_call(app, "/removals", &preview).await;
        assert_eq!(status, StatusCode::OK, "execute {target}: {body}");
        serde_json::from_str(&body)
            .unwrap_or_else(|error| panic!("the 200 body is a removal report: {error}: {body}"))
    }

    /// Every checkout entry `/rows` serves, across all repository parents.
    fn checkout_entries(rows: &serde_json::Value) -> Vec<serde_json::Value> {
        rows["repositories"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|parent| parent["checkouts"].as_array().unwrap().iter().cloned())
            .collect()
    }

    /// The checkout entries `/rows` serves whose `path` is `path`.
    fn checkout_entries_at(rows: &serde_json::Value, path: &Path) -> Vec<serde_json::Value> {
        checkout_entries(rows)
            .into_iter()
            .filter(|entry| entry["path"].as_str().map(Path::new) == Some(path))
            .collect()
    }

    /// The worktree a user makes by hand: `git worktree add -b <branch> <dir>`
    /// run from `main`, asserted to exit 0. The daemon is not involved.
    fn add_by_hand_worktree(main: &Path, dir: &Path, branch: &str) {
        assert!(!dir.exists(), "{}", dir.display());
        let added = Command::new("git")
            .arg("-C")
            .arg(main)
            .args(["worktree", "add", "-b", branch])
            .arg(dir)
            .output()
            .unwrap();
        assert_eq!(
            added.status.code(),
            Some(0),
            "git worktree add: {}",
            String::from_utf8_lossy(&added.stderr)
        );
    }

    /// Every regular file directly inside `dir` with its bytes, sorted by
    /// name: what a user's directory holds, read from disk.
    fn dir_files(dir: &Path) -> Vec<(String, Vec<u8>)> {
        let mut files: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| entry.file_type().unwrap().is_file())
            .map(|entry| {
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    std::fs::read(entry.path()).unwrap(),
                )
            })
            .collect();
        files.sort();
        files
    }

    /// A linked worktree the user made with git, opened by its path. It is a
    /// checkout of its repository that the daemon does not manage: the
    /// session records the repository's main worktree and the worktree fact
    /// from discovery, and removing the row keeps the directory.
    #[tokio::test]
    async fn by_hand_worktree_is_admitted_unmanaged_and_removed_with_its_directory_kept() {
        let (root, fixture, _workspace, shared, app) = removal_setup("by-hand");
        let main_path = fixture.path().canonicalize().unwrap();
        let by_hand = root.canonicalize().unwrap().join("by-hand");
        add_by_hand_worktree(&main_path, &by_hand, "by-hand");
        // The `.git` file and every checked-out file, with their bytes.
        let files_before = dir_files(&by_hand);
        assert!(files_before.len() > 1, "{files_before:?}");
        assert!(files_before.iter().any(|(name, _)| name == ".git"));

        // Admitted first, before any row of its repository is stored.
        let (status, body) = open_folder(&app, by_hand.to_str().unwrap(), None).await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "21-10 by-hand worktree pin: POST /sessions for the hand-made linked worktree {} \
             was refused: {body}",
            by_hand.display()
        );
        let info: serde_json::Value = serde_json::from_str(&body).unwrap();
        let id = info["id"].as_u64().unwrap();
        assert_eq!(info["cwd"].as_str(), by_hand.to_str(), "{info}");
        assert_eq!(info["repo_root"].as_str(), main_path.to_str(), "{info}");
        assert_eq!(info["is_worktree"], true, "{info}");

        let rows = rows_body(&app).await;
        assert_eq!(rows["standalone"], serde_json::json!([]), "{rows}");
        assert_eq!(rows["repositories"].as_array().unwrap().len(), 1, "{rows}");
        let entries = checkout_entries_at(&rows, &by_hand);
        assert_eq!(entries.len(), 1, "{rows}");
        let entry = &entries[0];
        assert_eq!(entry["session_id"].as_u64(), Some(id), "{entry}");
        assert_eq!(entry["role"], "managed_branch", "{entry}");
        assert_eq!(
            entry["managed_by_baude"], false,
            "21-10 by-hand worktree pin: a worktree the user made is never managed: {entry}"
        );

        // The main checkout joins the same repository row afterwards.
        let main_id = opened_folder_id(&app, &main_path).await;
        let rows = rows_body(&app).await;
        assert_eq!(rows["repositories"].as_array().unwrap().len(), 1, "{rows}");
        assert_eq!(checkout_entries(&rows).len(), 2, "{rows}");
        let main_entries = checkout_entries_at(&rows, &main_path);
        assert_eq!(main_entries.len(), 1, "{rows}");
        assert_eq!(main_entries[0]["role"], "main", "{rows}");
        assert_eq!(
            main_entries[0]["session_id"].as_u64(),
            Some(main_id),
            "{rows}"
        );

        // Removing the row ends its runtime and keeps the user's directory.
        let target = serde_json::json!({ "checkout": entry["checkout_key"] });
        let preview = preview_target(&app, &target).await;
        let agent_pid = only_runtime_pid(&preview);
        assert!(pid_is_alive(agent_pid));
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let removed = removed_over_routes(&app, &target).await;
        assert!(
            !removed.paths_deleted.contains(&by_hand),
            "21-10 by-hand worktree pin: removal must not delete the user's directory: \
             {removed:?}"
        );
        assert_eq!(removed.paths_deleted, Vec::<PathBuf>::new(), "{removed:?}");
        assert!(removed.paths_kept.contains(&by_hand), "{removed:?}");
        assert!(wait_for_pid_gone(agent_pid));
        assert!(by_hand.is_dir());
        assert_eq!(dir_files(&by_hand), files_before);
        let rows = rows_body(&app).await;
        assert_eq!(
            checkout_entries_at(&rows, &by_hand),
            Vec::<serde_json::Value>::new(),
            "{rows}"
        );
        assert_eq!(checkout_entries_at(&rows, &main_path).len(), 1, "{rows}");

        removal_teardown(&shared, &root);
    }

    /// The bytes `folder_fixture` writes to `todo.txt`, read back after a
    /// removal to prove the folder's contents were left alone.
    const FOLDER_TODO_BYTES: &[u8] = b"water the ferns\ncall the plumber\n";

    /// What a user really has when they open a plain folder: a directory
    /// `notes` that is not a git repository, holding `todo.txt`, behind a
    /// persisting daemon whose state file lives under the returned root. No
    /// row is seeded. Returns the root, the redirect owner, the canonicalized
    /// folder, the workspace, the shared manager and the router.
    #[must_use = "the returned FixtureRepo owns the redirect that contains this fixture; bind it \
                  to a named local that outlives every handler await"]
    fn folder_fixture(
        label: &str,
    ) -> (FixtureRoot, FixtureRepo, PathBuf, Workspace, Shared, Router) {
        let root = removal_root(label);
        // Root first, identity second, the order `initialized_repo_in_workspace`
        // acquires them in.
        let redirect = baude_core::testing::TestRedirect::new(&root);
        let identity = baude_core::workspace::override_for_test(
            &baude_core::persist::Config {
                workspace: Some("claude".to_string()),
                ..baude_core::persist::Config::default()
            },
            None,
        );
        let folder = root.join("notes");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("todo.txt"), FOLDER_TODO_BYTES).unwrap();
        let folder = folder.canonicalize().unwrap();

        // Precondition, asked of git and not assumed: a temp directory that
        // happens to sit inside a repository fails here, loudly, and never
        // reaches the wrong admission route.
        let probe = Command::new("git")
            .arg("-C")
            .arg(&folder)
            .args(["rev-parse", "--git-dir"])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&probe.stderr);
        assert!(
            !probe.status.success(),
            "the fixture folder {} sits inside a git repository",
            folder.display()
        );
        assert!(
            stderr.starts_with("fatal: not a git repository"),
            "git refused {} for another reason: {stderr}",
            folder.display()
        );

        let owner = FixtureRepo {
            repo: folder.clone(),
            _identity: identity,
            _redirect: redirect,
        };
        let (workspace, shared, app) = removal_daemon(&root);
        (root, owner, folder, workspace, shared, app)
    }

    /// 21-10 tracer. A plain folder opened over `POST /sessions` is one
    /// standalone row with a live runtime; the two removal routes remove the
    /// row and end the runtime, and the folder and its contents stay.
    #[tokio::test]
    async fn standalone_folder_session_is_removed_end_to_end() {
        let (root, owner, folder, workspace, shared, app) = folder_fixture("standalone-e2e");
        assert_eq!(owner.path(), folder.as_path());
        let folder_text = folder.to_str().unwrap().to_string();

        let created = app
            .clone()
            .oneshot(post_json(
                "/sessions",
                &serde_json::json!({ "repo": folder_text }).to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(created.status(), StatusCode::CREATED);
        let id = body_json(created).await["id"].as_u64().unwrap();

        // The standalone pin, asserted first so it is what goes red.
        let rows = rows_body(&app).await;
        let pinned = rows["repositories"].as_array().is_some_and(Vec::is_empty)
            && rows["standalone"]
                .as_array()
                .is_some_and(|entries| entries.len() == 1);
        assert!(
            pinned,
            "21-10 standalone pin: a plain folder is exactly one standalone row and no \
             repository row, but /rows served: {rows}"
        );
        let entry = &rows["standalone"][0];
        assert_rows_fields(
            entry,
            &[
                "archived",
                "display_name",
                "path",
                "session_id",
                "standalone_key",
            ],
        );
        assert_eq!(entry["session_id"].as_u64(), Some(id), "{entry}");
        assert_eq!(entry["path"].as_str(), Some(folder_text.as_str()));
        assert_eq!(entry["archived"], serde_json::json!(false));
        let key = entry["standalone_key"]
            .as_u64()
            .unwrap_or_else(|| panic!("standalone_key is a JSON number: {entry}"));
        let row = serde_json::json!({ "standalone": key });

        // D-09 Option B: `/sessions` lists the session and carries no row key.
        let sessions = body_json(app.clone().oneshot(get("/sessions")).await.unwrap()).await;
        let listed = sessions.as_array().unwrap();
        assert_eq!(listed.len(), 1, "{sessions}");
        assert_eq!(listed[0]["id"].as_u64(), Some(id));
        assert!(
            listed[0].get("standalone_key").is_none() && listed[0].get("checkout_key").is_none(),
            "{sessions}"
        );

        // Preview.
        let preview = preview_target(&app, &row).await;
        assert_eq!(preview["rows_removed"], serde_json::json!([row]));
        assert_eq!(
            report_paths(&preview, "paths_deleted"),
            Vec::<String>::new()
        );
        assert_eq!(
            report_paths(&preview, "paths_kept"),
            vec![folder_text.clone()]
        );
        let planned = preview["runtimes_killed"].as_array().unwrap();
        assert_eq!(planned.len(), 1, "{preview}");
        assert_eq!(planned[0]["row"], row, "{preview}");
        assert_eq!(
            preview["persistence"],
            serde_json::json!({ "outcome": "planned" })
        );
        assert!(
            preview["cleared"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["kind"] != "suppression_added"),
            "{preview}"
        );
        let agent_pid = planned[0]["agent_pid"]
            .as_u64()
            .unwrap_or_else(|| panic!("the planned runtime names its agent pid: {preview}"));
        assert!(pid_is_alive(agent_pid));

        // Execute, echoing the previewed report verbatim.
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let (status, body) = removal_call(&app, "/removals", &preview).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let executed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(executed["rows_removed"], preview["rows_removed"]);
        let killed = executed["runtimes_killed"].as_array().unwrap();
        assert_eq!(killed.len(), 1, "{executed}");
        assert_eq!(killed[0]["row"], row, "{executed}");
        assert_eq!(
            executed["persistence"],
            serde_json::json!({ "outcome": "saved" })
        );

        // The world afterwards.
        assert!(wait_for_pid_gone(agent_pid));
        assert!(folder.is_dir());
        assert_eq!(
            std::fs::read(folder.join("todo.txt")).unwrap(),
            FOLDER_TODO_BYTES
        );
        let rows = rows_body(&app).await;
        assert_eq!(rows["standalone"], serde_json::json!([]), "{rows}");
        assert_eq!(rows["repositories"], serde_json::json!([]), "{rows}");
        assert_eq!(session_ids(&app).await, Vec::<u64>::new());

        let mut restored = Manager::new(REMOVAL_AGENT_CMD.into(), true);
        assert_eq!(restored.restore_at(&root, &workspace), 0);
        assert_eq!(restored.list().len(), 0);
        let restored_rows = restored.rows();
        assert!(restored_rows.standalone.is_empty());
        assert!(restored_rows.repositories.is_empty());
        assert!(!baude_core::suppression::is_suppressed(
            &baude_core::persist::config_dir(),
            &folder
        ));

        removal_teardown(&shared, &root);
    }

    /// The command `recording_folder_fixture` hands its daemon for `root`.
    fn recording_agent_cmd(root: &Path) -> String {
        format!("sh {}", root.join("agent.sh").display())
    }

    /// `folder_fixture` with an agent double that records every launch. The
    /// command is `sh` followed by `agent.sh` in the test root; the script
    /// appends its whole argument list as one line to `launches.log` in that
    /// root and then replaces itself with `sleep 30`. It accepts every
    /// argument the daemon appends, so a continuation launch is recorded and
    /// not refused. Tests read the log to learn how many launches happened
    /// and whether two of them were given the same arguments.
    #[must_use = "the returned FixtureRepo owns the redirect that contains this fixture; bind it \
                  to a named local that outlives every handler await"]
    fn recording_folder_fixture(
        label: &str,
    ) -> (FixtureRoot, FixtureRepo, PathBuf, Workspace, Shared, Router) {
        let (root, owner, folder, workspace, _plain_shared, _plain_app) = folder_fixture(label);
        let root_text = root.to_str().unwrap();
        assert!(
            !root_text.contains(char::is_whitespace) && !root_text.contains('\''),
            "the recording agent command is spliced unquoted: {root_text}"
        );
        std::fs::write(
            root.join("agent.sh"),
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexec sleep 30\n",
                root.join("launches.log").display()
            ),
        )
        .unwrap();
        let shared: Shared = Arc::new(Mutex::new(Manager::new(recording_agent_cmd(&root), true)));
        crate::manager::lock(&shared).persist_at_for_test(&root, &workspace, None);
        let app = super::router(Arc::clone(&shared));
        (root, owner, folder, workspace, shared, app)
    }

    /// The lines of `launches.log`, read once at least `expected` launches
    /// are recorded or the five second bound has passed. The agent double
    /// writes its line a moment after the daemon reports the launch.
    fn launch_lines(root: &Path, expected: usize) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let lines: Vec<String> = std::fs::read_to_string(root.join("launches.log"))
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect();
            if lines.len() >= expected || Instant::now() >= deadline {
                return lines;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// A second persisting daemon over the same root and command, restored
    /// from the state file the first one wrote. The first instance is neither
    /// dropped nor asked to end anything first: its agent process is still
    /// alive when this one restores, which is the state a crashed daemon
    /// leaves. Callers `std::mem::forget` the first instance at their end.
    fn restarted_daemon(root: &Path, workspace: &Workspace, cmd: &str) -> (Shared, Router) {
        let mut manager = Manager::new(cmd.to_string(), true);
        manager.persist_at_for_test(root, workspace, None);
        manager.restore_at(root, workspace);
        let shared: Shared = Arc::new(Mutex::new(manager));
        let app = super::router(Arc::clone(&shared));
        (shared, app)
    }

    /// `POST /sessions` for a folder, returning the status and the raw body.
    async fn open_folder(app: &Router, repo: &str, name: Option<&str>) -> (StatusCode, String) {
        let mut body = serde_json::json!({ "repo": repo });
        if let Some(name) = name {
            body["name"] = serde_json::json!(name);
        }
        removal_call(app, "/sessions", &body).await
    }

    /// Open `folder` as a new session, asserting 201, and return its id.
    async fn opened_folder_id(app: &Router, folder: &Path) -> u64 {
        let (status, body) = open_folder(app, folder.to_str().unwrap(), None).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        serde_json::from_str::<serde_json::Value>(&body).unwrap()["id"]
            .as_u64()
            .unwrap()
    }

    /// The single standalone entry `/rows` serves, with no repository row.
    async fn only_standalone_row(app: &Router) -> serde_json::Value {
        let rows = rows_body(app).await;
        assert_eq!(rows["repositories"], serde_json::json!([]), "{rows}");
        let entries = rows["standalone"].as_array().unwrap();
        assert_eq!(entries.len(), 1, "{rows}");
        entries[0].clone()
    }

    fn standalone_key_of(entry: &serde_json::Value) -> u64 {
        entry["standalone_key"]
            .as_u64()
            .unwrap_or_else(|| panic!("standalone_key is a JSON number: {entry}"))
    }

    /// The agent pid of the one runtime a report plans to kill or killed.
    fn only_runtime_pid(report: &serde_json::Value) -> u64 {
        let runtimes = report["runtimes_killed"].as_array().unwrap();
        assert_eq!(runtimes.len(), 1, "{report}");
        runtimes[0]["agent_pid"]
            .as_u64()
            .unwrap_or_else(|| panic!("the runtime names its agent pid: {report}"))
    }

    async fn delete_session_status(app: &Router, id: u64) -> (StatusCode, String) {
        let res = app
            .clone()
            .oneshot(
                Request::delete(format!("/sessions/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    fn assert_folder_untouched(folder: &Path) {
        assert!(folder.is_dir(), "{} is gone", folder.display());
        assert_eq!(
            std::fs::read(folder.join("todo.txt")).unwrap(),
            FOLDER_TODO_BYTES
        );
    }

    /// Custody on close. `DELETE /sessions/{id}` on a folder session ends the
    /// runtime and keeps the row, closed; a daemon restart does not relaunch
    /// it; and the closed row is removed with nothing left to kill.
    #[tokio::test]
    async fn standalone_closed_row_stays_closed_across_a_restart_and_is_removable() {
        let (root, _owner, folder, workspace, shared, app) =
            recording_folder_fixture("standalone-closed");
        let id = opened_folder_id(&app, &folder).await;
        let key = standalone_key_of(&only_standalone_row(&app).await);
        let row = serde_json::json!({ "standalone": key });
        let agent_pid = only_runtime_pid(&preview_target(&app, &row).await);
        assert!(pid_is_alive(agent_pid));
        assert_eq!(launch_lines(&root, 1).len(), 1);

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let (status, body) = delete_session_status(&app, id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        assert!(wait_for_pid_gone(agent_pid));
        assert_eq!(session_ids(&app).await, Vec::<u64>::new());
        let entry = only_standalone_row(&app).await;
        assert_eq!(standalone_key_of(&entry), key);
        assert_eq!(entry["session_id"], serde_json::Value::Null, "{entry}");

        // The custody pin, asserted next so it is what goes red.
        let (status, body) = removal_call(&app, "/removals/preview", &row).await;
        let nothing_to_kill = status == StatusCode::OK
            && serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|report| report["runtimes_killed"].as_array().cloned())
                .is_some_and(|runtimes| runtimes.is_empty());
        assert!(
            nothing_to_kill,
            "21-10 custody pin: a closed folder row records no runtime, but its preview \
             returned {status}: {body}"
        );

        let (restarted, restarted_app) =
            restarted_daemon(&root, &workspace, &recording_agent_cmd(&root));
        let entry = only_standalone_row(&restarted_app).await;
        assert_eq!(standalone_key_of(&entry), key);
        assert_eq!(entry["session_id"], serde_json::Value::Null, "{entry}");
        assert_eq!(session_ids(&restarted_app).await, Vec::<u64>::new());
        let launches = launch_lines(&root, 1);
        assert_eq!(launches.len(), 1, "{launches:?}");

        let preview = preview_target(&restarted_app, &row).await;
        let (status, body) = removal_call(&restarted_app, "/removals", &preview).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let executed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(executed["rows_removed"], serde_json::json!([row]));
        assert_eq!(executed["runtimes_killed"], serde_json::json!([]));
        assert_folder_untouched(&folder);
        let rows = rows_body(&restarted_app).await;
        assert_eq!(rows["standalone"], serde_json::json!([]), "{rows}");

        std::mem::forget((shared, app));
        removal_teardown(&restarted, &root);
    }

    /// Custody across a daemon restart. The first daemon's agent is still
    /// alive when the second restores: the second ends it by its recorded
    /// identity, relaunches the row under the same key as a continuation and
    /// keeps the archive flag, and the relaunched row is removable.
    #[tokio::test]
    async fn standalone_restart_tears_down_the_recorded_runtime_and_relaunches() {
        let (root, _owner, folder, workspace, shared, app) =
            recording_folder_fixture("standalone-restart");
        let id = opened_folder_id(&app, &folder).await;
        let (status, body) = removal_call(
            &app,
            &format!("/sessions/{id}/archive"),
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        let key = standalone_key_of(&only_standalone_row(&app).await);
        let row = serde_json::json!({ "standalone": key });
        let first_pid = only_runtime_pid(&preview_target(&app, &row).await);
        assert!(pid_is_alive(first_pid));
        assert_eq!(launch_lines(&root, 1).len(), 1);

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let (restarted, restarted_app) =
            restarted_daemon(&root, &workspace, &recording_agent_cmd(&root));
        assert!(
            wait_for_pid_gone(first_pid),
            "the restart left the first daemon's agent running"
        );
        let entry = only_standalone_row(&restarted_app).await;
        assert_eq!(standalone_key_of(&entry), key);
        assert_eq!(entry["archived"], serde_json::json!(true), "{entry}");
        assert!(
            entry["session_id"].as_u64().is_some(),
            "21-10 custody pin: a folder session that was live at the restart is relaunched \
             under its row, but /rows served: {entry}"
        );

        let preview = preview_target(&restarted_app, &row).await;
        let second_pid = only_runtime_pid(&preview);
        assert_ne!(second_pid, first_pid);
        assert!(pid_is_alive(second_pid));
        let _restarted_reapers = crate::manager::lock(&restarted).runtime_reapers_for_test();
        let (status, body) = removal_call(&restarted_app, "/removals", &preview).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let executed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(only_runtime_pid(&executed), second_pid);
        assert!(wait_for_pid_gone(second_pid));
        assert_folder_untouched(&folder);
        let rows = rows_body(&restarted_app).await;
        assert_eq!(rows["standalone"], serde_json::json!([]), "{rows}");

        // The first launch was fresh and the second was a continuation.
        let launches = launch_lines(&root, 2);
        assert_eq!(launches.len(), 2, "{launches:?}");
        assert_ne!(launches[0], launches[1], "{launches:?}");

        std::mem::forget((shared, app));
        removal_teardown(&restarted, &root);
    }

    /// One row per folder. A repeated `POST /sessions` for a live folder is
    /// the same session; for a closed folder it reopens the same row.
    #[tokio::test]
    async fn standalone_reposting_a_folder_reuses_its_row() {
        let (root, _owner, folder, _workspace, shared, app) =
            recording_folder_fixture("standalone-repost");
        let id = opened_folder_id(&app, &folder).await;
        let first = only_standalone_row(&app).await;
        let key = standalone_key_of(&first);
        let admitted_name = first["display_name"].clone();

        // The same folder, spelled through a parent hop.
        let respelled = format!("{}/notes/../notes", root.display());
        let (status, body) = open_folder(&app, &respelled, Some("renamed by a repost")).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let reposted: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(reposted["id"].as_u64(), Some(id), "{reposted}");
        let entry = only_standalone_row(&app).await;
        assert_eq!(standalone_key_of(&entry), key);
        assert_eq!(entry["display_name"], admitted_name, "{entry}");
        assert_eq!(session_ids(&app).await, vec![id]);
        let launches = launch_lines(&root, 1);
        assert_eq!(launches.len(), 1, "{launches:?}");

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let (status, body) = delete_session_status(&app, id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        let (status, body) = open_folder(&app, folder.to_str().unwrap(), None).await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "21-10 custody pin: a closed folder row is reopened by a new POST /sessions, but \
             the daemon answered: {body}"
        );
        let reopened_id = serde_json::from_str::<serde_json::Value>(&body).unwrap()["id"]
            .as_u64()
            .unwrap();
        let entry = only_standalone_row(&app).await;
        assert_eq!(standalone_key_of(&entry), key);
        assert_eq!(entry["session_id"].as_u64(), Some(reopened_id), "{entry}");
        assert_eq!(entry["display_name"], admitted_name, "{entry}");
        assert_eq!(session_ids(&app).await, vec![reopened_id]);
        let launches = launch_lines(&root, 2);
        assert_eq!(launches.len(), 2, "{launches:?}");
        assert_ne!(launches[0], launches[1], "{launches:?}");

        removal_teardown(&shared, &root);
    }

    /// The restart route on a folder session whose agent died under the
    /// user. The relaunch stays owned by the row, so the row is removable.
    #[tokio::test]
    async fn standalone_restart_route_keeps_the_row_removable() {
        let (root, _owner, folder, _workspace, shared, app) =
            recording_folder_fixture("standalone-restart-route");
        let id = opened_folder_id(&app, &folder).await;
        let key = standalone_key_of(&only_standalone_row(&app).await);
        let row = serde_json::json!({ "standalone": key });
        let ended_pid = only_runtime_pid(&preview_target(&app, &row).await);
        assert!(pid_is_alive(ended_pid));
        assert_eq!(launch_lines(&root, 1).len(), 1);

        // End the agent from outside, the way it dies under a user.
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let killed = Command::new("kill")
            .arg(ended_pid.to_string())
            .status()
            .unwrap();
        assert!(killed.success());
        assert!(wait_for_pid_gone(ended_pid));

        // Restart refuses a session whose agent the daemon has not yet seen
        // exit; repeat until that refusal is over.
        let deadline = Instant::now() + Duration::from_secs(5);
        let (status, body) = loop {
            let (status, body) = removal_call(
                &app,
                &format!("/sessions/{id}/restart"),
                &serde_json::json!({}),
            )
            .await;
            if status != StatusCode::CONFLICT || Instant::now() >= deadline {
                break (status, body);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        };
        assert!(status.is_success(), "restart answered {status}: {body}");

        // The session id is read back; it is never assumed unchanged.
        let entry = only_standalone_row(&app).await;
        assert_eq!(standalone_key_of(&entry), key);
        let restarted_id = entry["session_id"].as_u64();
        assert!(
            restarted_id.is_some(),
            "21-10 custody pin: a restarted folder session stays owned by its row, but /rows \
             served: {entry}"
        );
        assert_eq!(session_ids(&app).await, vec![restarted_id.unwrap()]);

        let preview = preview_target(&app, &row).await;
        let relaunched_pid = only_runtime_pid(&preview);
        assert_ne!(relaunched_pid, ended_pid);
        assert!(pid_is_alive(relaunched_pid));
        let _relaunched_reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let (status, body) = removal_call(&app, "/removals", &preview).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let executed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(only_runtime_pid(&executed), relaunched_pid);
        assert!(wait_for_pid_gone(relaunched_pid));
        assert_folder_untouched(&folder);
        let rows = rows_body(&app).await;
        assert_eq!(rows["standalone"], serde_json::json!([]), "{rows}");

        removal_teardown(&shared, &root);
    }

    /// A folder deleted by hand while the daemon was down. The row is still
    /// served and still removable, and removal recreates nothing.
    #[tokio::test]
    async fn standalone_row_whose_folder_vanished_is_still_removable() {
        let (root, _owner, folder, workspace, shared, app) = folder_fixture("standalone-vanished");
        let folder_text = folder.to_str().unwrap().to_string();
        opened_folder_id(&app, &folder).await;
        let key = standalone_key_of(&only_standalone_row(&app).await);
        let row = serde_json::json!({ "standalone": key });
        let first_pid = only_runtime_pid(&preview_target(&app, &row).await);
        assert!(pid_is_alive(first_pid));

        std::fs::remove_dir_all(&folder).unwrap();
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let (restarted, restarted_app) = restarted_daemon(&root, &workspace, REMOVAL_AGENT_CMD);
        assert!(
            wait_for_pid_gone(first_pid),
            "the restart left the first daemon's agent running"
        );
        let entry = only_standalone_row(&restarted_app).await;
        assert_eq!(standalone_key_of(&entry), key);
        assert_eq!(entry["path"].as_str(), Some(folder_text.as_str()));
        assert_eq!(
            entry["session_id"],
            serde_json::Value::Null,
            "21-10 custody pin: a row whose folder vanished is served closed, but /rows \
             served: {entry}"
        );

        let preview = preview_target(&restarted_app, &row).await;
        assert_eq!(preview["runtimes_killed"], serde_json::json!([]));
        assert_eq!(
            report_paths(&preview, "paths_deleted"),
            Vec::<String>::new()
        );
        let (status, body) = removal_call(&restarted_app, "/removals", &preview).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let executed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(executed["rows_removed"], serde_json::json!([row]));
        let rows = rows_body(&restarted_app).await;
        assert_eq!(rows["standalone"], serde_json::json!([]), "{rows}");
        assert!(!folder.exists(), "removal recreated {}", folder.display());

        std::mem::forget((shared, app));
        removal_teardown(&restarted, &root);
    }

    /// Two executes of one previewed standalone report; exactly one commits
    /// and only it reports the kill. The loser either arrives while the
    /// winner holds the folder reservation and answers 503 busy, or arrives
    /// after the commit and finds the row gone, 404.
    #[tokio::test]
    async fn standalone_concurrent_removals_of_one_folder_commit_once() {
        let (root, _owner, folder, workspace, shared, app) =
            folder_fixture("standalone-concurrent");
        opened_folder_id(&app, &folder).await;
        let key = standalone_key_of(&only_standalone_row(&app).await);
        let row = serde_json::json!({ "standalone": key });
        let preview = preview_target(&app, &row).await;
        let agent_pid = only_runtime_pid(&preview);
        assert!(pid_is_alive(agent_pid));
        let body = preview.to_string();

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let (first, second) = tokio::join!(
            app.clone().oneshot(post_json("/removals", &body)),
            app.clone().oneshot(post_json("/removals", &body)),
        );
        let mut outcomes = Vec::new();
        for response in [first.unwrap(), second.unwrap()] {
            let status = response.status().as_u16();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            outcomes.push((status, String::from_utf8_lossy(&bytes).into_owned()));
        }
        let winners = outcomes.iter().filter(|(status, _)| *status == 200).count();
        assert_eq!(winners, 1, "exactly one removal commits: {outcomes:?}");
        let mut statuses: Vec<u16> = outcomes.iter().map(|(status, _)| *status).collect();
        statuses.sort_unstable();
        assert!(
            statuses == [200, 404] || statuses == [200, 503],
            "exactly one removal commits, the other finds the row gone or busy: {outcomes:?}"
        );
        let busy_body = format!("folder busy: {}", folder.canonicalize().unwrap().display());
        for (status, text) in &outcomes {
            if *status == 503 {
                assert_eq!(text, &busy_body, "{outcomes:?}");
            }
        }
        for (status, text) in &outcomes {
            let reports_a_kill = serde_json::from_str::<serde_json::Value>(text)
                .ok()
                .and_then(|value| value["runtimes_killed"].as_array().cloned())
                .is_some_and(|killed| !killed.is_empty());
            assert_eq!(reports_a_kill, *status == 200, "{outcomes:?}");
        }

        assert!(wait_for_pid_gone(agent_pid));
        assert_folder_untouched(&folder);
        let rows = rows_body(&app).await;
        assert_eq!(rows["standalone"], serde_json::json!([]), "{rows}");
        let mut restored = Manager::new(REMOVAL_AGENT_CMD.into(), true);
        assert_eq!(restored.restore_at(&root, &workspace), 0);
        assert!(restored.rows().standalone.is_empty());

        removal_teardown(&shared, &root);
    }

    /// The standalone sibling of `delete_teardown_failure_is_500_and_unknown_id_stays_404`.
    /// A folder session whose agent refuses to stop answers 500, keeps its
    /// session and its row, and is closed by the retry.
    #[tokio::test]
    async fn standalone_delete_teardown_failure_is_500_and_is_retryable() {
        let (root, _owner, folder, _workspace, shared, app) =
            folder_fixture("standalone-teardown-failure");
        let id = opened_folder_id(&app, &folder).await;
        let key = standalone_key_of(&only_standalone_row(&app).await);
        let row = serde_json::json!({ "standalone": key });
        let agent_pid = only_runtime_pid(&preview_target(&app, &row).await);
        crate::manager::lock(&shared)
            .fail_next_agent_teardown_for_test(id, "agent stop refused once");

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let (status, body) = delete_session_status(&app, id).await;
        assert_eq!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "21-10 custody pin: a folder session whose teardown fails answers 500: {body}"
        );
        assert!(body.contains("agent stop refused once"), "body={body}");
        assert_eq!(
            session_ids(&app).await,
            vec![id],
            "a failed teardown must keep the session"
        );
        let entry = only_standalone_row(&app).await;
        assert_eq!(standalone_key_of(&entry), key);
        assert_eq!(entry["session_id"].as_u64(), Some(id), "{entry}");

        // The failure is retryable: the next DELETE closes it for real.
        let (status, body) = delete_session_status(&app, id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        assert!(wait_for_pid_gone(agent_pid));
        let entry = only_standalone_row(&app).await;
        assert_eq!(standalone_key_of(&entry), key);
        assert_eq!(entry["session_id"], serde_json::Value::Null, "{entry}");
        let preview = preview_target(&app, &row).await;
        assert_eq!(preview["runtimes_killed"], serde_json::json!([]));
        // The closed session's id is unknown from then on.
        let (status, body) = delete_session_status(&app, id).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

        removal_teardown(&shared, &root);
    }

    /// The standalone sibling of the `DELETE` step of
    /// `real_atomic_persistence_failures_are_503_for_every_mutation`. A save
    /// that never replaced the file refuses the close before anything is
    /// ended; a save that replaced it but could not confirm durability ends
    /// the runtime and still answers 503.
    #[tokio::test]
    async fn standalone_delete_persistence_failure_is_503() {
        use baude_core::persist::{self, AtomicFailure};

        for (failure, committed, label) in [
            (AtomicFailure::Rename, false, "standalone-503-rename"),
            (AtomicFailure::DirectorySync, true, "standalone-503-sync"),
        ] {
            let (root, _owner, folder, workspace, shared, app) = folder_fixture(label);
            let id = opened_folder_id(&app, &folder).await;
            let key = standalone_key_of(&only_standalone_row(&app).await);
            let row = serde_json::json!({ "standalone": key });
            let agent_pid = only_runtime_pid(&preview_target(&app, &row).await);
            crate::manager::lock(&shared).persist_at_for_test(&root, &workspace, Some(failure));

            let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
            let (status, body) = delete_session_status(&app, id).await;
            assert_eq!(
                status,
                StatusCode::SERVICE_UNAVAILABLE,
                "21-10 custody pin: DELETE /sessions/{{id}} on a folder session under \
                 {failure:?}: {body}"
            );
            assert_eq!(
                crate::manager::lock(&shared).info(id).is_none(),
                committed,
                "{failure:?}"
            );
            let retained = persist::load_current_at(&root, &workspace.state_file("daemon-state"))
                .unwrap()
                .state;
            assert_eq!(retained.standalone_sessions.len(), 1, "{failure:?}");
            assert_eq!(
                retained.standalone_sessions[0].owned_runtime().is_some(),
                !committed,
                "{failure:?}"
            );
            let entry = only_standalone_row(&app).await;
            assert_eq!(standalone_key_of(&entry), key);
            if committed {
                assert!(wait_for_pid_gone(agent_pid), "{failure:?}");
                assert_eq!(entry["session_id"], serde_json::Value::Null, "{entry}");
            } else {
                assert!(pid_is_alive(agent_pid), "{failure:?}");
                assert_eq!(entry["session_id"].as_u64(), Some(id), "{entry}");
                // With the disk healthy again the same close goes through.
                crate::manager::lock(&shared).persist_at_for_test(&root, &workspace, None);
                let (status, body) = delete_session_status(&app, id).await;
                assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
                assert!(wait_for_pid_gone(agent_pid), "{failure:?}");
            }

            removal_teardown(&shared, &root);
        }
    }

    /// A save that fails just after a folder's agent was started. Opening a
    /// folder saves three times: the row, the started launch, and the mark
    /// that the launch is running. The first two go through here and the
    /// third fails, so the daemon stops what it started. The row must then
    /// record no runtime, in memory and in the state file: nothing may claim
    /// a process the daemon itself ended.
    #[tokio::test]
    async fn standalone_open_whose_running_save_fails_leaves_no_recorded_runtime() {
        use baude_core::persist::{self, AtomicFailure};

        for (label, failure, failing_saves) in [
            // One save is lost and the disk is fine again.
            ("standalone-release-rename", AtomicFailure::Rename, 1),
            // Every save from then on replaces the file and cannot confirm
            // it is durable.
            (
                "standalone-release-sync",
                AtomicFailure::DirectorySync,
                usize::MAX,
            ),
        ] {
            let (root, _owner, folder, workspace, shared, app) = folder_fixture(label);
            crate::manager::lock(&shared).fail_saves_after_for_test(2, failing_saves, failure);

            let (status, body) = open_folder(&app, folder.to_str().unwrap(), None).await;
            assert_ne!(status, StatusCode::CREATED, "{failure:?}: {body}");
            assert_eq!(
                session_ids(&app).await,
                Vec::<u64>::new(),
                "{failure:?}: the open failed, so no session is listed"
            );

            // The folder keeps its row, closed.
            let entry = only_standalone_row(&app).await;
            let key = standalone_key_of(&entry);
            let row = serde_json::json!({ "standalone": key });
            assert_eq!(entry["session_id"], serde_json::Value::Null, "{entry}");
            let preview = preview_target(&app, &row).await;
            assert_eq!(
                preview["runtimes_killed"],
                serde_json::json!([]),
                "{failure:?}: the daemon ended the launch it started, so removing the row has \
                 nothing left to kill: {preview}"
            );
            let retained = persist::load_current_at(&root, &workspace.state_file("daemon-state"))
                .unwrap()
                .state;
            assert_eq!(retained.standalone_sessions.len(), 1, "{failure:?}");
            assert_eq!(
                retained.standalone_sessions[0].owned_runtime(),
                None,
                "{failure:?}: the state file still records the ended launch"
            );

            // With the disk healthy again the folder opens under the same row.
            crate::manager::lock(&shared).persist_at_for_test(&root, &workspace, None);
            let id = opened_folder_id(&app, &folder).await;
            let entry = only_standalone_row(&app).await;
            assert_eq!(standalone_key_of(&entry), key);
            assert_eq!(entry["session_id"].as_u64(), Some(id), "{entry}");
            let reopened = preview_target(&app, &row).await;
            assert!(pid_is_alive(only_runtime_pid(&reopened)), "{reopened}");

            removal_teardown(&shared, &root);
        }
    }

    /// The paths of the `kind` items an executed report cleared.
    fn cleared_paths(
        report: &baude_core::removal::RemovalReport,
        kind: baude_core::removal::ClearingKind,
    ) -> Vec<PathBuf> {
        report
            .cleared
            .iter()
            .filter(|item| item.kind == kind)
            .map(|item| item.path.clone())
            .collect()
    }

    /// The one path an executed report says it suppressed. Every suppressed
    /// path in these tests comes from here and none is rebuilt by a test.
    fn suppression_added_path(report: &baude_core::removal::RemovalReport) -> PathBuf {
        let added = cleared_paths(report, baude_core::removal::ClearingKind::SuppressionAdded);
        assert_eq!(
            added.len(),
            1,
            "exactly one suppression entry was written: {report:?}"
        );
        added[0].clone()
    }

    /// Whether the store under the test root holds an entry for `path`.
    fn reads_suppressed(path: &Path) -> bool {
        baude_core::suppression::is_suppressed(&baude_core::persist::config_dir(), path)
    }

    /// D-11 lift rule. An explicit admission lifts the entry for exactly the
    /// path it admits. A refused request and a branch recreated on a new
    /// path lift nothing.
    #[tokio::test]
    async fn suppression_explicit_admission_lifts_the_exact_path() {
        let fixture = removal_fixture_two_checkouts("suppress-lift").await;
        let app = &fixture.app;
        let main_path = fixture.repo.path().canonicalize().unwrap();

        // A managed worktree removed with its directory: P.
        let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        let removed = removed_over_routes(
            app,
            &serde_json::json!({ "checkout": fixture.worktree_key }),
        )
        .await;
        let p = suppression_added_path(&removed);
        assert!(!removed.paths_deleted.is_empty(), "{removed:?}");
        assert!(!p.exists(), "{}", p.display());
        assert!(reads_suppressed(&p), "{}", p.display());

        // A refused request lifts nothing: nothing is at P to admit.
        let (status, body) = open_folder(app, p.to_str().unwrap(), None).await;
        assert_ne!(status, StatusCode::CREATED, "{body}");
        assert!(!p.exists(), "{}", p.display());
        assert!(reads_suppressed(&p), "{}", p.display());

        // Recreating the branch is not a lift: it lands on a new path.
        let (status, body) = removal_call(
            app,
            "/sessions",
            &serde_json::json!({ "repo": main_path, "worktree": "topic" }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let recreated_id = serde_json::from_str::<serde_json::Value>(&body).unwrap()["id"]
            .as_u64()
            .unwrap();
        let rows = rows_body(app).await;
        let recreated = rows_checkout_for_session(&rows, recreated_id);
        let recreated_path = PathBuf::from(recreated["path"].as_str().unwrap());
        assert_ne!(recreated_path, p, "{rows}");
        assert!(!p.exists(), "{}", p.display());
        assert!(reads_suppressed(&p), "{}", p.display());
        assert!(
            !reads_suppressed(&recreated_path),
            "{}",
            recreated_path.display()
        );

        // A worktree the user made by hand, removed with its directory kept: Q.
        let by_hand = fixture.root.canonicalize().unwrap().join("by-hand");
        add_by_hand_worktree(&main_path, &by_hand, "by-hand");
        let by_hand_id = opened_folder_id(app, &by_hand).await;
        let rows = rows_body(app).await;
        let by_hand_entries = checkout_entries_at(&rows, &by_hand);
        assert_eq!(by_hand_entries.len(), 1, "{rows}");
        assert_eq!(
            by_hand_entries[0]["session_id"].as_u64(),
            Some(by_hand_id),
            "{rows}"
        );
        let _by_hand_reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        let removed = removed_over_routes(
            app,
            &serde_json::json!({ "checkout": by_hand_entries[0]["checkout_key"] }),
        )
        .await;
        assert_eq!(removed.paths_deleted, Vec::<PathBuf>::new(), "{removed:?}");
        assert!(removed.paths_kept.contains(&by_hand), "{removed:?}");
        let q = suppression_added_path(&removed);
        assert!(by_hand.is_dir());
        assert!(by_hand.join(".git").is_file());
        assert!(q.is_dir(), "{}", q.display());
        assert!(reads_suppressed(&q), "{}", q.display());

        // The suppression pin: the directory is present throughout, and the
        // only thing that changes between the two readings is the admission.
        let (status, body) = open_folder(app, q.to_str().unwrap(), None).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert!(q.is_dir(), "{}", q.display());
        assert!(
            !reads_suppressed(&q),
            "21-10 suppression pin: an explicit POST /sessions admitted {} and its \
             suppression entry is still in the store",
            q.display()
        );
        let rows = rows_body(app).await;
        assert_eq!(checkout_entries_at(&rows, &q).len(), 1, "{rows}");

        // Admitting Q lifted Q and nothing else.
        assert!(!p.exists(), "{}", p.display());
        assert!(reads_suppressed(&p), "{}", p.display());

        removal_teardown(&fixture.shared, &fixture.root);
    }

    /// D-11 write rule, the direction a user sees: removing the repository
    /// parent drops the entry its removed child left behind.
    #[tokio::test]
    async fn suppression_parent_removal_drops_the_child_entry() {
        let fixture = removal_fixture_two_checkouts("suppress-parent").await;
        let app = &fixture.app;

        let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        let removed = removed_over_routes(
            app,
            &serde_json::json!({ "checkout": fixture.worktree_key }),
        )
        .await;
        let p = suppression_added_path(&removed);
        assert!(!p.exists(), "{}", p.display());
        assert!(reads_suppressed(&p), "{}", p.display());

        let rows = rows_body(app).await;
        let parents = rows["repositories"].as_array().unwrap();
        assert_eq!(parents.len(), 1, "{rows}");
        let removed = removed_over_routes(
            app,
            &serde_json::json!({ "repository": parents[0]["repository_key"] }),
        )
        .await;
        assert!(
            !cleared_paths(
                &removed,
                baude_core::removal::ClearingKind::SuppressionDropped
            )
            .is_empty(),
            "{removed:?}"
        );
        assert!(!p.exists(), "{}", p.display());
        assert!(!reads_suppressed(&p), "{}", p.display());

        removal_teardown(&fixture.shared, &fixture.root);
    }

    /// D-11: nothing but an explicit admission lifts. A daemon restart admits
    /// no row for a removed path, relaunches what was running, and leaves
    /// every entry in the store, including one for a row it does relaunch.
    #[tokio::test]
    async fn suppression_restart_admits_nothing_and_lifts_nothing() {
        let fixture = removal_fixture_two_checkouts("suppress-restart").await;
        let app = &fixture.app;
        let main_path = fixture.repo.path().canonicalize().unwrap();
        let before = checkout_entries(&rows_body(app).await).len();

        let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        let removed = removed_over_routes(
            app,
            &serde_json::json!({ "checkout": fixture.worktree_key }),
        )
        .await;
        let p = suppression_added_path(&removed);
        assert!(!p.exists(), "{}", p.display());
        assert!(reads_suppressed(&p), "{}", p.display());

        // An entry for the main checkout, written the way the TUI's removal
        // writes one through core: the path, and the repository's common
        // directory as git reports it for that path.
        let common_dir = PathBuf::from(
            git_read(
                &main_path,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
            .expect("git reports the main checkout's common directory"),
        );
        baude_core::suppression::suppress(
            &baude_core::persist::config_dir(),
            &main_path,
            &common_dir,
            baude_core::meta::now_unix_ms(),
        )
        .unwrap();
        assert!(reads_suppressed(&main_path));

        let (restarted, restarted_app) =
            restarted_daemon(&fixture.root, &fixture.workspace, REMOVAL_AGENT_CMD);
        let rows = rows_body(&restarted_app).await;
        let entries = checkout_entries(&rows);
        assert_eq!(entries.len(), before - 1, "{rows}");
        assert_eq!(
            checkout_entries_at(&rows, &p),
            Vec::<serde_json::Value>::new(),
            "{rows}"
        );
        let main_entries = checkout_entries_at(&rows, &main_path);
        assert_eq!(main_entries.len(), 1, "{rows}");
        assert!(
            main_entries[0]["session_id"].is_u64(),
            "the restart relaunched the main checkout: {rows}"
        );
        assert!(!p.exists(), "{}", p.display());
        assert!(reads_suppressed(&p), "{}", p.display());
        assert!(reads_suppressed(&main_path), "{}", main_path.display());

        crate::manager::lock(&fixture.shared).kill_all_and_reap_for_test();
        removal_teardown(&restarted, &fixture.root);
    }

    /// D-11 write rule: a standalone row writes no entry of its own, so a
    /// removed folder is admitted again at once.
    #[tokio::test]
    async fn suppression_standalone_removal_writes_no_entry() {
        let (root, _owner, folder, _workspace, shared, app) = folder_fixture("suppress-standalone");
        opened_folder_id(&app, &folder).await;
        let key = standalone_key_of(&only_standalone_row(&app).await);

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let removed = removed_over_routes(&app, &serde_json::json!({ "standalone": key })).await;
        assert_eq!(
            cleared_paths(
                &removed,
                baude_core::removal::ClearingKind::SuppressionAdded
            ),
            Vec::<PathBuf>::new(),
            "{removed:?}"
        );
        assert!(folder.is_dir());
        assert!(!reads_suppressed(&folder));

        let id = opened_folder_id(&app, &folder).await;
        let entry = only_standalone_row(&app).await;
        assert_eq!(entry["session_id"].as_u64(), Some(id), "{entry}");

        removal_teardown(&shared, &root);
    }

    /// The repository's common directory as `git rev-parse --git-common-dir`
    /// prints it for `checkout`, made absolute against `checkout` when git
    /// prints it relative, as it does for a main checkout.
    fn printed_common_dir(checkout: &Path) -> PathBuf {
        let printed = PathBuf::from(
            git_read(checkout, &["rev-parse", "--git-common-dir"])
                .expect("git reports the checkout's common directory"),
        );
        if printed.is_absolute() {
            printed
        } else {
            checkout.join(printed)
        }
    }

    /// An entry for `checkout`, written the way core's clear stage writes
    /// one: the checkout path and its repository's common directory.
    fn seed_entry(checkout: &Path) {
        baude_core::suppression::suppress(
            &baude_core::persist::config_dir(),
            checkout,
            &printed_common_dir(checkout),
            1,
        )
        .unwrap();
        assert!(reads_suppressed(checkout), "{}", checkout.display());
    }

    /// A daemon admission of a subfolder of a checkout lifts the entry for
    /// that checkout's root, the key the TUI lifts for the same folder. The
    /// daemon stores the subfolder itself on the row it admits, so a lift
    /// keyed on the stored path would leave the checkout's entry behind. An
    /// entry for a sibling worktree of the same repository stays.
    #[tokio::test]
    async fn suppression_daemon_subfolder_admission_lifts_the_checkout_entry() {
        let (root, fixture, _workspace, shared, app) = removal_setup("suppress-subfolder");
        let base = root.canonicalize().unwrap();

        // A git-init repository with two worktrees the user made by hand.
        let main_path = fixture.path().canonicalize().unwrap();
        let by_hand = base.join("by-hand");
        add_by_hand_worktree(&main_path, &by_hand, "by-hand");
        let by_hand_sibling = base.join("by-hand-sibling");
        add_by_hand_worktree(&main_path, &by_hand_sibling, "by-hand-sibling");

        // The cloned shape: its managed branch worktree and, as the sibling,
        // its managed default worktree.
        let topology = baude_core::testing::cloned_topology(&base);

        for (checkout, sibling) in [
            (&by_hand, &by_hand_sibling),
            (&topology.managed_worktree, &topology.default_worktree),
        ] {
            let sub = checkout.join("sub");
            std::fs::create_dir_all(&sub).unwrap();
            seed_entry(checkout);
            seed_entry(sibling);

            let (status, body) = open_folder(&app, sub.to_str().unwrap(), None).await;
            assert_eq!(
                status,
                StatusCode::CREATED,
                "POST /sessions {}: {body}",
                sub.display()
            );
            assert!(
                !reads_suppressed(checkout),
                "admitting the subfolder {} left the entry for its checkout {} in the store",
                sub.display(),
                checkout.display()
            );
            assert!(
                reads_suppressed(sibling),
                "admitting {} lifted the sibling entry {}",
                sub.display(),
                sibling.display()
            );
        }

        removal_teardown(&shared, &root);
    }

    /// The worktree path `git worktree list --porcelain`, run in `main`,
    /// prints for the worktree checked out on `branch`.
    fn porcelain_path_on_branch(main: &Path, branch: &str) -> PathBuf {
        let listed = git_read(main, &["worktree", "list", "--porcelain"])
            .expect("git lists the repository's worktrees");
        let wanted = format!("branch refs/heads/{branch}");
        let matching: Vec<PathBuf> = listed
            .split("\n\n")
            .filter(|block| block.lines().any(|line| line == wanted))
            .filter_map(|block| {
                block
                    .lines()
                    .find_map(|line| line.strip_prefix("worktree "))
                    .map(PathBuf::from)
            })
            .collect();
        assert_eq!(matching.len(), 1, "one worktree on {branch}: {listed}");
        matching[0].clone()
    }

    /// The cross-client write side: a removal over REST writes exactly the
    /// entry the TUI's admission sweep reads. One entry, keyed on the path
    /// git lists for the removed worktree, tagged with the repository's
    /// common directory, with no primary member, for a directory that is
    /// still there for a sweep to find.
    #[tokio::test]
    async fn suppression_daemon_removal_writes_the_entry_the_tui_sweep_reads() {
        let (root, fixture, _workspace, shared, app) = removal_setup("suppress-shape");
        let config = baude_core::persist::config_dir();
        let main_path = fixture.path().canonicalize().unwrap();
        let by_hand = root.canonicalize().unwrap().join("by-hand");
        add_by_hand_worktree(&main_path, &by_hand, "by-hand");

        opened_folder_id(&app, &main_path).await;
        let by_hand_id = opened_folder_id(&app, &by_hand).await;
        let rows = rows_body(&app).await;
        let entries = checkout_entries_at(&rows, &by_hand);
        assert_eq!(entries.len(), 1, "{rows}");
        assert_eq!(
            entries[0]["session_id"].as_u64(),
            Some(by_hand_id),
            "{rows}"
        );
        assert!(!baude_core::suppression::file_path(&config).exists());

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        removed_over_routes(
            &app,
            &serde_json::json!({ "checkout": entries[0]["checkout_key"] }),
        )
        .await;

        let listed = porcelain_path_on_branch(&main_path, "by-hand");
        let text = std::fs::read_to_string(baude_core::suppression::file_path(&config)).unwrap();
        let store: serde_json::Value = serde_json::from_str(&text).unwrap();
        let written = store["entries"].as_object().expect("an entries object");
        assert_eq!(written.len(), 1, "{store}");
        let (key, entry) = written.iter().next().unwrap();
        assert_eq!(
            key,
            &baude_core::breadcrumbs::folder_key(&listed),
            "{store}"
        );
        assert_eq!(
            entry["repository_common_dir"].as_str(),
            Some(baude_core::breadcrumbs::folder_key(&printed_common_dir(&main_path)).as_str()),
            "{store}"
        );
        assert_eq!(entry.get("primary"), None, "{store}");
        assert!(by_hand.is_dir(), "{}", by_hand.display());
        assert!(
            baude_core::suppression::is_suppressed(&config, &listed),
            "{}",
            listed.display()
        );

        removal_teardown(&shared, &root);
    }

    /// The cross-client lift side: an entry written exactly as core's clear
    /// stage writes one, by whichever client removed the row, is gone once
    /// the daemon admits that path.
    #[tokio::test]
    async fn suppression_daemon_admission_lifts_an_entry_any_client_wrote() {
        let (root, fixture, _workspace, shared, app) = removal_setup("suppress-any-client");
        let config = baude_core::persist::config_dir();
        let main_path = fixture.path().canonicalize().unwrap();
        let by_hand = root.canonicalize().unwrap().join("by-hand");
        add_by_hand_worktree(&main_path, &by_hand, "by-hand");

        baude_core::suppression::suppress(
            &config,
            &by_hand,
            &printed_common_dir(&by_hand),
            baude_core::meta::now_unix_ms(),
        )
        .unwrap();
        assert!(reads_suppressed(&by_hand), "{}", by_hand.display());

        let (status, body) = open_folder(&app, by_hand.to_str().unwrap(), None).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert!(
            !reads_suppressed(&by_hand),
            "POST /sessions admitted {} and its entry is still in the store",
            by_hand.display()
        );
        let text = std::fs::read_to_string(baude_core::suppression::file_path(&config)).unwrap();
        let store: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(store["entries"], serde_json::json!({}), "{store}");

        removal_teardown(&shared, &root);
    }

    /// A folder an earlier daemon stored as an unavailable repository plus a
    /// checkout keeps that shape, takes a second session into the same
    /// repository row, and becomes a standalone row only after that
    /// repository row is removed.
    #[tokio::test]
    async fn standalone_earlier_folder_row_keeps_its_shape_and_is_removable() {
        let (root, _owner, folder, _workspace, shared, app) = folder_fixture("standalone-earlier");
        let folder_text = folder.to_str().unwrap();
        let first_id = crate::manager::lock(&shared)
            .create_pre_plan_folder_session_for_test(&folder, None)
            .unwrap_or_else(|error| panic!("the earlier shape is stored and launched: {error}"));

        // Served verbatim.
        let rows = rows_body(&app).await;
        assert_eq!(rows["standalone"], serde_json::json!([]), "{rows}");
        let parents = rows["repositories"].as_array().unwrap();
        assert_eq!(parents.len(), 1, "{rows}");
        let children = parents[0]["checkouts"].as_array().unwrap();
        assert_eq!(children.len(), 1, "{rows}");
        assert_eq!(children[0]["path"].as_str(), Some(folder_text), "{rows}");
        assert_eq!(children[0]["role"], "managed_branch", "{rows}");
        assert_eq!(children[0]["session_id"].as_u64(), Some(first_id), "{rows}");
        let repository_key = parents[0]["repository_key"].clone();

        // A second session joins the stored repository row.
        let second_id = opened_folder_id(&app, &folder).await;
        assert_ne!(second_id, first_id);
        let rows = rows_body(&app).await;
        assert_eq!(rows["standalone"], serde_json::json!([]), "{rows}");
        let parents = rows["repositories"].as_array().unwrap();
        assert_eq!(parents.len(), 1, "{rows}");
        assert_eq!(parents[0]["repository_key"], repository_key, "{rows}");
        assert_eq!(
            parents[0]["checkouts"].as_array().unwrap().len(),
            2,
            "{rows}"
        );

        // Removing the repository row frees the folder and keeps it.
        let target = serde_json::json!({ "repository": repository_key });
        let preview = preview_target(&app, &target).await;
        let agent_pids: Vec<u64> = preview["runtimes_killed"]
            .as_array()
            .unwrap()
            .iter()
            .map(|killed| killed["agent_pid"].as_u64().unwrap())
            .collect();
        assert_eq!(agent_pids.len(), 2, "{preview}");
        for pid in &agent_pids {
            assert!(pid_is_alive(*pid), "{preview}");
        }
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let (status, body) = removal_call(&app, "/removals", &preview).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let executed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            executed["rows_removed"].as_array().unwrap().len(),
            3,
            "{executed}"
        );
        assert_eq!(
            executed["runtimes_killed"].as_array().unwrap().len(),
            2,
            "{executed}"
        );
        for pid in &agent_pids {
            assert!(wait_for_pid_gone(*pid), "{executed}");
        }
        assert_folder_untouched(&folder);
        let rows = rows_body(&app).await;
        assert_eq!(rows["repositories"], serde_json::json!([]), "{rows}");
        assert_eq!(rows["standalone"], serde_json::json!([]), "{rows}");

        // Only now is the path free for a standalone row.
        let third_id = opened_folder_id(&app, &folder).await;
        let entry = only_standalone_row(&app).await;
        assert_eq!(entry["session_id"].as_u64(), Some(third_id), "{entry}");
        assert_eq!(entry["path"].as_str(), Some(folder_text), "{entry}");

        removal_teardown(&shared, &root);
    }

    /// The folder a user is left with after deleting a repository but not
    /// its worktree: a `.git` file pointing at nothing. Git says it is not a
    /// repository, so it is one standalone row and no repository row.
    #[tokio::test]
    async fn standalone_stale_worktree_folder_is_admitted_without_a_repository() {
        let (root, _owner, _notes, _workspace, shared, app) = folder_fixture("standalone-stale");
        let canonical_root = root.canonicalize().unwrap();
        let repo = committed_repo(&canonical_root);
        let stale = canonical_root.join("stale");
        git(
            &repo,
            &["worktree", "add", "-b", "stale", stale.to_str().unwrap()],
        );
        assert!(stale.join(".git").is_file());
        assert_eq!(std::fs::read(stale.join("file")).unwrap(), b"one");
        std::fs::remove_dir_all(&repo).unwrap();
        assert!(!repo.exists());
        assert!(stale.join(".git").is_file());
        assert_eq!(std::fs::read(stale.join("file")).unwrap(), b"one");

        let probe = Command::new("git")
            .arg("-C")
            .arg(&stale)
            .args(["rev-parse", "--git-dir"])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&probe.stderr);
        assert!(!probe.status.success(), "{stderr}");
        // Older git says `not a git repository` here and newer git says
        // `gitfile does not point to a valid repository`; admission must
        // treat both as no repository.
        assert!(
            baude_core::git::is_not_repository_stderr(&stderr),
            "git refused {} for another reason: {stderr}",
            stale.display()
        );

        let id = opened_folder_id(&app, &stale).await;
        let entry = only_standalone_row(&app).await;
        assert_eq!(entry["session_id"].as_u64(), Some(id), "{entry}");
        assert_eq!(entry["path"].as_str(), stale.to_str(), "{entry}");

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let removed = removed_over_routes(
            &app,
            &serde_json::json!({ "standalone": standalone_key_of(&entry) }),
        )
        .await;
        assert_eq!(removed.rows_removed.len(), 1, "{removed:?}");
        assert!(stale.is_dir());
        assert!(stale.join(".git").is_file());
        assert_eq!(std::fs::read(stale.join("file")).unwrap(), b"one");
        let rows = rows_body(&app).await;
        assert_eq!(rows["standalone"], serde_json::json!([]), "{rows}");
        assert_eq!(rows["repositories"], serde_json::json!([]), "{rows}");

        removal_teardown(&shared, &root);
    }

    /// API-01 concurrency edge. Both requests carry the same previewed report.
    /// The loser either arrives while the winner holds the repository
    /// reservation, from its first lock scope until after its commit, and
    /// answers 503 busy, or arrives after the commit and finds the row gone,
    /// 404. The fresh restore at the end is what witnesses that no partial
    /// state is readable: core leaves the state untouched on a failure and
    /// persists with one atomic save.
    #[tokio::test]
    async fn removals_concurrent_execute_of_the_same_row_commits_once() {
        let (root, fixture, workspace, shared, app, id, key) = removal_fixture("concurrent").await;
        let main_checkout = fixture.path().canonicalize().unwrap();
        let report = preview_report(&app, key).await;
        let agent_pid = previewed_agent_pid(&report, key);
        assert!(pid_is_alive(agent_pid));
        let body = report.to_string();

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let (first, second) = tokio::join!(
            app.clone().oneshot(post_json("/removals", &body)),
            app.clone().oneshot(post_json("/removals", &body)),
        );
        let mut outcomes = Vec::new();
        for response in [first.unwrap(), second.unwrap()] {
            let status = response.status().as_u16();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            outcomes.push((status, String::from_utf8_lossy(&bytes).into_owned()));
        }
        outcomes.sort();
        let statuses: Vec<u16> = outcomes.iter().map(|(status, _)| *status).collect();
        assert!(
            statuses == [200, 404] || statuses == [200, 503],
            "one removal must win and the other must find the row gone or busy: {outcomes:?}"
        );
        if statuses[1] == 503 {
            assert_eq!(
                outcomes[1].1,
                format!("repository busy: {}", main_checkout.display()),
                "{outcomes:?}"
            );
        }

        // One kill: the process is gone, and only the winner reports it.
        assert!(
            wait_for_pid_gone(agent_pid),
            "the removed runtime's agent process is still alive"
        );
        let kills_reported = outcomes
            .iter()
            .filter(|(_, text)| {
                serde_json::from_str::<serde_json::Value>(text)
                    .ok()
                    .and_then(|value| value["runtimes_killed"].as_array().cloned())
                    .is_some_and(|killed| !killed.is_empty())
            })
            .count();
        assert_eq!(kills_reported, 1, "{outcomes:?}");
        let winner: serde_json::Value = serde_json::from_str(&outcomes[0].1).unwrap();
        assert_eq!(winner["planned"], false);
        assert_eq!(
            winner["persistence"],
            serde_json::json!({ "outcome": "saved" })
        );

        // One save: a second kill would have reported a survived runtime and
        // a second persist would have left an error behind.
        {
            let manager = crate::manager::lock(&shared);
            let status = manager.persistence_status();
            assert_eq!(status.error, None);
            assert!(!status.dirty);
            assert!(manager.info(id).is_none());
            assert_eq!(manager.checkout_key_for_runtime_for_test(id), None);
        }
        let mut restored = Manager::new(REMOVAL_AGENT_CMD.into(), true);
        assert_eq!(restored.restore_at(&root, &workspace), 0);
        assert!(matches!(
            restored.preview_removal(RemovalTarget::Checkout(key)),
            Err(RemovalError::UnknownTarget(_))
        ));

        removal_teardown(&shared, &root);
    }

    #[tokio::test]
    async fn removals_preview_leaves_the_state_file_untouched() {
        let (root, _fixture, workspace, shared, app, id, key) = removal_fixture("preview").await;
        let state_file = removal_state_file(&root, &workspace);
        let before = std::fs::read(&state_file).unwrap();
        assert!(!before.is_empty());

        let report = preview_report(&app, key).await;
        assert_eq!(report["planned"], true);

        assert_eq!(std::fs::read(&state_file).unwrap(), before);
        let listed = body_json(app.clone().oneshot(get("/sessions")).await.unwrap()).await;
        assert_eq!(listed.as_array().unwrap().len(), 1);
        assert_eq!(listed[0]["id"].as_u64(), Some(id));

        removal_teardown(&shared, &root);
    }

    #[tokio::test]
    async fn removals_unknown_target_is_404() {
        let _scope = api_scope("removals-unknown");
        let app = super::router(Arc::new(Mutex::new(Manager::new(
            REMOVAL_AGENT_CMD.into(),
            false,
        ))));
        let unknown_report = serde_json::json!({
            "target": { "checkout": 9999 },
            "planned": true,
            "rows_removed": [{ "checkout": 9999 }],
            "runtimes_killed": [],
            "paths_deleted": [],
            "paths_kept": [],
            "already_removed": [],
            "readers_parked": [],
            "persistence": { "outcome": "planned" },
            "cleared": [],
            "clearing_failures": [],
        });
        for (path, body) in [
            (
                "/removals/preview",
                serde_json::json!({ "checkout": 9999 }).to_string(),
            ),
            ("/removals", unknown_report.to_string()),
        ] {
            let response = app.clone().oneshot(post_json(path, &body)).await.unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
            let content_type = response
                .headers()
                .get(header::CONTENT_TYPE)
                .map(|value| value.to_str().unwrap().to_string())
                .unwrap_or_default();
            assert!(!content_type.contains("json"), "{path}: {content_type}");
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            let text = String::from_utf8_lossy(&bytes);
            assert!(text.contains("9999"), "{path}: {text}");
        }
    }

    /// The field names the `GET /rows` wire contract pins for a repository
    /// parent entry, sorted.
    const ROWS_REPOSITORY_FIELDS: [&str; 6] = [
        "checkouts",
        "default",
        "display_name",
        "health",
        "path",
        "repository_key",
    ];

    /// The field names the wire contract pins for a checkout child entry,
    /// sorted.
    const ROWS_CHECKOUT_FIELDS: [&str; 9] = [
        "archived",
        "branch",
        "checkout_key",
        "display_name",
        "managed_by_baude",
        "path",
        "repository_key",
        "role",
        "session_id",
    ];

    /// `GET /rows` through the router, as the raw response bytes.
    async fn rows_bytes(app: &Router) -> Vec<u8> {
        let response = app.clone().oneshot(get("/rows")).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec()
    }

    async fn rows_body(app: &Router) -> serde_json::Value {
        serde_json::from_slice(&rows_bytes(app).await).unwrap()
    }

    /// An entry carries exactly the pinned names: none missing, and none
    /// extra, so a conversation identifier cannot ride along unnoticed.
    fn assert_rows_fields(entry: &serde_json::Value, pinned: &[&str]) {
        let mut names: Vec<&str> = entry
            .as_object()
            .unwrap_or_else(|| panic!("a rows entry is a JSON object: {entry}"))
            .keys()
            .map(String::as_str)
            .collect();
        names.sort_unstable();
        assert_eq!(names, pinned, "{entry}");
    }

    /// The checkout entry for `key`, searched under every repository parent.
    fn rows_checkout(rows: &serde_json::Value, key: CheckoutKey) -> Option<serde_json::Value> {
        rows["repositories"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|parent| parent["checkouts"].as_array().unwrap().iter())
            .find(|entry| entry["checkout_key"] == key.get())
            .cloned()
    }

    #[tokio::test]
    async fn rows_projection_names_every_row_by_key() {
        let fixture = removal_fixture_two_checkouts("rows-names").await;
        let repo_path = fixture.repo.path().canonicalize().unwrap();

        let rows = rows_body(&fixture.app).await;
        // Shown on failure, and under --nocapture for a client plan that
        // wants a real body to copy.
        println!("GET /rows -> {rows:#}");
        assert_rows_fields(&rows, &["repositories", "standalone"]);

        let repositories = rows["repositories"].as_array().unwrap();
        assert_eq!(repositories.len(), 1, "{rows}");
        let parent = &repositories[0];
        assert_rows_fields(parent, &ROWS_REPOSITORY_FIELDS);
        assert!(parent["repository_key"].is_u64(), "{parent}");
        assert_eq!(
            parent["display_name"],
            repo_path.file_name().unwrap().to_str().unwrap()
        );
        assert_eq!(parent["path"], repo_path.to_str().unwrap());
        assert_eq!(
            parent["health"],
            serde_json::json!({ "status": "available" })
        );

        let checkouts = parent["checkouts"].as_array().unwrap();
        assert_eq!(checkouts.len(), 2, "{parent}");
        let sessions =
            body_json(fixture.app.clone().oneshot(get("/sessions")).await.unwrap()).await;
        let sessions = sessions.as_array().unwrap();
        for (id, key) in [
            (fixture.main_id, fixture.main_key),
            (fixture.worktree_id, fixture.worktree_key),
        ] {
            let entry = checkouts
                .iter()
                .find(|entry| entry["checkout_key"] == key.get())
                .unwrap_or_else(|| panic!("no checkout entry for {key:?}: {parent}"));
            assert_rows_fields(entry, &ROWS_CHECKOUT_FIELDS);
            assert_eq!(entry["repository_key"], parent["repository_key"]);

            // The D-09 Option B join, both ways. From the row to the session:
            // `session_id` names exactly one `/sessions` entry.
            assert_eq!(entry["session_id"], id, "{entry}");
            let session = sessions
                .iter()
                .find(|session| session["id"] == entry["session_id"])
                .unwrap_or_else(|| panic!("no /sessions entry for {entry}"));
            // And from the session back to the row: the key the daemon holds
            // for that session id is the key the entry carries.
            let registered = crate::manager::lock(&fixture.shared)
                .checkout_key_for_runtime_for_test(session["id"].as_u64().unwrap())
                .expect("a live session is registered under a checkout key");
            assert_eq!(entry["checkout_key"], registered.get(), "{entry}");

            assert_eq!(entry["display_name"], session["name"], "{entry}");
            assert!(
                !entry["display_name"].as_str().unwrap().is_empty(),
                "{entry}"
            );
            assert_eq!(entry["path"], session["cwd"], "{entry}");
            assert_eq!(entry["archived"], false, "{entry}");
            assert!(entry["managed_by_baude"].is_boolean(), "{entry}");
            // Branch and role are served verbatim. Their correctness is
            // 21-09's, so only presence and type are asserted here.
            assert!(
                entry["branch"].is_null() || entry["branch"].is_string(),
                "branch is a string or null: {entry}"
            );
            assert!(entry["role"].is_string(), "role is a string: {entry}");
        }
        let main = rows_checkout(&rows, fixture.main_key).unwrap();
        assert_eq!(main["path"], repo_path.to_str().unwrap());
        let worktree = rows_checkout(&rows, fixture.worktree_key).unwrap();
        assert_eq!(worktree["path"], fixture.worktree_path.to_str().unwrap());

        // No standalone session exists on this fixture. 21-10 adds the daemon
        // standalone registry and extends this with the five standalone names:
        // standalone_key, display_name, path, archived, session_id.
        assert_eq!(rows["standalone"], serde_json::json!([]), "{rows}");

        removal_teardown(&fixture.shared, &fixture.root);
    }

    /// HIGH #6: a parent's children resolve to a key and a name with no live
    /// session, which is what lets a client render a parent removal report or
    /// a 409 drift body that names a child it holds no session for.
    #[tokio::test]
    async fn rows_parent_lists_children_with_no_live_session() {
        let fixture = removal_fixture_two_checkouts("rows-no-live").await;
        let before = rows_checkout(&rows_body(&fixture.app).await, fixture.worktree_key).unwrap();
        assert_eq!(before["session_id"], fixture.worktree_id);

        let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        let deleted = fixture
            .app
            .clone()
            .oneshot(
                Request::delete(format!("/sessions/{}", fixture.worktree_id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(deleted.status(), StatusCode::NO_CONTENT);

        let rows = rows_body(&fixture.app).await;
        let parent = &rows["repositories"][0];
        assert_eq!(parent["checkouts"].as_array().unwrap().len(), 2, "{rows}");
        let child = rows_checkout(&rows, fixture.worktree_key)
            .unwrap_or_else(|| panic!("the durable child row is gone: {rows}"));
        assert_rows_fields(&child, &ROWS_CHECKOUT_FIELDS);
        assert!(child["session_id"].is_null(), "{child}");
        assert!(!child["display_name"].as_str().unwrap().is_empty());
        assert_eq!(child["display_name"], before["display_name"], "{child}");
        assert_eq!(child["branch"], before["branch"], "{child}");
        assert_eq!(child["path"], before["path"], "{child}");

        let main = rows_checkout(&rows, fixture.main_key).unwrap();
        assert_eq!(main["session_id"], fixture.main_id, "{main}");

        removal_teardown(&fixture.shared, &fixture.root);
    }

    /// API-03 idempotency: the projection is a pure read. Two successive
    /// fetches are byte-identical and leave the state file byte-identical.
    #[tokio::test]
    async fn rows_projection_is_a_pure_idempotent_read() {
        let fixture = removal_fixture_two_checkouts("rows-pure").await;
        let state_file = removal_state_file(&fixture.root, &fixture.workspace);
        let state_before = std::fs::read(&state_file).unwrap();
        assert!(!state_before.is_empty());

        let first = rows_bytes(&fixture.app).await;
        let second = rows_bytes(&fixture.app).await;
        assert_eq!(
            first,
            second,
            "two reads differ:\n{}\n{}",
            String::from_utf8_lossy(&first),
            String::from_utf8_lossy(&second)
        );
        assert_eq!(std::fs::read(&state_file).unwrap(), state_before);

        removal_teardown(&fixture.shared, &fixture.root);
    }

    /// A row the user archived must read as archived on the index, and its
    /// sibling must not, so a client can tell the two apart.
    #[tokio::test]
    async fn rows_reports_an_archived_row_as_archived() {
        let fixture = removal_fixture_two_checkouts("rows-archived").await;
        let archived = fixture
            .app
            .clone()
            .oneshot(post_json(
                &format!("/sessions/{}/archive", fixture.worktree_id),
                "{}",
            ))
            .await
            .unwrap();
        assert!(archived.status().is_success(), "{}", archived.status());

        let rows = rows_body(&fixture.app).await;
        let child = rows_checkout(&rows, fixture.worktree_key).unwrap();
        assert_eq!(child["archived"], true, "{child}");
        let main = rows_checkout(&rows, fixture.main_key).unwrap();
        assert_eq!(main["archived"], false, "{main}");

        removal_teardown(&fixture.shared, &fixture.root);
    }

    /// D-09 Option B: a removal report names rows by key only. Holding
    /// nothing but the key a report carries, a client resolves a label
    /// through `GET /rows` alone, with no `/sessions` read and no join.
    #[tokio::test]
    async fn rows_resolves_a_label_for_a_key_with_no_sessions_field() {
        let fixture = removal_fixture_two_checkouts("rows-label").await;
        let report = preview_report(&fixture.app, fixture.worktree_key).await;
        let removed = report["rows_removed"].as_array().unwrap();
        assert_eq!(removed.len(), 1, "{report}");
        let key = &removed[0]["checkout"];
        assert!(key.is_u64(), "a report names a row by a bare key: {report}");

        let rows = rows_body(&fixture.app).await;
        let entry = rows["repositories"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|parent| parent["checkouts"].as_array().unwrap().iter())
            .find(|entry| &entry["checkout_key"] == key)
            .unwrap_or_else(|| panic!("key {key} from {report} has no entry in {rows}"));
        assert!(
            !entry["display_name"].as_str().unwrap().is_empty(),
            "{entry}"
        );
        assert_eq!(
            entry["path"],
            fixture.worktree_path.to_str().unwrap(),
            "{entry}"
        );

        removal_teardown(&fixture.shared, &fixture.root);
    }

    /// API-03 concurrency: a read racing a removal sees the projection from
    /// before the removal or from after it, never a half-applied one. The
    /// removal no longer holds the manager mutex throughout: the read may
    /// land in the slow stage, with the lock free. Two things keep that read
    /// in the pre-removal shape: the first lock scope merges the doomed rows'
    /// live metadata into the stored rows before their sessions leave the
    /// registry, and the commit replaces the stored rows and publishes inside
    /// the second lock scope, so no read sees part of a commit. Both
    /// candidates are observed bodies. No sleep forces an ordering.
    ///
    /// The two requests are joined on the test thread, since the fixture's
    /// containment redirect is thread-local and a worker thread would escape
    /// it. Each join order runs once, so neither is the only one exercised.
    #[tokio::test]
    async fn rows_concurrent_with_a_removal_is_never_half_applied() {
        for read_first in [true, false] {
            let label = if read_first {
                "rows-race-read"
            } else {
                "rows-race-removal"
            };
            let (root, _fixture, _workspace, shared, app, _id, key) = removal_fixture(label).await;
            let report = preview_report(&app, key).await;
            let before = rows_body(&app).await;
            assert!(rows_checkout(&before, key).is_some(), "{before}");

            let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
            let read = app.clone().oneshot(get("/rows"));
            let removal = app
                .clone()
                .oneshot(post_json("/removals", &report.to_string()));
            let (read, removal) = if read_first {
                tokio::join!(read, removal)
            } else {
                let (removal, read) = tokio::join!(removal, read);
                (read, removal)
            };
            let read = read.unwrap();
            let removal = removal.unwrap();
            assert_eq!(removal.status(), StatusCode::OK);
            assert_eq!(read.status(), StatusCode::OK);
            let raced = body_json(read).await;

            let after = rows_body(&app).await;
            assert!(rows_checkout(&after, key).is_none(), "{after}");
            assert_ne!(before, after);
            println!(
                "{label}: the raced read saw the {} projection\nbefore: {before}\nafter: {after}",
                if raced == before {
                    "pre-removal"
                } else {
                    "post-removal"
                }
            );
            assert!(
                raced == before || raced == after,
                "{label}: a read racing a removal saw a third shape\nraced: {raced}\nbefore: {before}\nafter: {after}"
            );

            removal_teardown(&shared, &root);
        }
    }

    /// Trimmed stdout of a git read in `dir`, or `None` when git exits
    /// non-zero. Reads go through this and not `git`, which asserts success,
    /// because a non-zero exit is an expected answer for a detached HEAD.
    fn git_read(dir: &Path, args: &[&str]) -> Option<String> {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        out.status
            .success()
            .then(|| String::from_utf8(out.stdout).unwrap().trim().to_string())
    }

    /// The `/rows` checkout entry whose `session_id` is `id`. D-09 Option B:
    /// a client joins `/rows` to a created session on `session_id`.
    fn rows_checkout_for_session(rows: &serde_json::Value, id: u64) -> serde_json::Value {
        rows["repositories"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|parent| parent["checkouts"].as_array().unwrap().iter())
            .find(|entry| entry["session_id"] == id)
            .cloned()
            .unwrap_or_else(|| panic!("no /rows checkout carries session_id {id}: {rows}"))
    }

    /// `POST` a JSON body to a removal route, returning the status and the
    /// raw body, which is JSON on 200 and 409 and plain text otherwise.
    async fn removal_call(
        app: &Router,
        path: &str,
        body: &serde_json::Value,
    ) -> (StatusCode, String) {
        let res = app
            .clone()
            .oneshot(post_json(path, &body.to_string()))
            .await
            .unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Preview a removal target, asserting 200, and return the report.
    async fn preview_target(app: &Router, target: &serde_json::Value) -> serde_json::Value {
        let (status, body) = removal_call(app, "/removals/preview", target).await;
        assert_eq!(status, StatusCode::OK, "preview {target}: {body}");
        serde_json::from_str(&body).unwrap()
    }

    /// The paths a report lists under `field`, as strings.
    fn report_paths(report: &serde_json::Value, field: &str) -> Vec<String> {
        report[field]
            .as_array()
            .unwrap()
            .iter()
            .map(|path| path.as_str().unwrap().to_string())
            .collect()
    }

    /// `rows_removed` without its last element, sorted by JSON text so two
    /// reports compare as sets.
    fn child_rows(report: &serde_json::Value) -> Vec<String> {
        let rows = report["rows_removed"].as_array().unwrap();
        let mut children: Vec<String> = rows[..rows.len() - 1]
            .iter()
            .map(|row| row.to_string())
            .collect();
        children.sort();
        children
    }

    #[tokio::test]
    async fn row_kinds_repository_parent_drops_three_rows_in_one_save() {
        let fixture = removal_fixture_two_checkouts("kinds-parent").await;
        let app = &fixture.app;
        let main_path = fixture.repo.path().canonicalize().unwrap();
        let worktree_path = fixture.worktree_path.canonicalize().unwrap();

        // Role pin, first, so it is what goes red.
        let rows = rows_body(app).await;
        let main_row = rows_checkout_for_session(&rows, fixture.main_id);
        let worktree_row = rows_checkout_for_session(&rows, fixture.worktree_id);
        assert_eq!(main_row["path"], main_path.to_str().unwrap());
        // 21-09 role pin, as phase 24 changes it: the checkout at the
        // repository path on the default branch is the default row after
        // admission's transition, and never a managed branch.
        assert_eq!(
            main_row["role"], "primary_default",
            "21-09 role pin: the checkout at the repository path was served as {}",
            main_row["role"]
        );
        assert_eq!(main_row["managed_by_baude"], false);
        assert_eq!(worktree_row["role"], "managed_branch", "{worktree_row}");
        assert_eq!(worktree_row["managed_by_baude"], true);

        let worktree_branch = git_read(&worktree_path, &["symbolic-ref", "--short", "-q", "HEAD"])
            .expect("the managed worktree sits on a branch");
        let repository_key = main_row["repository_key"].clone();
        let main_key = main_row["checkout_key"].clone();
        let worktree_key = worktree_row["checkout_key"].clone();
        let target = serde_json::json!({ "repository": repository_key });
        let mut expected_children = vec![
            serde_json::json!({ "checkout": main_key }).to_string(),
            serde_json::json!({ "checkout": worktree_key }).to_string(),
        ];
        expected_children.sort();

        // Preview.
        let preview = preview_target(app, &target).await;
        assert_eq!(
            preview["rows_removed"].as_array().unwrap().last().unwrap(),
            &target,
            "{preview}"
        );
        assert_eq!(child_rows(&preview), expected_children, "{preview}");
        let deleted = report_paths(&preview, "paths_deleted");
        assert_eq!(deleted.len(), 1, "{preview}");
        assert_eq!(
            Path::new(&deleted[0]).canonicalize().unwrap(),
            worktree_path
        );
        assert!(
            report_paths(&preview, "paths_kept")
                .iter()
                .any(|kept| Path::new(kept).canonicalize().unwrap() == main_path),
            "{preview}"
        );
        assert_eq!(
            preview["persistence"],
            serde_json::json!({ "outcome": "planned" })
        );

        let state_file = removal_state_file(&fixture.root, &fixture.workspace);
        let before = std::fs::read(&state_file).unwrap();

        // Execute, echoing the previewed report verbatim.
        let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        let (status, body) = removal_call(app, "/removals", &preview).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let executed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(executed["rows_removed"], preview["rows_removed"]);
        assert_eq!(executed["paths_deleted"], preview["paths_deleted"]);
        assert_eq!(
            executed["persistence"],
            serde_json::json!({ "outcome": "saved" })
        );
        let killed = executed["runtimes_killed"].as_array().unwrap();
        assert_eq!(killed.len(), 2, "{executed}");
        let mut killed_rows: Vec<String> = killed.iter().map(|k| k["row"].to_string()).collect();
        killed_rows.sort();
        assert_eq!(killed_rows, expected_children);

        // The world afterwards.
        let after_rows = rows_body(app).await;
        assert!(
            after_rows["repositories"]
                .as_array()
                .unwrap()
                .iter()
                .all(|parent| parent["repository_key"] != repository_key),
            "{after_rows}"
        );
        let sessions = app
            .clone()
            .oneshot(Request::get("/sessions").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let sessions = body_json(sessions).await;
        for id in [fixture.main_id, fixture.worktree_id] {
            assert!(
                sessions
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|session| session["id"] != id),
                "{sessions}"
            );
        }
        for entry in killed {
            let pid = entry["agent_pid"].as_u64().unwrap();
            assert!(wait_for_pid_gone(pid), "agent {pid} outlived the removal");
        }
        assert!(!worktree_path.exists(), "{}", worktree_path.display());
        assert!(main_path.is_dir());
        assert!(git_read(&main_path, &["rev-parse", "--git-dir"]).is_some());
        let branch_ref = format!("refs/heads/{worktree_branch}");
        assert!(
            git_read(
                &main_path,
                &["show-ref", "--verify", "--quiet", &branch_ref]
            )
            .is_some(),
            "the local branch {branch_ref} must survive a repository removal"
        );

        // One save, and it survives a fresh restore.
        assert_ne!(std::fs::read(&state_file).unwrap(), before);
        let mut restored = Manager::new(REMOVAL_AGENT_CMD.into(), true);
        assert_eq!(restored.restore_at(&fixture.root, &fixture.workspace), 0);
        assert_eq!(restored.list().len(), 0);
        for key in [fixture.main_key, fixture.worktree_key] {
            assert!(matches!(
                restored.preview_removal(RemovalTarget::Checkout(key)),
                Err(RemovalError::UnknownTarget(_))
            ));
        }
        assert!(restored.rows().repositories.is_empty());

        removal_teardown(&fixture.shared, &fixture.root);
    }

    /// A real `git clone`, not a `git init`: an upstream built by
    /// `initialized_repo`, cloned once into a sibling directory under the
    /// same isolated root. Returns the upstream's owner, which holds the
    /// root redirect and identity scope for the whole test, and the
    /// canonicalized clone path. Sessions point at the clone, never at the
    /// upstream.
    #[must_use = "the returned FixtureRepo owns the redirect that contains this fixture; bind it \
                  to a named local that outlives every handler await"]
    fn cloned_repo(root: &Path) -> (FixtureRepo, PathBuf) {
        let upstream = initialized_repo(root, "upstream");
        let clone = root.join("clone");
        let out = Command::new("git")
            .arg("clone")
            .arg(upstream.path())
            .arg(&clone)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git clone exited {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        (upstream, clone.canonicalize().unwrap())
    }

    #[tokio::test]
    async fn row_kinds_branch_is_the_short_name_git_reports() {
        let root = removal_root("kinds-branch");
        let (_upstream, clone) = cloned_repo(&root);
        git(&clone, &["switch", "-c", "chore/workspace"]);
        let (_workspace, shared, app) = removal_daemon(&root);
        let (clone_id, clone_key, _) = admit_removal_session(&shared, &app, &clone, None).await;
        let (worktree_id, worktree_key, _) =
            admit_removal_session(&shared, &app, &clone, Some("topic")).await;

        let rows = rows_body(&app).await;
        let clone_row = rows_checkout_for_session(&rows, clone_id);
        let worktree_row = rows_checkout_for_session(&rows, worktree_id);
        assert_eq!(clone_row["path"], clone.to_str().unwrap());

        // What git itself reports in each row's directory.
        let reported = |row: &serde_json::Value| {
            let path = PathBuf::from(row["path"].as_str().unwrap());
            let short = git_read(&path, &["symbolic-ref", "--short", "-q", "HEAD"])
                .expect("the row's directory sits on a branch");
            let full = git_read(&path, &["symbolic-ref", "-q", "HEAD"])
                .expect("the row's directory sits on a branch");
            (short, full)
        };
        let (clone_short, clone_full) = reported(&clone_row);
        let (worktree_short, worktree_full) = reported(&worktree_row);
        // Preconditions on the fixture, so the pin cannot pass vacuously.
        assert!(clone_short.contains('/'), "{clone_short}");
        assert_ne!(clone_short, worktree_short);

        for (row, short) in [(&clone_row, &clone_short), (&worktree_row, &worktree_short)] {
            assert_eq!(
                row["branch"],
                short.as_str(),
                "21-09 branch pin: /rows served {} where git reports {short}",
                row["branch"]
            );
        }

        // The label follows git's main worktree, not a branch name.
        assert_eq!(clone_row["role"], "main", "{clone_row}");
        assert_eq!(worktree_row["role"], "managed_branch", "{worktree_row}");

        // The stored value is still the full ref.
        for (key, full) in [(clone_key, &clone_full), (worktree_key, &worktree_full)] {
            assert!(full.starts_with("refs/heads/"), "{full}");
            assert_eq!(
                crate::manager::lock(&shared).stored_observed_branch_for_test(key),
                Some(full.clone())
            );
        }

        removal_teardown(&shared, &root);
    }

    /// The ids `GET /sessions` lists, sorted.
    async fn session_ids(app: &Router) -> Vec<u64> {
        let sessions = body_json(app.clone().oneshot(get("/sessions")).await.unwrap()).await;
        let mut ids: Vec<u64> = sessions
            .as_array()
            .unwrap()
            .iter()
            .map(|session| session["id"].as_u64().unwrap())
            .collect();
        ids.sort_unstable();
        ids
    }

    #[tokio::test]
    async fn row_kinds_detached_head_reads_a_null_branch() {
        let root = removal_root("kinds-detached");
        let (_upstream, clone) = cloned_repo(&root);
        git(&clone, &["checkout", "--detach"]);
        // Precondition on the fixture: git reports no branch here.
        assert_eq!(git_read(&clone, &["symbolic-ref", "-q", "HEAD"]), None);
        let (_workspace, shared, app) = removal_daemon(&root);
        let (id, key, _) = admit_removal_session(&shared, &app, &clone, None).await;

        let rows = rows_body(&app).await;
        let row = rows_checkout_for_session(&rows, id);
        assert_eq!(row["path"], clone.to_str().unwrap());
        assert_eq!(
            row.as_object().unwrap().get("branch"),
            Some(&serde_json::Value::Null),
            "{row}"
        );
        assert_eq!(row["role"], "main", "{row}");
        assert_eq!(
            crate::manager::lock(&shared).stored_observed_branch_for_test(key),
            None
        );

        removal_teardown(&shared, &root);
    }

    #[tokio::test]
    async fn row_kinds_second_plain_session_on_a_main_checkout_is_admitted() {
        let (root, fixture, _workspace, shared, app) = removal_setup("kinds-second");
        push_to_bare_origin(&root, fixture.path());
        let repo = fixture.path().canonicalize().unwrap();
        let (first_id, _, _) = admit_removal_session(&shared, &app, &repo, None).await;
        let (second_id, _, _) = admit_removal_session(&shared, &app, &repo, None).await;
        assert_ne!(first_id, second_id);

        let rows = rows_body(&app).await;
        let repositories = rows["repositories"].as_array().unwrap();
        assert_eq!(repositories.len(), 1, "{rows}");
        let checkouts = repositories[0]["checkouts"].as_array().unwrap();
        assert_eq!(checkouts.len(), 2, "{rows}");
        for entry in checkouts {
            assert_eq!(entry["path"], repo.to_str().unwrap(), "{entry}");
        }
        // Phase 24: the first is the default row after admission's
        // transition, which holds the main role for the second admission.
        let (mains, others): (Vec<_>, Vec<_>) = checkouts
            .iter()
            .partition(|entry| entry["role"] == "primary_default");
        assert_eq!(mains.len(), 1, "{rows}");
        assert_eq!(others.len(), 1, "{rows}");
        let other = others[0];
        assert_eq!(other["role"], "managed_branch", "{other}");
        assert_eq!(other["managed_by_baude"], false, "{other}");

        // The save path still validates with both rows present.
        admit_removal_session(&shared, &app, &repo, Some("topic")).await;

        let preview = preview_target(
            &app,
            &serde_json::json!({ "checkout": other["checkout_key"] }),
        )
        .await;
        assert!(
            report_paths(&preview, "paths_deleted").is_empty(),
            "{preview}"
        );
        assert!(
            report_paths(&preview, "paths_kept")
                .iter()
                .any(|kept| kept == other["path"].as_str().unwrap()),
            "{preview}"
        );

        removal_teardown(&shared, &root);
    }

    #[tokio::test]
    async fn row_kinds_main_checkout_removal_keeps_the_directory() {
        let fixture = removal_fixture_two_checkouts("kinds-main").await;
        let app = &fixture.app;
        let main_path = fixture.repo.path().canonicalize().unwrap();
        let rows = rows_body(app).await;
        let main_row = rows_checkout_for_session(&rows, fixture.main_id);
        let repository_key = main_row["repository_key"].clone();
        let target = serde_json::json!({ "checkout": main_row["checkout_key"] });

        let preview = preview_target(app, &target).await;
        assert_eq!(
            preview["rows_removed"],
            serde_json::json!([target]),
            "{preview}"
        );
        assert!(
            report_paths(&preview, "paths_deleted").is_empty(),
            "{preview}"
        );
        let kept = report_paths(&preview, "paths_kept");
        assert_eq!(kept.len(), 1, "{preview}");
        assert_eq!(Path::new(&kept[0]).canonicalize().unwrap(), main_path);

        let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        let (status, body) = removal_call(app, "/removals", &preview).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let executed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            executed["runtimes_killed"].as_array().unwrap().len(),
            1,
            "{executed}"
        );

        assert!(main_path.is_dir());
        assert!(git_read(&main_path, &["rev-parse", "--git-dir"]).is_some());
        let after = rows_body(app).await;
        let repositories = after["repositories"].as_array().unwrap();
        assert_eq!(repositories.len(), 1, "{after}");
        assert_eq!(repositories[0]["repository_key"], repository_key);
        let checkouts = repositories[0]["checkouts"].as_array().unwrap();
        assert_eq!(checkouts.len(), 1, "{after}");
        assert_eq!(checkouts[0]["checkout_key"], fixture.worktree_key.get());
        assert_eq!(checkouts[0]["session_id"], fixture.worktree_id);
        assert_eq!(session_ids(app).await, [fixture.worktree_id]);

        removal_teardown(&fixture.shared, &fixture.root);
    }

    #[tokio::test]
    async fn row_kinds_parent_removal_leaves_a_sibling_repository_untouched() {
        let (root, fixture, _workspace, shared, app) = removal_setup("kinds-sibling");
        let repo = fixture.path().canonicalize().unwrap();
        // A second repository whose directory name extends the first's,
        // built while the first owner's redirect is alive.
        let sibling = root.join("repo-sibling");
        std::fs::create_dir_all(&sibling).unwrap();
        git(&sibling, &["init", "-b", "main"]);
        baude_core::testing::set_git_identity(&sibling, "Test", "test@example.com");
        std::fs::write(sibling.join("file"), b"one").unwrap();
        git(&sibling, &["add", "file"]);
        git(&sibling, &["commit", "-m", "initial"]);
        let sibling = sibling.canonicalize().unwrap();
        assert!(sibling
            .to_str()
            .unwrap()
            .starts_with(repo.to_str().unwrap()));

        let (repo_id, _, _) = admit_removal_session(&shared, &app, &repo, None).await;
        let (sibling_id, _, _) = admit_removal_session(&shared, &app, &sibling, None).await;
        let rows = rows_body(&app).await;
        assert_eq!(rows["repositories"].as_array().unwrap().len(), 2, "{rows}");
        let repo_row = rows_checkout_for_session(&rows, repo_id);
        let sibling_row = rows_checkout_for_session(&rows, sibling_id);
        assert_ne!(repo_row["repository_key"], sibling_row["repository_key"]);

        let target = serde_json::json!({ "repository": repo_row["repository_key"] });
        let preview = preview_target(&app, &target).await;
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let (status, body) = removal_call(&app, "/removals", &preview).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let executed: serde_json::Value = serde_json::from_str(&body).unwrap();
        let removed = executed["rows_removed"].as_array().unwrap();
        for sibling_key in [
            serde_json::json!({ "repository": sibling_row["repository_key"] }),
            serde_json::json!({ "checkout": sibling_row["checkout_key"] }),
        ] {
            assert!(!removed.contains(&sibling_key), "{executed}");
        }
        assert_eq!(report_paths(&executed, "paths_deleted").len(), 0);

        let after = rows_body(&app).await;
        let repositories = after["repositories"].as_array().unwrap();
        assert_eq!(repositories.len(), 1, "{after}");
        assert_eq!(repositories[0]["path"], sibling.to_str().unwrap());
        assert_eq!(
            repositories[0]["checkouts"],
            serde_json::json!([sibling_row]),
            "{after}"
        );
        assert_eq!(session_ids(&app).await, [sibling_id]);
        assert!(sibling.is_dir());
        assert!(git_read(&sibling, &["rev-parse", "--git-dir"]).is_some());

        removal_teardown(&shared, &root);
    }

    /// Whether `/rows` still carries a repository parent with `key`.
    fn rows_has_repository(rows: &serde_json::Value, key: &serde_json::Value) -> bool {
        rows["repositories"]
            .as_array()
            .unwrap()
            .iter()
            .any(|parent| &parent["repository_key"] == key)
    }

    #[tokio::test]
    async fn row_kinds_parent_removal_racing_a_child_removal_commits_one() {
        for parent_first in [true, false] {
            let label = if parent_first {
                "kinds-race-parent"
            } else {
                "kinds-race-child"
            };
            let fixture = removal_fixture_two_checkouts(label).await;
            let app = &fixture.app;
            let main_path = fixture.repo.path().canonicalize().unwrap();
            let worktree_path = fixture.worktree_path.canonicalize().unwrap();
            let rows = rows_body(app).await;
            let main_row = rows_checkout_for_session(&rows, fixture.main_id);
            let repository_key = main_row["repository_key"].clone();

            // Both previews are taken before either execute is issued.
            let parent_report =
                preview_target(app, &serde_json::json!({ "repository": repository_key })).await;
            let child_report = preview_report(app, fixture.worktree_key).await;

            let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
            let parent = removal_call(app, "/removals", &parent_report);
            let child = removal_call(app, "/removals", &child_report);
            let ((parent_status, parent_body), (child_status, child_body)) = if parent_first {
                tokio::join!(parent, child)
            } else {
                let (child, parent) = tokio::join!(child, parent);
                (parent, child)
            };
            let outcome = format!(
                "{label}: exactly one of a repository removal and a removal of its own child \
                 must commit; repository removal answered {parent_status} ({parent_body}), \
                 child removal answered {child_status} ({child_body})"
            );
            let parent_won = parent_status == StatusCode::OK;
            let child_won = child_status == StatusCode::OK;
            assert!(parent_won != child_won, "{outcome}");
            // The loser's status names why: the winner still held the
            // repository, its target is gone, or its compared sets changed
            // under it.
            // A child that lost finds its row gone; a repository removal that
            // lost finds its row set changed.
            let (loser_status, gone_or_changed) = if parent_won {
                (child_status, StatusCode::NOT_FOUND)
            } else {
                (parent_status, StatusCode::CONFLICT)
            };
            assert!(
                loser_status == gone_or_changed || loser_status == StatusCode::SERVICE_UNAVAILABLE,
                "{outcome}"
            );

            let after = rows_body(app).await;
            if parent_won {
                assert!(
                    !rows_has_repository(&after, &repository_key),
                    "{outcome}\n{after}"
                );
                assert_eq!(session_ids(app).await, [0u64; 0], "{outcome}");
            } else {
                let repositories = after["repositories"].as_array().unwrap();
                assert_eq!(repositories.len(), 1, "{outcome}\n{after}");
                assert_eq!(repositories[0]["repository_key"], repository_key);
                assert_eq!(
                    repositories[0]["checkouts"],
                    serde_json::json!([main_row]),
                    "{outcome}\n{after}"
                );
                assert_eq!(session_ids(app).await, [fixture.main_id], "{outcome}");
            }
            println!(
                "{label}: the {} removal won; repository {parent_status}, child {child_status}",
                if parent_won { "repository" } else { "child" }
            );
            assert!(main_path.is_dir(), "{outcome}");
            assert!(git_read(&main_path, &["rev-parse", "--git-dir"]).is_some());
            assert!(!worktree_path.exists(), "{outcome}");

            removal_teardown(&fixture.shared, &fixture.root);
        }
    }

    #[tokio::test]
    async fn row_kinds_rows_read_racing_a_parent_removal_is_all_or_nothing() {
        for read_first in [true, false] {
            let label = if read_first {
                "kinds-rows-race-read"
            } else {
                "kinds-rows-race-removal"
            };
            let fixture = removal_fixture_two_checkouts(label).await;
            let app = &fixture.app;
            let before = rows_bytes(app).await;
            let before_json: serde_json::Value = serde_json::from_slice(&before).unwrap();
            let repository_key =
                rows_checkout_for_session(&before_json, fixture.main_id)["repository_key"].clone();
            let report =
                preview_target(app, &serde_json::json!({ "repository": repository_key })).await;

            let read = rows_bytes(app);
            let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
            let removal = removal_call(app, "/removals", &report);
            let (raced, (status, body)) = if read_first {
                tokio::join!(read, removal)
            } else {
                let (removal, read) = tokio::join!(removal, read);
                (read, removal)
            };
            assert_eq!(status, StatusCode::OK, "{body}");

            let after = rows_bytes(app).await;
            assert_ne!(before, after);
            let after_json: serde_json::Value = serde_json::from_slice(&after).unwrap();
            assert!(!rows_has_repository(&after_json, &repository_key));
            println!(
                "{label}: the raced read saw the {} projection",
                if raced == before {
                    "pre-removal"
                } else {
                    "post-removal"
                }
            );
            assert!(
                raced == before || raced == after,
                "{label}: a read racing a repository removal saw a third shape\nraced: {}\nbefore: {}\nafter: {}",
                String::from_utf8_lossy(&raced),
                String::from_utf8_lossy(&before),
                String::from_utf8_lossy(&after)
            );

            removal_teardown(&fixture.shared, &fixture.root);
        }
    }

    #[tokio::test]
    async fn row_kinds_parent_removal_converges_after_the_worktree_was_removed_by_hand() {
        let fixture = removal_fixture_two_checkouts("kinds-by-hand").await;
        let app = &fixture.app;
        let main_path = fixture.repo.path().canonicalize().unwrap();
        let rows = rows_body(app).await;
        let main_row = rows_checkout_for_session(&rows, fixture.main_id);
        let worktree_row = rows_checkout_for_session(&rows, fixture.worktree_id);
        let stored_worktree_path = worktree_row["path"].as_str().unwrap().to_string();
        assert_eq!(
            Path::new(&stored_worktree_path).canonicalize().unwrap(),
            fixture.worktree_path.canonicalize().unwrap()
        );
        let worktree_branch = git_read(
            &fixture.worktree_path,
            &["symbolic-ref", "--short", "-q", "HEAD"],
        )
        .expect("the managed worktree sits on a branch");

        // What an interruption between core's disk stage and its save
        // leaves behind, and what a user does in a terminal.
        git(
            &main_path,
            &[
                "worktree",
                "remove",
                "--force",
                fixture.worktree_path.to_str().unwrap(),
            ],
        );
        assert!(!fixture.worktree_path.exists());

        let repository_key = main_row["repository_key"].clone();
        let target = serde_json::json!({ "repository": repository_key });
        let preview = preview_target(app, &target).await;
        assert_eq!(
            report_paths(&preview, "already_removed"),
            [stored_worktree_path],
            "{preview}"
        );
        assert!(
            report_paths(&preview, "paths_deleted").is_empty(),
            "{preview}"
        );
        let mut expected_children = vec![
            serde_json::json!({ "checkout": main_row["checkout_key"] }).to_string(),
            serde_json::json!({ "checkout": worktree_row["checkout_key"] }).to_string(),
        ];
        expected_children.sort();
        assert_eq!(child_rows(&preview), expected_children, "{preview}");
        assert_eq!(
            preview["rows_removed"].as_array().unwrap().last().unwrap(),
            &target,
            "{preview}"
        );

        let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        let (status, body) = removal_call(app, "/removals", &preview).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let executed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            executed["persistence"],
            serde_json::json!({ "outcome": "saved" })
        );

        let after = rows_body(app).await;
        assert!(!rows_has_repository(&after, &repository_key), "{after}");
        assert!(git_read(&main_path, &["rev-parse", "--git-dir"]).is_some());
        let branch_ref = format!("refs/heads/{worktree_branch}");
        assert!(
            git_read(
                &main_path,
                &["show-ref", "--verify", "--quiet", &branch_ref]
            )
            .is_some(),
            "the local branch {branch_ref} must survive"
        );

        removal_teardown(&fixture.shared, &fixture.root);
    }

    #[tokio::test]
    async fn row_kinds_legacy_mis_roled_main_row_keeps_its_directory() {
        let fixture = removal_fixture_two_checkouts("kinds-legacy").await;
        let app = &fixture.app;
        let main_path = fixture.repo.path().canonicalize().unwrap();
        let worktree_path = fixture.worktree_path.canonicalize().unwrap();
        // The stored shape every daemon before 21-09 wrote for a main
        // checkout: `managed_branch`, with the managed flag already false.
        crate::manager::lock(&fixture.shared).set_checkout_role_for_test(
            fixture.main_key,
            baude_core::repository::CheckoutRole::ManagedBranch,
        );

        let rows = rows_body(app).await;
        let main_row = rows_checkout_for_session(&rows, fixture.main_id);
        assert_eq!(main_row["path"], main_path.to_str().unwrap());
        // Served verbatim: the projection does not relabel a stored row.
        assert_eq!(main_row["role"], "managed_branch", "{main_row}");
        assert_eq!(main_row["managed_by_baude"], false, "{main_row}");

        let target = serde_json::json!({ "repository": main_row["repository_key"] });
        let preview = preview_target(app, &target).await;
        let deleted = report_paths(&preview, "paths_deleted");
        assert_eq!(deleted.len(), 1, "{preview}");
        assert_eq!(
            Path::new(&deleted[0]).canonicalize().unwrap(),
            worktree_path
        );
        assert!(
            report_paths(&preview, "paths_kept")
                .iter()
                .any(|kept| Path::new(kept).canonicalize().unwrap() == main_path),
            "{preview}"
        );

        let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        let (status, body) = removal_call(app, "/removals", &preview).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(main_path.is_dir());
        assert!(git_read(&main_path, &["rev-parse", "--git-dir"]).is_some());
        assert!(!worktree_path.exists());

        removal_teardown(&fixture.shared, &fixture.root);
    }

    /// Collect a refused response. The status is pinned with `marker`, and
    /// the message carries the status and body actually returned. A refusal
    /// other than 409 is plain text, so the `content-type` must not be JSON.
    /// Returns the body text.
    async fn assert_refused(
        response: axum::response::Response,
        expected: StatusCode,
        marker: &str,
    ) -> String {
        let status = response.status();
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .map(|value| value.to_str().unwrap().to_string());
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body = String::from_utf8_lossy(&bytes).into_owned();
        assert_eq!(
            status, expected,
            "21-03 status pin: {marker}: the daemon answered {status} with body {body}"
        );
        assert!(
            !content_type
                .as_deref()
                .is_some_and(|value| value.contains("json")),
            "21-03 body pin: {marker}: a {status} refusal carried content-type {content_type:?}"
        );
        body
    }

    /// The world a refused removal must leave alone: the `/rows` body, the
    /// `/sessions` body and the state file bytes.
    async fn world_snapshot(
        app: &Router,
        state_path: &Path,
    ) -> (serde_json::Value, serde_json::Value, Vec<u8>) {
        let rows = rows_body(app).await;
        let sessions = body_json(app.clone().oneshot(get("/sessions")).await.unwrap()).await;
        let state = std::fs::read(state_path).unwrap();
        (rows, sessions, state)
    }

    #[tokio::test]
    async fn matrix_missing_runtime_handle_is_503_and_touches_nothing() {
        let (root, _fixture, workspace, shared, app, id, key) =
            removal_fixture("matrix-handle-missing").await;
        let state_path = removal_state_file(&root, &workspace);

        let report = preview_report(&app, key).await;
        let agent_pid = previewed_agent_pid(&report, key);
        assert!(pid_is_alive(agent_pid));

        crate::manager::lock(&shared).forget_runtime_handle_for_test(key);
        assert_eq!(
            crate::manager::lock(&shared).checkout_key_for_runtime_for_test(id),
            None,
            "the seam drops the registry entry"
        );
        let stale = preview_report(&app, key).await;
        assert_eq!(
            stale["runtimes_killed"].as_array().unwrap().len(),
            1,
            "the row still records its runtime: {stale}"
        );
        // The world the refusal must leave alone is the one the request
        // found: `/rows` reads `session_id` through the registry the seam
        // just emptied.
        let (rows_before, _sessions_before, state_before) = world_snapshot(&app, &state_path).await;

        let refused = app
            .clone()
            .oneshot(post_json("/removals", &report.to_string()))
            .await
            .unwrap();
        let body = assert_refused(
            refused,
            StatusCode::SERVICE_UNAVAILABLE,
            "a row whose runtime handle the daemon does not hold",
        )
        .await;
        let row = format!("{:?}", RowKey::Checkout(key));
        assert!(body.contains(&row), "the body names the row {row}: {body}");
        assert!(
            body.contains("runtime") && body.contains("handle"),
            "the body says the runtime handle is missing: {body}"
        );

        let (rows_after, _sessions_after, state_after) = world_snapshot(&app, &state_path).await;
        assert_eq!(rows_after, rows_before);
        assert_eq!(state_after, state_before);
        assert!(
            pid_is_alive(agent_pid),
            "a refused removal must not stop the agent process"
        );

        removal_teardown(&shared, &root);
    }

    /// `/sessions` without the four fields the daemon derives from the clock
    /// and from PTY output, which move between two reads with no request in
    /// between. `waiting_reason` is one of them: a session settling to
    /// "input" between the reads failed these comparisons under host load.
    /// Everything a removal could change stays in.
    fn settled_sessions(sessions: &serde_json::Value) -> serde_json::Value {
        let mut settled = sessions.clone();
        for entry in settled.as_array_mut().unwrap() {
            let entry = entry.as_object_mut().unwrap();
            for field in ["status", "state_source", "waiting_for_ms", "waiting_reason"] {
                entry.remove(field);
            }
        }
        settled
    }

    /// The world still equals `before`: `/rows` and the state file exactly,
    /// `/sessions` through `settled_sessions`.
    async fn assert_world_unchanged(
        app: &Router,
        state_path: &Path,
        before: &(serde_json::Value, serde_json::Value, Vec<u8>),
        marker: &str,
    ) {
        let after = world_snapshot(app, state_path).await;
        assert_eq!(after.0, before.0, "{marker}: /rows changed");
        assert_eq!(
            settled_sessions(&after.1),
            settled_sessions(&before.1),
            "{marker}: /sessions changed"
        );
        assert!(after.2 == before.2, "{marker}: the state file changed");
    }

    /// `POST /removals` with `body`, pinned to 409. The one JSON error body:
    /// it must deserialize as a `RemovalReport` and be a preview. Returns the
    /// raw body, which a client resends verbatim, and its JSON value.
    async fn assert_drift(
        app: &Router,
        body: &serde_json::Value,
        marker: &str,
    ) -> (String, serde_json::Value) {
        let response = app
            .clone()
            .oneshot(post_json("/removals", &body.to_string()))
            .await
            .unwrap();
        let status = response.status();
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .map(|value| value.to_str().unwrap().to_string());
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let raw = String::from_utf8_lossy(&bytes).into_owned();
        assert_eq!(
            status,
            StatusCode::CONFLICT,
            "21-03 status pin: {marker}: the daemon answered {status} with body {raw}"
        );
        assert!(
            content_type
                .as_deref()
                .is_some_and(|value| value.contains("json")),
            "21-03 body pin: {marker}: a 409 carried content-type {content_type:?}"
        );
        let fresh: baude_core::removal::RemovalReport = serde_json::from_str(&raw)
            .unwrap_or_else(|error| panic!("{marker}: a 409 body is a report: {error}: {raw}"));
        assert!(fresh.planned, "{marker}: a 409 body is a preview: {raw}");
        let value = serde_json::from_str(&raw).unwrap();
        (raw, value)
    }

    /// Every agent pid a report names under `runtimes_killed`.
    fn runtime_pids(report: &serde_json::Value) -> Vec<u64> {
        report["runtimes_killed"]
            .as_array()
            .unwrap()
            .iter()
            .map(|runtime| runtime["agent_pid"].as_u64().unwrap())
            .collect()
    }

    /// A real directory beside the fixture's repositories, holding one file.
    /// Returns the directory, the file and the file's bytes.
    fn sibling_directory(root: &Path) -> (PathBuf, PathBuf, Vec<u8>) {
        let sibling = root.join("sibling-project");
        std::fs::create_dir_all(&sibling).unwrap();
        let sibling = sibling.canonicalize().unwrap();
        let file = sibling.join("thesis.md");
        let bytes = b"three years of work\n".to_vec();
        std::fs::write(&file, &bytes).unwrap();
        (sibling, file, bytes)
    }

    #[tokio::test]
    async fn matrix_drift_row_set_change_is_409_then_resend_executes_then_replay_is_404() {
        let fixture = removal_fixture_two_checkouts("matrix-drift-rows").await;
        let app = &fixture.app;
        let state_path = removal_state_file(&fixture.root, &fixture.workspace);
        let repo_path = fixture.repo.path().canonicalize().unwrap();
        let main_row = rows_checkout_for_session(&rows_body(app).await, fixture.main_id);
        let repository_key = main_row["repository_key"].clone();
        let target = serde_json::json!({ "repository": repository_key });

        let stale = preview_target(app, &target).await;
        let stale_rows = stale["rows_removed"].as_array().unwrap().len();

        // The row set changes while the modal is open: a third session on a
        // second managed worktree of the same repository.
        let (_third_id, third_key, third_info) =
            admit_removal_session(&fixture.shared, app, &repo_path, Some("second")).await;
        let second_worktree = PathBuf::from(third_info["cwd"].as_str().unwrap());
        assert!(second_worktree.is_dir());
        let pids = runtime_pids(&preview_target(app, &target).await);
        assert_eq!(pids.len(), 3);
        let before = world_snapshot(app, &state_path).await;

        let (raw, fresh) = assert_drift(app, &stale, "a row-set change").await;
        assert_eq!(
            fresh["rows_removed"].as_array().unwrap().len(),
            stale_rows + 1,
            "{raw}"
        );
        assert!(
            fresh["rows_removed"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!({ "checkout": third_key })),
            "{raw}"
        );
        assert_world_unchanged(app, &state_path, &before, "after the 409").await;
        for pid in &pids {
            assert!(pid_is_alive(*pid), "a 409 stopped agent {pid}");
        }
        assert!(fixture.worktree_path.is_dir());
        assert!(second_worktree.is_dir());

        // Resending the 409 body verbatim executes it.
        let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        let resent = app
            .clone()
            .oneshot(post_json("/removals", &raw))
            .await
            .unwrap();
        let status = resent.status();
        let executed =
            String::from_utf8_lossy(&resent.into_body().collect().await.unwrap().to_bytes())
                .into_owned();
        assert_eq!(
            status,
            StatusCode::OK,
            "21-03 status pin: a resent 409 body: the daemon answered {status} with body {executed}"
        );
        let rows_after = rows_bytes(app).await;
        let rows: serde_json::Value = serde_json::from_slice(&rows_after).unwrap();
        assert!(!rows_has_repository(&rows, &repository_key), "{rows}");
        for pid in &pids {
            assert!(wait_for_pid_gone(*pid), "agent {pid} outlived its row");
        }
        assert_eq!(session_ids(app).await, Vec::<u64>::new());

        // The executed report is state-bound, not time-bound: it is now 404.
        let state_after = std::fs::read(&state_path).unwrap();
        let replayed = app
            .clone()
            .oneshot(post_json("/removals", &raw))
            .await
            .unwrap();
        assert_refused(
            replayed,
            StatusCode::NOT_FOUND,
            "an executed report sent again",
        )
        .await;
        assert_eq!(rows_bytes(app).await, rows_after);
        assert!(std::fs::read(&state_path).unwrap() == state_after);

        removal_teardown(&fixture.shared, &fixture.root);
    }

    #[tokio::test]
    async fn matrix_drift_runtime_only_change_is_409() {
        let (root, _fixture, workspace, shared, app, id, key) =
            removal_fixture("matrix-drift-runtime").await;
        let state_path = removal_state_file(&root, &workspace);

        let stale = preview_report(&app, key).await;
        let previewed_pid = previewed_agent_pid(&stale, key);

        // The agent dies and is restarted while the modal is open.
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let signalled = Command::new("kill")
            .arg(previewed_pid.to_string())
            .status()
            .unwrap();
        assert!(signalled.success());
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let sessions = body_json(app.clone().oneshot(get("/sessions")).await.unwrap()).await;
            let exited = sessions
                .as_array()
                .unwrap()
                .iter()
                .any(|session| session["id"] == id && session["status"] == "exited");
            if exited {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "session {id} never read as exited: {sessions}"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let (status, body) = removal_call(
            &app,
            &format!("/sessions/{id}/restart"),
            &serde_json::json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "restart: {body}");
        let before = world_snapshot(&app, &state_path).await;

        let (raw, fresh) = assert_drift(&app, &stale, "a runtime-only change").await;
        assert_eq!(fresh["rows_removed"], stale["rows_removed"], "{raw}");
        assert_eq!(fresh["paths_deleted"], stale["paths_deleted"], "{raw}");
        assert_ne!(fresh["runtimes_killed"], stale["runtimes_killed"], "{raw}");
        let fresh_pid = previewed_agent_pid(&fresh, key);
        assert_ne!(fresh_pid, previewed_pid);
        assert_world_unchanged(&app, &state_path, &before, "after the 409").await;
        assert!(
            pid_is_alive(fresh_pid),
            "a 409 stopped the restarted agent {fresh_pid}"
        );
        eprintln!(
            "21-03 observation: runtime-only drift previewed agent_pid {previewed_pid}, fresh \
             agent_pid {fresh_pid}, session ids after restart {:?}, previewed session id {id}",
            session_ids(&app).await
        );

        removal_teardown(&shared, &root);
    }

    #[tokio::test]
    async fn matrix_drift_tampered_paths_deleted_is_409_and_touches_nothing() {
        let fixture = removal_fixture_two_checkouts("matrix-drift-paths").await;
        let app = &fixture.app;
        let state_path = removal_state_file(&fixture.root, &fixture.workspace);
        let target = serde_json::json!({ "checkout": fixture.worktree_key });
        let previewed = preview_target(app, &target).await;
        let planned_paths = report_paths(&previewed, "paths_deleted");
        assert_eq!(planned_paths.len(), 1, "{previewed}");
        assert_eq!(
            Path::new(&planned_paths[0]).canonicalize().unwrap(),
            fixture.worktree_path.canonicalize().unwrap()
        );
        let (sibling, sibling_file, sibling_bytes) = sibling_directory(&fixture.root);

        let mut tampered = previewed.clone();
        tampered["paths_deleted"] = serde_json::json!([sibling]);
        let before = world_snapshot(app, &state_path).await;

        let (raw, fresh) = assert_drift(app, &tampered, "a tampered paths_deleted").await;
        assert_eq!(
            report_paths(&fresh, "paths_deleted"),
            planned_paths,
            "{raw}"
        );
        assert!(sibling.is_dir());
        assert_eq!(std::fs::read(&sibling_file).unwrap(), sibling_bytes);
        assert!(fixture.worktree_path.is_dir());
        assert_world_unchanged(app, &state_path, &before, "after the 409").await;
        for pid in runtime_pids(&previewed) {
            assert!(pid_is_alive(pid), "a 409 stopped agent {pid}");
        }

        removal_teardown(&fixture.shared, &fixture.root);
    }

    /// The property the superseded plan registered as T-21-05: a body that
    /// passes the recheck names nothing the daemon acts on.
    #[tokio::test]
    async fn matrix_drift_uncompared_fields_cannot_steer_the_daemon() {
        let fixture = removal_fixture_two_checkouts("matrix-drift-steer").await;
        let app = &fixture.app;
        let target = serde_json::json!({ "checkout": fixture.worktree_key });
        let previewed = preview_target(app, &target).await;
        let planned_paths = report_paths(&previewed, "paths_deleted");
        assert_eq!(planned_paths.len(), 1, "{previewed}");
        let (sibling, sibling_file, sibling_bytes) = sibling_directory(&fixture.root);
        let sibling_text = sibling.to_str().unwrap().to_string();

        // The three compared sets and the target stay exactly as previewed.
        // Every other field is rewritten with a type-valid value that names
        // the sibling.
        let mut steering = previewed.clone();
        steering["paths_kept"] = serde_json::json!([sibling]);
        steering["already_removed"] = serde_json::json!([sibling]);
        steering["planned"] = serde_json::json!(false);
        steering["persistence"] = serde_json::json!({ "outcome": "saved" });
        steering["cleared"] = serde_json::json!([
            { "kind": "repository_dir", "path": sibling },
            { "kind": "marker", "path": sibling },
        ]);
        steering["extra"] = serde_json::json!({ "delete": sibling });
        for field in ["target", "rows_removed", "runtimes_killed", "paths_deleted"] {
            assert_eq!(steering[field], previewed[field]);
        }

        let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        let (status, body) = removal_call(app, "/removals", &steering).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "21-03 status pin: uncompared fields rewritten: the daemon answered {status} with \
             body {body}"
        );
        let executed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(report_paths(&executed, "paths_deleted"), planned_paths);
        for field in ["paths_kept", "already_removed"] {
            assert!(
                !report_paths(&executed, field).contains(&sibling_text),
                "{field} echoed the sibling: {body}"
            );
        }
        assert!(
            !executed["cleared"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["path"] == sibling_text.as_str()),
            "cleared echoed the sibling: {body}"
        );
        assert!(!fixture.worktree_path.exists());
        assert!(sibling.is_dir());
        assert_eq!(std::fs::read(&sibling_file).unwrap(), sibling_bytes);

        removal_teardown(&fixture.shared, &fixture.root);
    }

    #[tokio::test]
    async fn matrix_drift_holds_for_a_standalone_row() {
        let (root, _owner, folder, workspace, shared, app) = folder_fixture("matrix-drift-folder");
        let state_path = removal_state_file(&root, &workspace);
        let id = opened_folder_id(&app, &folder).await;
        let key = standalone_key_of(&only_standalone_row(&app).await);
        let row = serde_json::json!({ "standalone": key });

        let stale = preview_target(&app, &row).await;
        let agent_pid = only_runtime_pid(&stale);

        // Closing the session keeps the row and ends its runtime.
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let (status, body) = delete_session_status(&app, id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        assert!(wait_for_pid_gone(agent_pid));
        let before = world_snapshot(&app, &state_path).await;

        let (raw, fresh) = assert_drift(&app, &stale, "a standalone row whose runtime ended").await;
        assert_eq!(fresh["rows_removed"], stale["rows_removed"], "{raw}");
        assert_eq!(fresh["runtimes_killed"], serde_json::json!([]), "{raw}");
        assert_eq!(fresh["paths_deleted"], serde_json::json!([]), "{raw}");
        assert_world_unchanged(&app, &state_path, &before, "after the 409").await;

        let resent = app
            .clone()
            .oneshot(post_json("/removals", &raw))
            .await
            .unwrap();
        let status = resent.status();
        let executed =
            String::from_utf8_lossy(&resent.into_body().collect().await.unwrap().to_bytes())
                .into_owned();
        assert_eq!(
            status,
            StatusCode::OK,
            "21-03 status pin: a resent 409 body: the daemon answered {status} with body {executed}"
        );
        assert_eq!(rows_body(&app).await["standalone"], serde_json::json!([]));
        assert!(folder.is_dir());
        assert_eq!(
            std::fs::read(folder.join("todo.txt")).unwrap(),
            FOLDER_TODO_BYTES
        );

        removal_teardown(&shared, &root);
    }

    /// `POST /removals` with `body`, pinned to 200. Returns the executed
    /// report.
    async fn assert_executed(
        app: &Router,
        body: &serde_json::Value,
        marker: &str,
    ) -> serde_json::Value {
        let (status, text) = removal_call(app, "/removals", body).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "21-03 status pin: {marker}: the daemon answered {status} with body {text}"
        );
        serde_json::from_str(&text).unwrap()
    }

    /// `POST /removals` with `body` and hand back the response unread, for
    /// `assert_refused`.
    async fn removal_response(app: &Router, body: &serde_json::Value) -> axum::response::Response {
        app.clone()
            .oneshot(post_json("/removals", &body.to_string()))
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn matrix_failure_runtime_survived_is_500_then_retry_succeeds() {
        let (root, _fixture, workspace, shared, app, id, key) =
            removal_fixture("matrix-survived").await;
        let state_path = removal_state_file(&root, &workspace);
        let previewed = preview_report(&app, key).await;
        let agent_pid = previewed_agent_pid(&previewed, key);
        let before = world_snapshot(&app, &state_path).await;

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        crate::manager::lock(&shared)
            .fail_next_agent_teardown_for_test(id, "agent stop refused once");
        let body = assert_refused(
            removal_response(&app, &previewed).await,
            StatusCode::INTERNAL_SERVER_ERROR,
            "a runtime that survived the kill stage",
        )
        .await;
        assert!(body.contains("survived the kill stage"), "{body}");
        assert!(
            body.contains(&format!("{:?}", RowKey::Checkout(key))),
            "{body}"
        );
        assert_eq!(session_ids(&app).await, [id]);
        {
            let manager = crate::manager::lock(&shared);
            assert_eq!(manager.checkout_key_for_runtime_for_test(id), Some(key));
            assert!(!manager.persistence_status().dirty);
        }
        assert_eq!(rows_body(&app).await, before.0);
        assert!(std::fs::read(&state_path).unwrap() == before.2);

        // A fresh preview and its execute then succeed.
        let retried = preview_report(&app, key).await;
        assert_executed(&app, &retried, "the retry after a survived runtime").await;
        assert!(wait_for_pid_gone(agent_pid));
        assert_eq!(session_ids(&app).await, Vec::<u64>::new());

        removal_teardown(&shared, &root);
    }

    #[tokio::test]
    async fn matrix_failure_standalone_runtime_survived_is_500_then_retry_succeeds() {
        let (root, _owner, folder, workspace, shared, app) =
            folder_fixture("matrix-survived-folder");
        let state_path = removal_state_file(&root, &workspace);
        let id = opened_folder_id(&app, &folder).await;
        let entry = only_standalone_row(&app).await;
        assert_eq!(entry["session_id"].as_u64(), Some(id), "{entry}");
        let row = serde_json::json!({ "standalone": standalone_key_of(&entry) });

        let previewed = preview_target(&app, &row).await;
        let agent_pid = only_runtime_pid(&previewed);
        let before = world_snapshot(&app, &state_path).await;

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        crate::manager::lock(&shared)
            .fail_next_agent_teardown_for_test(id, "agent stop refused once");
        let body = assert_refused(
            removal_response(&app, &previewed).await,
            StatusCode::INTERNAL_SERVER_ERROR,
            "a standalone runtime that survived the kill stage",
        )
        .await;
        assert!(body.contains("survived the kill stage"), "{body}");
        assert_eq!(session_ids(&app).await, [id]);
        let held = only_standalone_row(&app).await;
        assert_eq!(held["session_id"].as_u64(), Some(id), "{held}");
        assert!(std::fs::read(&state_path).unwrap() == before.2);
        assert!(!crate::manager::lock(&shared).persistence_status().dirty);
        assert_folder_untouched(&folder);

        let retried = preview_target(&app, &row).await;
        let executed = assert_executed(&app, &retried, "the retry on a standalone row").await;
        let killed = executed["runtimes_killed"].as_array().unwrap();
        assert_eq!(killed.len(), 1, "{executed}");
        assert_eq!(killed[0]["row"], row, "{executed}");
        assert!(wait_for_pid_gone(agent_pid));
        assert_eq!(rows_body(&app).await["standalone"], serde_json::json!([]));
        assert_eq!(session_ids(&app).await, Vec::<u64>::new());
        assert_folder_untouched(&folder);

        removal_teardown(&shared, &root);
    }

    #[tokio::test]
    async fn matrix_failure_parent_abort_keeps_every_handle_held() {
        let fixture = removal_fixture_two_checkouts("matrix-parent-abort").await;
        let app = &fixture.app;
        let state_path = removal_state_file(&fixture.root, &fixture.workspace);
        let main_row = rows_checkout_for_session(&rows_body(app).await, fixture.main_id);
        let repository_key = main_row["repository_key"].clone();
        let target = serde_json::json!({ "repository": repository_key });
        let previewed = preview_target(app, &target).await;
        let planned = previewed["runtimes_killed"].as_array().unwrap();
        assert_eq!(planned.len(), 2, "{previewed}");
        let main_json = serde_json::json!({ "checkout": fixture.main_key });
        let worktree_json = serde_json::json!({ "checkout": fixture.worktree_key });

        // Arm the row the preview lists last, so one child may stop first.
        let armed_is_main = planned[1]["row"] == main_json;
        assert!(armed_is_main || planned[1]["row"] == worktree_json);
        let (armed_id, armed_key, other_pid) = if armed_is_main {
            (fixture.main_id, fixture.main_key, &planned[0]["agent_pid"])
        } else {
            (
                fixture.worktree_id,
                fixture.worktree_key,
                &planned[0]["agent_pid"],
            )
        };
        let other_pid = other_pid.as_u64().unwrap();
        let before = world_snapshot(app, &state_path).await;

        let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        crate::manager::lock(&fixture.shared)
            .fail_next_agent_teardown_for_test(armed_id, "agent stop refused once");
        let body = assert_refused(
            removal_response(app, &previewed).await,
            StatusCode::INTERNAL_SERVER_ERROR,
            "a repository removal that aborted on its second runtime",
        )
        .await;
        assert!(
            body.contains(&format!("{:?}", RowKey::Checkout(armed_key))),
            "the 500 names the armed row: {body}"
        );
        assert_eq!(
            session_ids(app).await,
            [fixture.main_id, fixture.worktree_id]
        );
        {
            let manager = crate::manager::lock(&fixture.shared);
            assert_eq!(
                manager.checkout_key_for_runtime_for_test(fixture.main_id),
                Some(fixture.main_key)
            );
            assert_eq!(
                manager.checkout_key_for_runtime_for_test(fixture.worktree_id),
                Some(fixture.worktree_key)
            );
            assert!(!manager.persistence_status().dirty);
        }
        assert_eq!(
            rows_body(app).await,
            before.0,
            "all three rows still served"
        );
        assert!(fixture.worktree_path.is_dir());
        assert!(std::fs::read(&state_path).unwrap() == before.2);
        eprintln!(
            "21-03 observation: parent abort armed the {} row, listed last; the other child's \
             agent pid {other_pid} was {} after the 500",
            if armed_is_main { "main" } else { "worktree" },
            if pid_is_alive(other_pid) {
                "alive"
            } else {
                "dead"
            }
        );

        let retried = preview_target(app, &target).await;
        let executed = assert_executed(app, &retried, "the retry after a parent abort").await;
        assert_eq!(executed["rows_removed"].as_array().unwrap().len(), 3);
        assert!(!rows_has_repository(&rows_body(app).await, &repository_key));
        assert_eq!(session_ids(app).await, Vec::<u64>::new());
        for pid in runtime_pids(&previewed) {
            assert!(wait_for_pid_gone(pid), "agent {pid} outlived its row");
        }

        removal_teardown(&fixture.shared, &fixture.root);
    }

    /// The API-01 interrupted edge: core's disk stage runs before its one
    /// save, so a save that fails leaves the row stored and the worktree
    /// gone. The retry converges through 409 to 200.
    #[tokio::test]
    async fn matrix_failure_persist_is_503_and_the_retry_converges() {
        let root = removal_root("matrix-persist");
        let (_upstream, clone) = cloned_repo(&root);
        let (workspace, shared, app) = removal_daemon(&root);
        let state_path = removal_state_file(&root, &workspace);
        admit_removal_session(&shared, &app, &clone, None).await;
        let (worktree_id, worktree_key, info) =
            admit_removal_session(&shared, &app, &clone, Some("topic")).await;
        let worktree_path = PathBuf::from(info["cwd"].as_str().unwrap());
        assert!(worktree_path.is_dir());
        let branch_ref = git_read(&worktree_path, &["symbolic-ref", "-q", "HEAD"])
            .expect("the managed worktree sits on a branch");
        let target = serde_json::json!({ "checkout": worktree_key });
        let previewed = preview_target(&app, &target).await;
        let planned_paths = report_paths(&previewed, "paths_deleted");
        assert_eq!(planned_paths.len(), 1, "{previewed}");
        let before = world_snapshot(&app, &state_path).await;

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        crate::manager::lock(&shared).persist_at_for_test(
            &root,
            &workspace,
            Some(baude_core::persist::AtomicFailure::Rename),
        );
        let interrupted = assert_refused(
            removal_response(&app, &previewed).await,
            StatusCode::SERVICE_UNAVAILABLE,
            "a save that failed before the replacement committed",
        )
        .await;
        assert!(interrupted.contains("could not persist"), "{interrupted}");
        let rows = rows_body(&app).await;
        assert_eq!(
            rows_checkout_for_session(&rows, worktree_id)["checkout_key"],
            serde_json::json!(worktree_key),
            "the row is stored and its handle restored: {rows}"
        );
        assert!(session_ids(&app).await.contains(&worktree_id));
        assert!(std::fs::read(&state_path).unwrap() == before.2);
        {
            let status = crate::manager::lock(&shared).persistence_status();
            assert!(status.dirty, "a failed save leaves the daemon dirty");
            assert!(status.error.is_some(), "a failed save records its error");
        }
        assert!(
            !worktree_path.exists(),
            "the disk stage ran before the save"
        );

        // Replayed with no re-arming: the path is gone, so the body drifted.
        let (replayed, fresh) =
            assert_drift(&app, &previewed, "the interrupted removal replayed").await;
        assert_eq!(report_paths(&fresh, "already_removed"), planned_paths);
        assert_eq!(fresh["paths_deleted"], serde_json::json!([]), "{replayed}");

        let (status, converged) = removal_call(&app, "/removals", &fresh).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "21-03 status pin: the 409 body resent: the daemon answered {status} with body \
             {converged}"
        );
        let executed: serde_json::Value = serde_json::from_str(&converged).unwrap();
        assert_eq!(
            executed["persistence"],
            serde_json::json!({ "outcome": "saved" })
        );
        eprintln!("21-03 observation: convergence 503 body: {interrupted}");
        eprintln!("21-03 observation: convergence 409 body: {replayed}");
        eprintln!("21-03 observation: convergence 200 body: {converged}");

        assert!(
            git_read(&clone, &["show-ref", "--verify", &branch_ref]).is_some(),
            "{branch_ref} no longer resolves"
        );
        assert!(git_read(&clone, &["rev-parse", "--git-dir"]).is_some());
        assert!(!crate::manager::lock(&shared).persistence_status().dirty);

        // A fresh restore does not list the row.
        crate::manager::lock(&shared).kill_all_and_reap_for_test();
        let mut restored = Manager::new(REMOVAL_AGENT_CMD.into(), true);
        restored.restore_at(&root, &workspace);
        assert!(matches!(
            restored.preview_removal(RemovalTarget::Checkout(worktree_key)),
            Err(RemovalError::UnknownTarget(_))
        ));
        restored.kill_all_and_reap_for_test();
    }

    #[tokio::test]
    async fn matrix_failure_committed_replacement_is_a_200_saved_degraded() {
        let (root, _fixture, workspace, shared, app, id, key) =
            removal_fixture("matrix-degraded").await;
        let previewed = preview_report(&app, key).await;
        let agent_pid = previewed_agent_pid(&previewed, key);

        crate::manager::lock(&shared).persist_at_for_test(
            &root,
            &workspace,
            Some(baude_core::persist::AtomicFailure::DirectorySync),
        );
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let executed =
            assert_executed(&app, &previewed, "a save whose replacement committed").await;
        assert_eq!(
            executed["persistence"]["outcome"], "saved_degraded",
            "{executed}"
        );
        let detail = executed["persistence"]["detail"]
            .as_str()
            .unwrap_or_else(|| panic!("a degraded save carries a detail: {executed}"))
            .to_string();
        assert!(!detail.is_empty());
        assert_eq!(
            checkout_entries(&rows_body(&app).await),
            Vec::<serde_json::Value>::new()
        );
        assert_eq!(session_ids(&app).await, Vec::<u64>::new());
        assert!(wait_for_pid_gone(agent_pid));
        {
            let manager = crate::manager::lock(&shared);
            assert_eq!(manager.checkout_key_for_runtime_for_test(id), None);
            let status = manager.persistence_status();
            assert!(status.dirty, "a degraded save leaves the daemon dirty");
            assert_eq!(status.error.as_deref(), Some(detail.as_str()));
        }

        let mut restored = Manager::new(REMOVAL_AGENT_CMD.into(), true);
        assert_eq!(restored.restore_at(&root, &workspace), 0);
        assert!(matches!(
            restored.preview_removal(RemovalTarget::Checkout(key)),
            Err(RemovalError::UnknownTarget(_))
        ));

        removal_teardown(&shared, &root);
    }

    #[tokio::test]
    async fn matrix_failure_busy_repository_is_503_before_any_kill() {
        let (root, _fixture, workspace, shared, app, id, key) =
            removal_fixture("matrix-busy").await;
        let state_path = removal_state_file(&root, &workspace);
        let row = rows_checkout_for_session(&rows_body(&app).await, id);
        let repository: baude_core::repository::RepositoryKey =
            serde_json::from_value(row["repository_key"].clone()).unwrap();
        let previewed = preview_report(&app, key).await;
        let agent_pid = previewed_agent_pid(&previewed, key);
        let before = world_snapshot(&app, &state_path).await;

        // A real reservation, held across the request with the manager lock
        // released.
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let reservation = crate::manager::lock(&shared).reserve_repository_for_test(repository);
        let body = assert_refused(
            removal_response(&app, &previewed).await,
            StatusCode::SERVICE_UNAVAILABLE,
            "a repository another mutation holds",
        )
        .await;
        assert!(body.starts_with("repository busy:"), "{body}");
        assert!(pid_is_alive(agent_pid), "a busy refusal stopped the agent");
        assert_world_unchanged(&app, &state_path, &before, "after the busy 503").await;

        drop(reservation);
        assert_executed(
            &app,
            &previewed,
            "the same body once the repository is free",
        )
        .await;
        assert!(wait_for_pid_gone(agent_pid));

        removal_teardown(&shared, &root);
    }

    #[tokio::test]
    async fn matrix_failure_blocked_persistence_is_503_before_the_target_is_looked_up() {
        let (root, _fixture, workspace, shared, app, _id, key) =
            removal_fixture("matrix-blocked").await;
        let report = preview_report(&app, key).await;
        let agent_pid = previewed_agent_pid(&report, key);

        // A second daemon whose state file the loader rejects: persistence is
        // blocked by its real cause, and this daemon stores no row at all.
        let second_root = removal_root("matrix-blocked-second");
        let second_state = removal_state_file(&second_root, &workspace);
        std::fs::create_dir_all(second_state.parent().unwrap()).unwrap();
        std::fs::write(&second_state, b"this is not a state file\n").unwrap();
        let (blocked, blocked_app) = restarted_daemon(&second_root, &workspace, REMOVAL_AGENT_CMD);
        {
            let manager = crate::manager::lock(&blocked);
            assert!(
                manager.persistence_status().blocked,
                "the loader rejected the state file, so persistence is blocked"
            );
            assert!(matches!(
                manager.preview_removal(RemovalTarget::Checkout(key)),
                Err(RemovalError::UnknownTarget(_))
            ));
        }

        let body = assert_refused(
            removal_response(&blocked_app, &report).await,
            StatusCode::SERVICE_UNAVAILABLE,
            "blocked persistence, for a target this daemon does not store",
        )
        .await;
        assert!(body.contains("persistence is blocked"), "{body}");
        assert!(pid_is_alive(agent_pid));

        removal_teardown(&shared, &root);
    }

    #[tokio::test]
    async fn matrix_refused_admission_is_400_plain_text() {
        let fixture = removal_fixture_two_checkouts("matrix-admission").await;
        let app = &fixture.app;

        // 21-10's recorded case: the path of a managed worktree the daemon
        // removed, so nothing is there to admit.
        let removed = fixture.worktree_path.clone();
        let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        removed_over_routes(
            app,
            &serde_json::json!({ "checkout": fixture.worktree_key }),
        )
        .await;
        assert!(!removed.exists());
        // A path that never existed, and a path that is a file.
        let never_made = fixture.root.join("never-made");
        let file = fixture.root.join("notes.txt");
        std::fs::write(&file, b"not a folder\n").unwrap();

        for (case, path) in [
            ("a removed managed worktree", &removed),
            ("a path that never existed", &never_made),
            ("a regular file", &file),
        ] {
            let rows_before = rows_bytes(app).await;
            let sessions_before = session_ids(app).await;
            let response = app
                .clone()
                .oneshot(post_json(
                    "/sessions",
                    &serde_json::json!({ "repo": path }).to_string(),
                ))
                .await
                .unwrap();
            let body = assert_refused(response, StatusCode::BAD_REQUEST, case).await;
            assert!(body.contains("not a directory"), "{case}: {body}");
            assert_eq!(rows_bytes(app).await, rows_before, "{case}");
            assert_eq!(session_ids(app).await, sessions_before, "{case}");
        }

        removal_teardown(&fixture.shared, &fixture.root);
    }

    /// An open `GET /events` response body, with the bytes read off it that
    /// no message has consumed yet.
    struct EventsBody {
        body: Body,
        pending: Vec<u8>,
    }

    /// One SSE message as it arrived on the wire.
    #[derive(Debug)]
    struct SseFrame {
        /// The `event:` field.
        event: String,
        /// Every `data:` line, joined by a newline. A single-line payload
        /// holds no newline.
        data: String,
        /// The message exactly as read, terminator included.
        raw: String,
    }

    /// `GET /events` through the router, pinned to 200 and an SSE content
    /// type. The subscription exists once this returns: the handler takes its
    /// receiver before it builds the stream.
    async fn open_events(app: &Router) -> EventsBody {
        let response = app.clone().oneshot(get("/events")).await.unwrap();
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "21-04 events pin: GET /events must open a stream"
        );
        let content_type = response.headers()[header::CONTENT_TYPE].to_str().unwrap();
        assert!(
            content_type.starts_with("text/event-stream"),
            "21-04 events pin: GET /events content-type is {content_type}"
        );
        EventsBody {
            body: response.into_body(),
            pending: Vec::new(),
        }
    }

    /// The next SSE message off `events`, or `None` when `within` passes
    /// without a complete one. A message made only of comment lines, which is
    /// what a keep-alive is, is skipped. `body_json` cannot stand in: its
    /// `collect` never returns on a stream that stays open.
    ///
    /// Panics when the body ends. The daemon ends this stream only at
    /// shutdown, so an end inside a test is the route giving up on its
    /// subscriber, never an empty read.
    async fn next_sse_frame(events: &mut EventsBody, within: Duration) -> Option<SseFrame> {
        let deadline = tokio::time::Instant::now() + within;
        loop {
            while let Some(end) = events
                .pending
                .windows(2)
                .position(|pair| pair == b"\n\n")
                .map(|start| start + 2)
            {
                let raw: Vec<u8> = events.pending.drain(..end).collect();
                let raw = String::from_utf8(raw).expect("an SSE message is UTF-8");
                let mut event = String::new();
                let mut data: Vec<&str> = Vec::new();
                for line in raw.lines() {
                    if let Some(value) = line.strip_prefix("event:") {
                        event = value.strip_prefix(' ').unwrap_or(value).to_string();
                    } else if let Some(value) = line.strip_prefix("data:") {
                        data.push(value.strip_prefix(' ').unwrap_or(value));
                    }
                }
                if event.is_empty() && data.is_empty() {
                    continue;
                }
                let data = data.join("\n");
                return Some(SseFrame { event, data, raw });
            }
            let chunk = match tokio::time::timeout_at(deadline, events.body.frame()).await {
                Err(_) => return None,
                Ok(None) => panic!("21-04 events pin: the events stream ended"),
                Ok(Some(chunk)) => chunk.expect("the events body reads without error"),
            };
            if let Ok(bytes) = chunk.into_data() {
                events.pending.extend_from_slice(&bytes);
            }
        }
    }

    /// The next message, pinned to the named `rows_removed` event carrying
    /// one data line, parsed.
    async fn expect_rows_removed(events: &mut EventsBody, marker: &str) -> serde_json::Value {
        let frame = next_sse_frame(events, Duration::from_secs(5))
            .await
            .unwrap_or_else(|| {
                panic!("21-04 events pin: {marker}: no message within 5 s of a committed removal")
            });
        assert_eq!(frame.event, "rows_removed", "{marker}: {frame:?}");
        assert!(
            !frame.data.contains('\n'),
            "{marker}: the report must travel on one data line: {frame:?}"
        );
        assert!(
            frame.raw.starts_with("event: rows_removed\ndata: {") && frame.raw.ends_with("}\n\n"),
            "{marker}: unexpected wire framing: {:?}",
            frame.raw
        );
        serde_json::from_str(&frame.data)
            .unwrap_or_else(|error| panic!("{marker}: the data line is JSON: {error}: {frame:?}"))
    }

    /// Whether `/rows` still serves the row a report names as `row`.
    fn rows_lists(rows: &serde_json::Value, row: &serde_json::Value) -> bool {
        let repositories = rows["repositories"].as_array().unwrap();
        if let Some(key) = row.get("checkout") {
            return checkout_entries(rows)
                .iter()
                .any(|entry| &entry["checkout_key"] == key);
        }
        if let Some(key) = row.get("repository") {
            return repositories
                .iter()
                .any(|parent| &parent["repository_key"] == key);
        }
        if let Some(key) = row.get("standalone") {
            return rows["standalone"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| &entry["standalone_key"] == key);
        }
        panic!("not a row key: {row}");
    }

    #[tokio::test]
    async fn events_removal_over_rest_reaches_a_subscriber() {
        let (root, _fixture, workspace, shared, app, _id, key) =
            removal_fixture("events-tracer").await;
        let row = serde_json::json!({ "checkout": key });
        let mut events = open_events(&app).await;
        assert!(rows_lists(&rows_body(&app).await, &row));

        let previewed = preview_report(&app, key).await;
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let response = removal_response(&app, &previewed).await;
        assert_eq!(response.status(), StatusCode::OK);
        let executed = body_json(response).await;
        assert_eq!(executed["rows_removed"], serde_json::json!([row]));

        let announced = expect_rows_removed(&mut events, "one checkout row").await;
        assert_eq!(
            announced, executed,
            "the message carries the JSON the removal returned"
        );

        // What a client acting on the message finds: the row is gone from
        // the listing and from the state a fresh daemon would restore.
        assert!(!rows_lists(&rows_body(&app).await, &row));
        let mut restored = Manager::new(REMOVAL_AGENT_CMD.into(), true);
        assert_eq!(restored.restore_at(&root, &workspace), 0);
        assert!(matches!(
            restored.preview_removal(RemovalTarget::Checkout(key)),
            Err(RemovalError::UnknownTarget(_))
        ));

        removal_teardown(&shared, &root);
    }

    #[tokio::test]
    async fn events_two_subscribers_each_receive_one_message() {
        let (root, _fixture, _workspace, shared, app, _id, key) =
            removal_fixture("events-two-subscribers").await;
        let mut first = open_events(&app).await;
        let mut second = open_events(&app).await;

        let previewed = preview_report(&app, key).await;
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let response = removal_response(&app, &previewed).await;
        assert_eq!(response.status(), StatusCode::OK);
        let executed = body_json(response).await;

        for (name, events) in [("first", &mut first), ("second", &mut second)] {
            let announced = expect_rows_removed(events, name).await;
            assert_eq!(announced, executed, "{name} subscriber");
            let extra = next_sse_frame(events, Duration::from_millis(300)).await;
            assert!(
                extra.is_none(),
                "{name} subscriber read a second message for one removal: {extra:?}"
            );
        }

        removal_teardown(&shared, &root);
    }

    #[tokio::test]
    async fn events_no_history_for_a_late_subscriber() {
        let (root, _fixture, _workspace, shared, app, _id, key) =
            removal_fixture("events-late-subscriber").await;
        // An earlier subscriber proves the removal was announced at all, so
        // the silence below is the absence of replay and not of publishing.
        let mut early = open_events(&app).await;
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let executed = execute_previewed(&app, key).await;
        assert_eq!(executed.status(), StatusCode::OK);
        expect_rows_removed(&mut early, "the subscriber that was connected").await;

        let mut late = open_events(&app).await;
        let replayed = next_sse_frame(&mut late, Duration::from_millis(500)).await;
        assert!(
            replayed.is_none(),
            "a subscriber that connected after the removal was sent its history: {replayed:?}"
        );

        removal_teardown(&shared, &root);
    }

    /// No complete message arrives on `events` within `within`. An empty read
    /// passes; a keep-alive comment is not a message.
    async fn expect_silence(events: &mut EventsBody, within: Duration, marker: &str) {
        let frame = next_sse_frame(events, within).await;
        assert!(
            frame.is_none(),
            "{marker}: a message was published where none belongs: {frame:?}"
        );
    }

    /// The message for a removal that returned `executed`, and nothing after
    /// it: one removal is one message.
    async fn expect_exactly_one(
        events: &mut EventsBody,
        executed: &serde_json::Value,
        marker: &str,
    ) -> serde_json::Value {
        let announced = expect_rows_removed(events, marker).await;
        assert_eq!(
            announced["rows_removed"], executed["rows_removed"],
            "{marker}: the message lists the rows the 200 body listed"
        );
        assert_eq!(&announced, executed, "{marker}");
        expect_silence(events, Duration::from_millis(300), marker).await;
        announced
    }

    #[tokio::test]
    async fn events_cover_standalone_and_repository_rows() {
        {
            let (root, _owner, folder, _workspace, shared, app) =
                folder_fixture("events-standalone");
            opened_folder_id(&app, &folder).await;
            let entry = only_standalone_row(&app).await;
            let row = serde_json::json!({ "standalone": standalone_key_of(&entry) });
            let mut events = open_events(&app).await;

            let previewed = preview_target(&app, &row).await;
            let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
            let executed = assert_executed(&app, &previewed, "a standalone row").await;
            assert_eq!(executed["rows_removed"], serde_json::json!([row]));
            expect_exactly_one(&mut events, &executed, "a standalone row").await;
            assert!(!rows_lists(&rows_body(&app).await, &row));

            removal_teardown(&shared, &root);
        }

        let fixture = removal_fixture_two_checkouts("events-repository").await;
        let app = &fixture.app;
        let main_row = rows_checkout_for_session(&rows_body(app).await, fixture.main_id);
        let target = serde_json::json!({ "repository": main_row["repository_key"] });
        let mut events = open_events(app).await;

        let previewed = preview_target(app, &target).await;
        let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        let executed = assert_executed(app, &previewed, "a repository parent").await;
        let removed = executed["rows_removed"].as_array().unwrap().clone();
        for row in [
            serde_json::json!({ "checkout": fixture.main_key }),
            serde_json::json!({ "checkout": fixture.worktree_key }),
            target.clone(),
        ] {
            assert!(removed.contains(&row), "{row} is missing from {executed}");
        }
        assert_eq!(removed.len(), 3, "{executed}");
        // The parent and both children travel in one message, not three.
        expect_exactly_one(&mut events, &executed, "a repository parent").await;
        let rows = rows_body(app).await;
        for row in &removed {
            assert!(!rows_lists(&rows, row), "{row} is still served: {rows}");
        }

        removal_teardown(&fixture.shared, &fixture.root);
    }

    #[tokio::test]
    async fn events_silent_on_drift_409() {
        let fixture = removal_fixture_two_checkouts("events-drift").await;
        let app = &fixture.app;
        let repo_path = fixture.repo.path().canonicalize().unwrap();
        let main_row = rows_checkout_for_session(&rows_body(app).await, fixture.main_id);
        let target = serde_json::json!({ "repository": main_row["repository_key"] });
        let mut events = open_events(app).await;

        let stale = preview_target(app, &target).await;
        // The row set changes between preview and execute.
        admit_removal_session(&fixture.shared, app, &repo_path, Some("second")).await;
        assert_drift(app, &stale, "a row-set change").await;
        expect_silence(&mut events, Duration::from_millis(500), "after the 409").await;

        let retried = preview_target(app, &target).await;
        let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        let executed = assert_executed(app, &retried, "the re-previewed removal").await;
        assert_eq!(
            executed["rows_removed"].as_array().unwrap().len(),
            4,
            "{executed}"
        );
        expect_exactly_one(&mut events, &executed, "the re-previewed removal").await;

        removal_teardown(&fixture.shared, &fixture.root);
    }

    #[tokio::test]
    async fn events_silent_on_runtime_survived_500() {
        let (root, _fixture, _workspace, shared, app, id, key) =
            removal_fixture("events-survived").await;
        let mut events = open_events(&app).await;
        let previewed = preview_report(&app, key).await;

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        crate::manager::lock(&shared)
            .fail_next_agent_teardown_for_test(id, "agent stop refused once");
        assert_refused(
            removal_response(&app, &previewed).await,
            StatusCode::INTERNAL_SERVER_ERROR,
            "a runtime that survived the kill stage",
        )
        .await;
        expect_silence(&mut events, Duration::from_millis(500), "after the 500").await;

        // The double fails one teardown, so a fresh preview then executes.
        let retried = preview_report(&app, key).await;
        let executed = assert_executed(&app, &retried, "the retry after a 500").await;
        expect_exactly_one(&mut events, &executed, "the retry after a 500").await;

        removal_teardown(&shared, &root);
    }

    /// The early-send detector. Core kills, deletes and only then saves, so a
    /// daemon that published before the save returned would announce a
    /// removal this 503 never committed.
    #[tokio::test]
    async fn events_silent_on_persistence_503() {
        let fixture = removal_fixture_two_checkouts("events-persist").await;
        let app = &fixture.app;
        let target = serde_json::json!({ "checkout": fixture.worktree_key });
        let mut events = open_events(app).await;
        let previewed = preview_target(app, &target).await;

        let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        crate::manager::lock(&fixture.shared).persist_at_for_test(
            &fixture.root,
            &fixture.workspace,
            Some(baude_core::persist::AtomicFailure::Rename),
        );
        assert_refused(
            removal_response(app, &previewed).await,
            StatusCode::SERVICE_UNAVAILABLE,
            "a save that failed before the replacement committed",
        )
        .await;
        assert!(rows_lists(&rows_body(app).await, &target));
        expect_silence(
            &mut events,
            Duration::from_millis(500),
            "21-04 early-send pin: a 503 removed nothing",
        )
        .await;

        // The worktree directory is already gone, so the stale body drifted.
        // That 409 commits nothing either.
        assert_drift(app, &previewed, "the interrupted removal replayed").await;
        expect_silence(&mut events, Duration::from_millis(500), "after the 409").await;

        let retried = preview_target(app, &target).await;
        let executed = assert_executed(app, &retried, "the retry after a 503").await;
        assert_eq!(
            executed["persistence"],
            serde_json::json!({ "outcome": "saved" })
        );
        expect_exactly_one(&mut events, &executed, "the retry after a 503").await;
        assert!(!rows_lists(&rows_body(app).await, &target));

        removal_teardown(&fixture.shared, &fixture.root);
    }

    #[tokio::test]
    async fn events_saved_degraded_publishes_exactly_one() {
        let (root, _fixture, workspace, shared, app, _id, key) =
            removal_fixture("events-degraded").await;
        let mut events = open_events(&app).await;
        let previewed = preview_report(&app, key).await;

        crate::manager::lock(&shared).persist_at_for_test(
            &root,
            &workspace,
            Some(baude_core::persist::AtomicFailure::DirectorySync),
        );
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let executed =
            assert_executed(&app, &previewed, "a save whose replacement committed").await;
        let announced = expect_exactly_one(&mut events, &executed, "a degraded commit").await;
        assert_eq!(
            announced["persistence"]["outcome"], "saved_degraded",
            "{announced}"
        );
        assert!(
            announced["persistence"]["detail"]
                .as_str()
                .is_some_and(|detail| !detail.is_empty()),
            "{announced}"
        );

        removal_teardown(&shared, &root);
    }

    #[tokio::test]
    async fn events_silent_on_404_and_pre_kill_503() {
        let fixture = removal_fixture_two_checkouts("events-refusals").await;
        let app = &fixture.app;
        let main_row = rows_checkout_for_session(&rows_body(app).await, fixture.main_id);
        let repository: baude_core::repository::RepositoryKey =
            serde_json::from_value(main_row["repository_key"].clone()).unwrap();
        let mut events = open_events(app).await;
        let within = Duration::from_millis(500);

        // 503: another mutation holds the repository.
        let previewed = preview_report(app, fixture.worktree_key).await;
        let reservation =
            crate::manager::lock(&fixture.shared).reserve_repository_for_test(repository);
        assert_refused(
            removal_response(app, &previewed).await,
            StatusCode::SERVICE_UNAVAILABLE,
            "a repository another mutation holds",
        )
        .await;
        expect_silence(&mut events, within, "after the busy 503").await;

        drop(reservation);
        let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
        let executed = assert_executed(app, &previewed, "the same body once free").await;
        expect_exactly_one(&mut events, &executed, "the same body once free").await;

        // 404: the executed report sent again names a row that is gone.
        assert_refused(
            removal_response(app, &previewed).await,
            StatusCode::NOT_FOUND,
            "an executed report sent again",
        )
        .await;
        expect_silence(&mut events, within, "after the 404").await;

        // 503: the daemon does not hold the second row's runtime handle.
        crate::manager::lock(&fixture.shared).forget_runtime_handle_for_test(fixture.main_key);
        let handleless = preview_report(app, fixture.main_key).await;
        assert_refused(
            removal_response(app, &handleless).await,
            StatusCode::SERVICE_UNAVAILABLE,
            "a row whose runtime handle the daemon does not hold",
        )
        .await;
        expect_silence(&mut events, within, "after the missing-handle 503").await;

        removal_teardown(&fixture.shared, &fixture.root);
    }

    /// A report no real removal produces, numbered so a reader can tell which
    /// of a flood it is holding.
    fn synthetic_report(number: u64) -> baude_core::removal::RemovalReport {
        serde_json::from_value(serde_json::json!({
            "target": { "checkout": number },
            "planned": false,
            "rows_removed": [{ "checkout": number }],
            "runtimes_killed": [],
            "paths_deleted": [],
            "paths_kept": [],
            "already_removed": [],
            "readers_parked": [],
            "persistence": { "outcome": "saved" },
            "cleared": [],
            "clearing_failures": [],
        }))
        .unwrap()
    }

    /// A subscriber that falls behind keeps its stream. The flood goes
    /// through the real sender while nothing reads the response body, so the
    /// receiver the handler owns overflows and the handler's own loop has to
    /// carry on past the lag.
    #[tokio::test]
    async fn events_route_survives_lag() {
        use crate::manager::{DaemonEvent, EVENTS_CAPACITY};

        const FLOOD: u64 = 80;
        assert!(FLOOD > EVENTS_CAPACITY as u64, "the flood must overflow");

        let (root, _fixture, _workspace, shared, app, _id, key) =
            removal_fixture("events-lag").await;
        let mut events = open_events(&app).await;

        for number in 0..FLOOD {
            crate::manager::lock(&shared)
                .publish_for_test(DaemonEvent::RowsRemoved(synthetic_report(number)));
        }
        let previewed = preview_report(&app, key).await;
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let executed = assert_executed(&app, &previewed, "a removal after the flood").await;

        // `next_sse_frame` panics if the body ends, so reaching the real
        // removal's message is also the proof the stream stayed open.
        let mut numbers: Vec<u64> = Vec::new();
        loop {
            let frame = next_sse_frame(&mut events, Duration::from_secs(5))
                .await
                .unwrap_or_else(|| {
                    panic!(
                        "21-04 lag pin: the stream went quiet after {} flood messages, before \
                         the real removal arrived",
                        numbers.len()
                    )
                });
            assert_eq!(frame.event, "rows_removed", "{frame:?}");
            let report: serde_json::Value = serde_json::from_str(&frame.data).unwrap();
            if report == executed {
                break;
            }
            let number = report["rows_removed"][0]["checkout"]
                .as_u64()
                .unwrap_or_else(|| panic!("not a flood message: {report}"));
            if numbers.is_empty() {
                assert_ne!(
                    number, 0,
                    "21-04 lag pin: the first message read is the oldest of {FLOOD}, so nothing \
                     was skipped"
                );
            }
            numbers.push(number);
        }
        assert!(
            numbers.windows(2).all(|pair| pair[0] < pair[1]),
            "flood messages arrived out of order: {numbers:?}"
        );
        assert!(
            (numbers.len() as u64) < FLOOD,
            "every flood message arrived, so the subscriber never lagged: {numbers:?}"
        );
        assert_eq!(
            numbers.last().copied(),
            Some(FLOOD - 1),
            "the newest flood message is retained: {numbers:?}"
        );
        expect_silence(
            &mut events,
            Duration::from_millis(300),
            "after the real removal",
        )
        .await;

        removal_teardown(&shared, &root);
    }

    /// How long one whole request over a real socket may take. A removal
    /// kills a runtime and waits for it inside the handler, so this sits far
    /// above any healthy exchange and only bounds a hang.
    const SOCKET_REQUEST_WAIT: Duration = Duration::from_secs(30);

    /// Write all of `bytes` to `stream`. Readiness plus `try_write` is what
    /// tokio's `net` feature gives; `bauded` does not enable `io-util`.
    async fn socket_write_all(stream: &tokio::net::TcpStream, bytes: &[u8]) {
        let mut sent = 0;
        while sent < bytes.len() {
            stream
                .writable()
                .await
                .expect("the socket becomes writable");
            match stream.try_write(&bytes[sent..]) {
                Ok(count) => sent += count,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => panic!("socket write failed: {error}"),
            }
        }
    }

    /// One read off `stream`, appended to `into`. Returns the byte count,
    /// which is 0 once the peer has closed. Unbounded on its own: every
    /// caller wraps it in a timeout.
    async fn socket_read_some(stream: &tokio::net::TcpStream, into: &mut Vec<u8>) -> usize {
        let mut chunk = [0u8; 4096];
        loop {
            stream
                .readable()
                .await
                .expect("the socket becomes readable");
            match stream.try_read(&mut chunk) {
                Ok(count) => {
                    into.extend_from_slice(&chunk[..count]);
                    return count;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => panic!("socket read failed: {error}"),
            }
        }
    }

    /// The status line and header block of an HTTP/1.1 response.
    struct HttpHead {
        status: StatusCode,
        /// Names lowercased, values trimmed.
        headers: Vec<(String, String)>,
    }

    impl HttpHead {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        }

        fn is_chunked(&self) -> bool {
            self.header("transfer-encoding")
                .is_some_and(|value| value.eq_ignore_ascii_case("chunked"))
        }
    }

    /// Take the header block off the front of `raw`, or `None` while the
    /// blank line that ends it has not arrived. What follows the block stays
    /// in `raw`.
    fn take_http_head(raw: &mut Vec<u8>) -> Option<HttpHead> {
        let end = raw.windows(4).position(|window| window == b"\r\n\r\n")?;
        let block: Vec<u8> = raw.drain(..end + 4).collect();
        let block = String::from_utf8(block).expect("an HTTP header block is UTF-8");
        let mut lines = block.split("\r\n");
        let status_line = lines.next().unwrap();
        let mut parts = status_line.splitn(3, ' ');
        assert_eq!(parts.next(), Some("HTTP/1.1"), "{status_line:?}");
        let status = parts
            .next()
            .and_then(|code| code.parse::<u16>().ok())
            .and_then(|code| StatusCode::from_u16(code).ok())
            .unwrap_or_else(|| panic!("not an HTTP status line: {status_line:?}"));
        let headers = lines
            .filter(|line| !line.is_empty())
            .map(|line| {
                let (name, value) = line
                    .split_once(':')
                    .unwrap_or_else(|| panic!("not an HTTP header line: {line:?}"));
                (name.trim().to_ascii_lowercase(), value.trim().to_string())
            })
            .collect();
        Some(HttpHead { status, headers })
    }

    /// Move the payload of every complete chunk at the front of `raw` to
    /// `out`, decoding `Transfer-Encoding: chunked`. A chunk that has only
    /// partly arrived stays in `raw`. Returns true once the zero-size chunk
    /// that ends the body has been read.
    fn drain_chunks(raw: &mut Vec<u8>, out: &mut Vec<u8>) -> bool {
        loop {
            let Some(line_end) = raw.windows(2).position(|pair| pair == b"\r\n") else {
                return false;
            };
            let size_line = String::from_utf8_lossy(&raw[..line_end]).into_owned();
            let size = usize::from_str_radix(size_line.split(';').next().unwrap().trim(), 16)
                .unwrap_or_else(|_| panic!("not a chunk-size line: {size_line:?}"));
            if size == 0 {
                return true;
            }
            let start = line_end + 2;
            let end = start + size;
            if raw.len() < end + 2 {
                return false;
            }
            out.extend_from_slice(&raw[start..end]);
            raw.drain(..end + 2);
        }
    }

    /// One HTTP/1.1 request to `addr` over a fresh connection, sent with
    /// `Connection: close` and read to the end of the stream. Returns the
    /// status and the body, decoded from a `Content-Length` or a chunked
    /// response. A body that is not JSON, which is what the removal routes
    /// answer outside 200 and 409, comes back as a JSON string so a failed
    /// status assertion can still print it.
    async fn socket_request(
        addr: std::net::SocketAddr,
        method: &str,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> (StatusCode, serde_json::Value) {
        let payload = body.map(|json| json.to_string()).unwrap_or_default();
        let mut request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nAccept: application/json\r\n\
             Connection: close\r\n"
        );
        if body.is_some() {
            request.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                payload.len()
            ));
        }
        request.push_str("\r\n");
        request.push_str(&payload);

        let mut raw: Vec<u8> = Vec::new();
        let exchange = tokio::time::timeout(SOCKET_REQUEST_WAIT, async {
            let stream = tokio::net::TcpStream::connect(addr)
                .await
                .expect("connect to the test listener");
            socket_write_all(&stream, request.as_bytes()).await;
            while socket_read_some(&stream, &mut raw).await > 0 {}
        })
        .await;
        assert!(
            exchange.is_ok(),
            "{method} {path} over the socket did not finish within {SOCKET_REQUEST_WAIT:?}; \
             received so far: {:?}",
            String::from_utf8_lossy(&raw)
        );

        let head = take_http_head(&mut raw).unwrap_or_else(|| {
            panic!(
                "{method} {path}: the stream ended without a complete header block: {:?}",
                String::from_utf8_lossy(&raw)
            )
        });
        let bytes = if head.is_chunked() {
            let mut decoded = Vec::new();
            assert!(
                drain_chunks(&mut raw, &mut decoded),
                "{method} {path}: the chunked body ended without its last chunk: {:?}",
                String::from_utf8_lossy(&raw)
            );
            decoded
        } else {
            if let Some(length) = head.header("content-length") {
                assert_eq!(
                    raw.len(),
                    length.parse::<usize>().unwrap(),
                    "{method} {path}: the body is not the announced length"
                );
            }
            raw
        };
        let body = serde_json::from_slice(&bytes).unwrap_or_else(|_| {
            serde_json::Value::String(String::from_utf8_lossy(&bytes).into_owned())
        });
        (head.status, body)
    }

    /// A `GET /events` subscription held open on a real socket.
    struct SocketEvents {
        stream: tokio::net::TcpStream,
        chunked: bool,
        /// Bytes off the socket the transfer decoding has not consumed.
        raw: Vec<u8>,
        /// Decoded SSE bytes no message has consumed yet.
        pending: Vec<u8>,
        /// Every body byte the socket delivered, kept for failure messages.
        delivered: Vec<u8>,
    }

    /// `GET /events` written by hand over a fresh connection to `addr`,
    /// pinned to 200 and an SSE content type. The subscription exists once
    /// this returns: the handler takes its receiver before it builds the
    /// stream, and the header block is only written after the handler ran.
    async fn open_socket_events(addr: std::net::SocketAddr) -> SocketEvents {
        let stream =
            tokio::time::timeout(SOCKET_REQUEST_WAIT, tokio::net::TcpStream::connect(addr))
                .await
                .expect("connecting the subscriber timed out")
                .expect("connect to the test listener");
        let request =
            format!("GET /events HTTP/1.1\r\nHost: {addr}\r\nAccept: text/event-stream\r\n\r\n");
        let mut raw: Vec<u8> = Vec::new();
        let head = tokio::time::timeout(SOCKET_REQUEST_WAIT, async {
            socket_write_all(&stream, request.as_bytes()).await;
            loop {
                if let Some(head) = take_http_head(&mut raw) {
                    return Some(head);
                }
                if socket_read_some(&stream, &mut raw).await == 0 {
                    return None;
                }
            }
        })
        .await;
        let head = match head {
            Ok(Some(head)) => head,
            Ok(None) => panic!(
                "GET /events: the server closed before a header block: {:?}",
                String::from_utf8_lossy(&raw)
            ),
            Err(_) => panic!(
                "GET /events: no header block within {SOCKET_REQUEST_WAIT:?}: {:?}",
                String::from_utf8_lossy(&raw)
            ),
        };
        assert_eq!(
            head.status,
            StatusCode::OK,
            "GET /events over a socket must open a stream"
        );
        let content_type = head.header("content-type").unwrap_or_default();
        assert!(
            content_type.starts_with("text/event-stream"),
            "GET /events over a socket: content-type is {content_type:?}"
        );
        SocketEvents {
            chunked: head.is_chunked(),
            delivered: raw.clone(),
            stream,
            raw,
            pending: Vec::new(),
        }
    }

    /// The next SSE message the socket delivers, or `None` when `deadline`
    /// passes without a complete one. Transfer chunking is decoded first, so
    /// a message split across chunks or reads is still one message, and a
    /// message made only of comment lines, a keep-alive, is skipped.
    ///
    /// Panics when the server ends the stream: the daemon ends it only at
    /// shutdown, so an end inside a test is the route dropping its subscriber.
    async fn next_socket_frame(
        events: &mut SocketEvents,
        deadline: tokio::time::Instant,
    ) -> Option<SseFrame> {
        loop {
            let ended = if events.chunked {
                drain_chunks(&mut events.raw, &mut events.pending)
            } else {
                events.pending.append(&mut events.raw);
                false
            };
            while let Some(end) = events
                .pending
                .windows(2)
                .position(|pair| pair == b"\n\n")
                .map(|start| start + 2)
            {
                let raw: Vec<u8> = events.pending.drain(..end).collect();
                let raw = String::from_utf8(raw).expect("an SSE message is UTF-8");
                let mut event = String::new();
                let mut data: Vec<&str> = Vec::new();
                for line in raw.lines() {
                    if let Some(value) = line.strip_prefix("event:") {
                        event = value.strip_prefix(' ').unwrap_or(value).to_string();
                    } else if let Some(value) = line.strip_prefix("data:") {
                        data.push(value.strip_prefix(' ').unwrap_or(value));
                    }
                }
                if event.is_empty() && data.is_empty() {
                    continue;
                }
                let data = data.join("\n");
                return Some(SseFrame { event, data, raw });
            }
            assert!(
                !ended,
                "the events stream ended its chunked body; the socket delivered {:?}",
                String::from_utf8_lossy(&events.delivered)
            );
            let before = events.raw.len();
            let read = tokio::time::timeout_at(
                deadline,
                socket_read_some(&events.stream, &mut events.raw),
            )
            .await;
            match read {
                Err(_) => return None,
                Ok(0) => panic!(
                    "the server closed the events socket; it delivered {:?}",
                    String::from_utf8_lossy(&events.delivered)
                ),
                Ok(_) => events.delivered.extend_from_slice(&events.raw[before..]),
            }
        }
    }

    /// REL-01, gap G5: every `events_` test above drives the router in
    /// process. Here the router is served on a loopback socket and both the
    /// subscriber and the removal are hand-written HTTP/1.1 on that address,
    /// so what is asserted is what a client's socket delivers. Not a browser
    /// run and not a stand-in for one.
    #[tokio::test]
    async fn rel01_events_rows_removed_reach_a_real_http_subscriber() {
        // First statement, so the fixture's redirect drops last: the spawned
        // `axum::serve` task and the runtime it removes run on this same
        // current-thread runtime and resolve baude paths through it.
        let (root, fixture, workspace, shared, app, id, key) =
            removal_fixture("rel01-http-events").await;
        let repo = fixture.path().canonicalize().unwrap();
        let row = serde_json::json!({ "checkout": key });
        let state_file = removal_state_file(&root, &workspace);

        // Loopback only, on a port the kernel picks. `app` moves into the
        // server, so no request below can reach the router any other way.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        assert!(addr.ip().is_loopback(), "{addr}");
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let mut events = open_socket_events(addr).await;

        // Before: the row is listed, its runtime is live, its state is saved.
        let (status, rows) = socket_request(addr, "GET", "/rows", None).await;
        assert_eq!(status, StatusCode::OK, "GET /rows: {rows}");
        assert!(rows_lists(&rows, &row), "{rows}");
        let listed = rows_checkout_for_session(&rows, id);
        assert_eq!(listed["checkout_key"], serde_json::json!(key), "{listed}");
        assert_eq!(listed["path"], repo.to_str().unwrap(), "{listed}");
        let (status, previewed) =
            socket_request(addr, "POST", "/removals/preview", Some(&row)).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "POST /removals/preview: {previewed}"
        );
        let agent_pid = previewed_agent_pid(&previewed, key);
        assert!(
            pid_is_alive(agent_pid),
            "the fixture runtime {agent_pid} must be live before the removal"
        );
        let state_before = std::fs::read(&state_file).unwrap();

        // The removal, with the previewed report echoed verbatim.
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let (status, executed) = socket_request(addr, "POST", "/removals", Some(&previewed)).await;
        assert_eq!(status, StatusCode::OK, "POST /removals: {executed}");
        assert_eq!(executed["rows_removed"], serde_json::json!([row]));
        assert_eq!(
            executed["persistence"],
            serde_json::json!({ "outcome": "saved" })
        );

        // The subscriber's socket delivers the message.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let frame = loop {
            let frame = next_socket_frame(&mut events, deadline)
                .await
                .unwrap_or_else(|| {
                    panic!(
                        "rel01 events over a socket: no rows_removed message within 5 s of a \
                         committed removal; the socket delivered {:?}",
                        String::from_utf8_lossy(&events.delivered)
                    )
                });
            if frame.event == "rows_removed" {
                break frame;
            }
        };
        eprintln!(
            "22-02 observation: /events over a socket, chunked {}: {:?}",
            events.chunked, frame.raw
        );
        assert!(
            !frame.data.contains('\n'),
            "the report must travel on one data line: {frame:?}"
        );
        let announced: serde_json::Value = serde_json::from_str(&frame.data)
            .unwrap_or_else(|error| panic!("the data line is JSON: {error}: {frame:?}"));
        assert_eq!(
            announced, executed,
            "the message carries the JSON the removal returned"
        );
        let second = next_socket_frame(
            &mut events,
            tokio::time::Instant::now() + Duration::from_millis(300),
        )
        .await;
        assert!(
            second.is_none(),
            "one removal announced a second message: {second:?}"
        );

        // After: gone from the listing, the process table and the saved state.
        let (status, rows) = socket_request(addr, "GET", "/rows", None).await;
        assert_eq!(status, StatusCode::OK, "GET /rows: {rows}");
        assert!(!rows_lists(&rows, &row), "{rows}");
        assert!(
            wait_for_pid_gone(agent_pid),
            "the removed runtime's agent process {agent_pid} is still alive"
        );
        assert_ne!(
            std::fs::read(&state_file).unwrap(),
            state_before,
            "the removal rewrote the state file"
        );
        let mut restored = Manager::new(REMOVAL_AGENT_CMD.into(), true);
        assert_eq!(restored.restore_at(&root, &workspace), 0);
        assert!(matches!(
            restored.preview_removal(RemovalTarget::Checkout(key)),
            Err(RemovalError::UnknownTarget(_))
        ));

        drop(events);
        server.abort();
        assert!(
            server.await.unwrap_err().is_cancelled(),
            "the server task ran until it was aborted"
        );
        removal_teardown(&shared, &root);
    }

    /// The file `baude_core::marker` writes into a managed repository
    /// directory. The name is private there, so it is spelled out here the
    /// way the core removal tests spell it.
    const REPOSITORY_MARKER_FILE: &str = ".baude-marker.json";

    /// Every file or directory named like the ownership marker anywhere
    /// under `root`, found by walking the tree. Symlinks are not followed.
    fn marker_files_under(root: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            let entries = std::fs::read_dir(&dir)
                .unwrap_or_else(|error| panic!("read {}: {error}", dir.display()));
            for entry in entries {
                let entry = entry.unwrap();
                let path = entry.path();
                if entry.file_name() == REPOSITORY_MARKER_FILE {
                    found.push(path.clone());
                }
                if entry.file_type().unwrap().is_dir() {
                    pending.push(path);
                }
            }
        }
        found
    }

    /// The workspace-agnostic bindings file under `config`, read off disk
    /// with `serde_json` rather than through core's own loader, so a file
    /// core would quietly treat as empty fails here instead. `None` when the
    /// file does not exist.
    fn bindings_on_disk(
        config: &Path,
    ) -> Option<baude_core::folder_workspace::FolderWorkspaceFile> {
        let path = config.join(baude_core::folder_workspace::FILE_NAME);
        match std::fs::read(&path) {
            Ok(bytes) => Some(
                serde_json::from_slice(&bytes)
                    .unwrap_or_else(|error| panic!("{} is not JSON: {error}", path.display())),
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => panic!("read {}: {error}", path.display()),
        }
    }

    /// The local branch names git lists in `repo`.
    fn local_branches(repo: &Path) -> Vec<String> {
        git_read(
            repo,
            &["for-each-ref", "--format=%(refname:short)", "refs/heads/"],
        )
        .expect("git lists the local branches")
        .lines()
        .map(str::to_string)
        .collect()
    }

    /// REL-01, gap G6: a repository parent removed through the daemon on a
    /// true `git clone`, with both children live. The end state is read from
    /// the fixture, the process table or git, and each gone assertion has a
    /// present-before twin.
    ///
    /// The daemon never writes an ownership marker: it allocates the
    /// repository directory itself, and only the TUI path goes through
    /// `lifecycle::ensure_repository`. So the marker is pinned absent, on
    /// disk before and after and in the report's `cleared` list, which is the
    /// one thing read from the report. Suppression is pinned by
    /// `suppression_parent_removal_drops_the_child_entry` and is not repeated.
    #[tokio::test]
    async fn rel01_cloned_parent_removal_clears_binding_and_repository_dir_on_disk() {
        let root = removal_root("rel01-cloned-parent");
        // Bound before the daemon and held to the end: this owner carries the
        // redirect every handler resolves its paths through.
        let (upstream, clone) = cloned_repo(&root);
        let (_workspace, shared, app) = removal_daemon(&root);
        let contained_root = root.canonicalize().unwrap();
        // The fixture is a clone: git recorded where it came from and which
        // branch the remote serves, which a `git init` repository lacks.
        assert_eq!(
            git_read(&clone, &["remote", "get-url", "origin"])
                .map(|url| PathBuf::from(url).canonicalize().unwrap()),
            Some(upstream.path().canonicalize().unwrap())
        );
        assert_eq!(
            git_read(&clone, &["symbolic-ref", "-q", "refs/remotes/origin/HEAD"]).as_deref(),
            Some("refs/remotes/origin/main")
        );

        let (main_id, main_key, _) = admit_removal_session(&shared, &app, &clone, None).await;
        let (worktree_id, worktree_key, worktree_info) =
            admit_removal_session(&shared, &app, &clone, Some("topic")).await;
        assert_ne!(main_key, worktree_key);
        let worktree_path = PathBuf::from(worktree_info["cwd"].as_str().unwrap())
            .canonicalize()
            .unwrap();
        assert_ne!(worktree_path, clone);

        // T-22-03: the binding is seeded under the redirected config dir, and
        // that directory sits inside this fixture's root. A neighbour bound
        // to the same workspace keeps the file on disk after the removal.
        let config = baude_core::persist::config_dir();
        assert!(
            config.starts_with(&root) || config.starts_with(&contained_root),
            "the config dir {} resolved outside the fixture root {}",
            config.display(),
            root.display()
        );
        let neighbour = root.join("neighbour");
        std::fs::create_dir_all(&neighbour).unwrap();
        baude_core::folder_workspace::record(Some(&config), &clone, "claude", 10);
        baude_core::folder_workspace::record(Some(&config), &neighbour, "claude", 20);
        let clone_binding = baude_core::breadcrumbs::folder_key(&clone);
        let neighbour_binding = baude_core::breadcrumbs::folder_key(&neighbour);
        assert_ne!(clone_binding, neighbour_binding);

        // Before: both runtimes live.
        let mut agent_pids: Vec<u64> = Vec::new();
        for key in [main_key, worktree_key] {
            let report = preview_report(&app, key).await;
            let agent_pid = previewed_agent_pid(&report, key);
            assert!(
                pid_is_alive(agent_pid),
                "runtime {agent_pid} must be live before the removal"
            );
            agent_pids.push(agent_pid);
        }
        assert_ne!(agent_pids[0], agent_pids[1]);
        // Before: the managed worktree and its branch.
        assert!(worktree_path.is_dir(), "{}", worktree_path.display());
        let worktree_branch = git_read(&worktree_path, &["symbolic-ref", "--short", "-q", "HEAD"])
            .expect("the managed worktree sits on a branch");
        assert_eq!(worktree_branch, "topic");
        assert!(
            local_branches(&clone).contains(&worktree_branch),
            "{:?}",
            local_branches(&clone)
        );
        // Before: the binding entry in the file on disk.
        let bindings_before = bindings_on_disk(&config).expect("the seeded bindings file exists");
        assert!(
            bindings_before.folders.contains_key(&clone_binding),
            "{bindings_before:?}"
        );
        let neighbour_before = bindings_before.folders[&neighbour_binding].clone();
        // Before: the repository directory, which the daemon allocates as
        // the managed worktree's parent, inside the fixture root.
        let repository_dir = worktree_path.parent().unwrap().to_path_buf();
        assert!(
            repository_dir != contained_root && repository_dir.starts_with(&contained_root),
            "{}",
            repository_dir.display()
        );
        assert!(repository_dir.is_dir(), "{}", repository_dir.display());
        // Before: no ownership marker anywhere in the fixture. If one shows
        // up the daemon has started writing it, and this test owes it a
        // present-before and a gone-after read instead.
        let markers_before = marker_files_under(&contained_root);
        assert!(
            markers_before.is_empty(),
            "the daemon wrote an ownership marker: {markers_before:?}"
        );
        // Before: one repository parent with both checkouts under it.
        let rows = rows_body(&app).await;
        let repositories = rows["repositories"].as_array().unwrap();
        assert_eq!(repositories.len(), 1, "{rows}");
        let main_row = rows_checkout_for_session(&rows, main_id);
        let worktree_row = rows_checkout_for_session(&rows, worktree_id);
        assert_eq!(main_row["path"], clone.to_str().unwrap(), "{main_row}");
        // Phase 24: admission runs the default-row transition, so the main
        // checkout on the default branch is the repository's default row.
        assert_eq!(main_row["role"], "primary_default", "{main_row}");
        assert_eq!(worktree_row["managed_by_baude"], true, "{worktree_row}");
        let target = serde_json::json!({ "repository": repositories[0]["repository_key"] });
        assert_eq!(main_row["repository_key"], target["repository"]);
        assert_eq!(worktree_row["repository_key"], target["repository"]);

        let preview = preview_target(&app, &target).await;
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let (status, body) = removal_call(&app, "/removals", &preview).await;
        assert_eq!(status, StatusCode::OK, "POST /removals {target}: {body}");

        // After, per kind: every child group extinct.
        for agent_pid in agent_pids {
            assert!(
                wait_for_pid_gone(agent_pid),
                "agent {agent_pid} outlived the repository removal"
            );
        }
        // The managed directory gone; the clone, its git dir, its tracked
        // file and the worktree's branch kept.
        assert!(
            !worktree_path.exists(),
            "the managed worktree {} survived",
            worktree_path.display()
        );
        assert!(
            clone.is_dir(),
            "the clone directory {} must be kept",
            clone.display()
        );
        assert!(clone.join("file").is_file());
        assert!(git_read(&clone, &["rev-parse", "--git-dir"]).is_some());
        assert!(
            local_branches(&clone).contains(&worktree_branch),
            "branch {worktree_branch} must survive: {:?}",
            local_branches(&clone)
        );
        // The repository binding cleared from the file on disk, and only it.
        let bindings_after =
            bindings_on_disk(&config).expect("the neighbour's entry keeps the file on disk");
        assert!(
            !bindings_after.folders.contains_key(&clone_binding),
            "the removed repository's binding is still on disk: {bindings_after:?}"
        );
        assert_eq!(
            bindings_after.folders.get(&neighbour_binding),
            Some(&neighbour_before),
            "a neighbour bound to the same workspace keeps its entry unchanged"
        );
        // The repository directory cleared, with still no marker anywhere and
        // none claimed as cleared by the report.
        assert!(!repository_dir.exists(), "{}", repository_dir.display());
        let markers_after = marker_files_under(&contained_root);
        assert!(
            markers_after.is_empty(),
            "an ownership marker appeared during the removal: {markers_after:?}"
        );
        let executed: serde_json::Value = serde_json::from_str(&body).unwrap();
        let mut cleared_kinds: Vec<&str> = executed["cleared"]
            .as_array()
            .unwrap_or_else(|| panic!("the report lists what it cleared: {body}"))
            .iter()
            .map(|entry| {
                entry["kind"]
                    .as_str()
                    .unwrap_or_else(|| panic!("a cleared entry names its kind: {entry}"))
            })
            .collect();
        cleared_kinds.sort_unstable();
        assert_eq!(
            cleared_kinds,
            ["binding", "repository_dir"],
            "the report clears the binding and the directory and claims no marker: {body}"
        );
        // No repository parent left in the listing.
        let after_rows = rows_body(&app).await;
        assert_eq!(
            after_rows["repositories"],
            serde_json::json!([]),
            "{after_rows}"
        );

        removal_teardown(&shared, &root);
    }

    /// Characterization: `/stream` had no test for its unknown-session guard.
    #[tokio::test]
    async fn stream_guards_unknown_session() {
        let (_scope, app) = app();
        let response = app.oneshot(get("/sessions/999999/stream")).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    /// The standalone key of the one `/rows` standalone entry, typed.
    fn standalone_key_typed(entry: &serde_json::Value) -> baude_core::repository::StandaloneKey {
        serde_json::from_value(entry["standalone_key"].clone())
            .unwrap_or_else(|error| panic!("standalone_key does not parse: {error}: {entry}"))
    }

    /// 22.1-09, T-22.1-29. A folder row a removal holds refuses a second
    /// removal with 503 and touches nothing; once the hold drops, a fresh
    /// preview executes.
    #[tokio::test]
    async fn busy_standalone_removal_is_503_while_reserved() {
        let (root, _owner, folder, workspace, shared, app) = folder_fixture("busy-folder-removal");
        let state_path = removal_state_file(&root, &workspace);
        let id = opened_folder_id(&app, &folder).await;
        let entry = only_standalone_row(&app).await;
        let key = standalone_key_typed(&entry);
        let row = serde_json::json!({ "standalone": standalone_key_of(&entry) });
        let preview = preview_target(&app, &row).await;
        let agent_pid = only_runtime_pid(&preview);
        assert!(pid_is_alive(agent_pid));
        let before = world_snapshot(&app, &state_path).await;

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let hold = crate::manager::lock(&shared).reserve_standalone_for_test(key);
        let (status, body) = removal_call(&app, "/removals", &preview).await;
        assert_eq!(
            status,
            StatusCode::SERVICE_UNAVAILABLE,
            "22.1-09 folder busy pin: a removal of a reserved folder row answered {status} \
             with body {body}"
        );
        assert_eq!(body, format!("folder busy: {}", folder.display()));
        assert!(pid_is_alive(agent_pid), "a busy refusal stopped the agent");
        assert_eq!(session_ids(&app).await, vec![id]);
        assert_world_unchanged(&app, &state_path, &before, "after the folder busy 503").await;
        assert_folder_untouched(&folder);

        drop(hold);
        let fresh = preview_target(&app, &row).await;
        assert_executed(&app, &fresh, "a fresh preview once the folder is free").await;
        assert!(wait_for_pid_gone(agent_pid));
        assert_eq!(rows_body(&app).await["standalone"], serde_json::json!([]));
        assert_folder_untouched(&folder);

        removal_teardown(&shared, &root);
    }

    /// 22.1-09, T-22.1-31. A plain `POST /sessions` on a reserved folder row
    /// answers 503 and spawns nothing, for a live row and for a closed one;
    /// once the hold drops the same request opens the folder.
    #[tokio::test]
    async fn busy_standalone_plain_admission_is_503_and_spawns_nothing() {
        let (root, _owner, folder, workspace, shared, app) = folder_fixture("busy-folder-admit");
        let state_path = removal_state_file(&root, &workspace);
        let folder_text = folder.to_str().unwrap();
        let busy_body = format!("folder busy: {}", folder.display());
        let id = opened_folder_id(&app, &folder).await;
        let entry = only_standalone_row(&app).await;
        let key = standalone_key_typed(&entry);
        let row = serde_json::json!({ "standalone": standalone_key_of(&entry) });
        let agent_pid = only_runtime_pid(&preview_target(&app, &row).await);
        assert!(pid_is_alive(agent_pid));

        // Live row.
        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let hold = crate::manager::lock(&shared).reserve_standalone_for_test(key);
        let before = world_snapshot(&app, &state_path).await;
        let (status, body) = open_folder(&app, folder_text, None).await;
        assert_eq!(
            status,
            StatusCode::SERVICE_UNAVAILABLE,
            "22.1-09 folder busy pin: POST /sessions on a reserved live folder row answered \
             {status} with body {body}"
        );
        assert_eq!(body, busy_body);
        assert_eq!(session_ids(&app).await, vec![id]);
        assert_eq!(
            only_runtime_pid(&preview_target(&app, &row).await),
            agent_pid,
            "the recorded runtime changed under a busy refusal"
        );
        assert!(pid_is_alive(agent_pid));
        assert_world_unchanged(&app, &state_path, &before, "after the live-row 503").await;
        drop(hold);

        // Closed row: the close itself runs with no hold.
        let (status, body) = delete_session_status(&app, id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        assert!(wait_for_pid_gone(agent_pid));
        let closed = only_standalone_row(&app).await;
        assert_eq!(closed["session_id"], serde_json::Value::Null, "{closed}");
        let hold = crate::manager::lock(&shared).reserve_standalone_for_test(key);
        let before = world_snapshot(&app, &state_path).await;
        let (status, body) = open_folder(&app, folder_text, None).await;
        assert_eq!(
            status,
            StatusCode::SERVICE_UNAVAILABLE,
            "22.1-09 folder busy pin: POST /sessions on a reserved closed folder row answered \
             {status} with body {body}"
        );
        assert_eq!(body, busy_body);
        assert_eq!(session_ids(&app).await, Vec::<u64>::new());
        assert_world_unchanged(&app, &state_path, &before, "after the closed-row 503").await;
        drop(hold);

        // Free again: the same request reopens the row under its key.
        let (status, body) = open_folder(&app, folder_text, None).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let reopened = only_standalone_row(&app).await;
        assert_eq!(standalone_key_typed(&reopened), key, "{reopened}");
        assert_eq!(session_ids(&app).await.len(), 1);
        assert_folder_untouched(&folder);

        removal_teardown(&shared, &root);
    }

    /// The repository key `/rows` serves for the checkout session `id` runs in.
    async fn repository_key_of_session(
        app: &Router,
        id: u64,
    ) -> baude_core::repository::RepositoryKey {
        let row = rows_checkout_for_session(&rows_body(app).await, id);
        serde_json::from_value(row["repository_key"].clone())
            .unwrap_or_else(|error| panic!("repository_key does not parse: {error}: {row}"))
    }

    /// 22.1-09, T-22.1-30. A plain `POST /sessions` into a repository a
    /// removal holds answers 503 and stores nothing, whether the path is its
    /// main checkout, a linked worktree the user made or a subfolder, in a
    /// `git init` repository and in a cloned one.
    #[tokio::test]
    async fn busy_repository_plain_admission_is_503_and_stores_nothing() {
        let (root, fixture, workspace, shared, app, id, _key) =
            removal_fixture("busy-repo-admit").await;
        let state_path = removal_state_file(&root, &workspace);
        let repo = fixture.path().canonicalize().unwrap();
        let by_hand = root.canonicalize().unwrap().join("by-hand");
        add_by_hand_worktree(&repo, &by_hand, "by-hand");
        let subfolder = repo.join("docs");
        std::fs::create_dir_all(&subfolder).unwrap();
        std::fs::write(subfolder.join("notes.md"), b"draft\n").unwrap();
        let (_upstream, clone) = cloned_repo(&root);
        let clone_id = opened_folder_id(&app, &clone).await;
        let clone_subfolder = clone.join("src");
        std::fs::create_dir_all(&clone_subfolder).unwrap();
        let repository = repository_key_of_session(&app, id).await;
        let clone_repository = repository_key_of_session(&app, clone_id).await;
        assert_ne!(repository, clone_repository);

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let hold = crate::manager::lock(&shared).reserve_repository_for_test(repository);
        let clone_hold =
            crate::manager::lock(&shared).reserve_repository_for_test(clone_repository);
        let before = world_snapshot(&app, &state_path).await;
        let busy = format!("repository busy: {}", repo.display());
        let clone_busy = format!("repository busy: {}", clone.display());
        for (path, expected, shape) in [
            (&repo, &busy, "main checkout"),
            (&by_hand, &busy, "linked worktree made by hand"),
            (&subfolder, &busy, "subfolder of the main checkout"),
            (
                &clone_subfolder,
                &clone_busy,
                "subfolder of a cloned checkout",
            ),
        ] {
            let (status, body) = open_folder(&app, path.to_str().unwrap(), None).await;
            assert_eq!(
                status,
                StatusCode::SERVICE_UNAVAILABLE,
                "22.1-09 repository busy pin: POST /sessions on the {shape} {} of a reserved \
                 repository answered {status} with body {body}",
                path.display()
            );
            assert_eq!(&body, expected, "{shape}");
            assert_world_unchanged(&app, &state_path, &before, shape).await;
        }

        drop(clone_hold);
        drop(hold);
        let (status, body) = open_folder(&app, by_hand.to_str().unwrap(), None).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(
            checkout_entries_at(&rows_body(&app).await, &by_hand).len(),
            1
        );

        removal_teardown(&shared, &root);
    }

    /// 22.1-09, Pitfall 6. Worktree creation on a reserved repository is a
    /// typed 503 with the same body, not a 400, and makes no branch; once the
    /// hold drops the same request creates the worktree, so the worktree path
    /// still takes exactly one reservation of its repository.
    #[tokio::test]
    async fn busy_repository_worktree_create_is_503() {
        let (root, fixture, workspace, shared, app, id, _key) =
            removal_fixture("busy-repo-worktree").await;
        push_to_bare_origin(&root, fixture.path());
        let state_path = removal_state_file(&root, &workspace);
        let repo = fixture.path().canonicalize().unwrap();
        let repository = repository_key_of_session(&app, id).await;
        let create = serde_json::json!({ "repo": repo, "worktree": "topic" });

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let hold = crate::manager::lock(&shared).reserve_repository_for_test(repository);
        let before = world_snapshot(&app, &state_path).await;
        let (status, body) = removal_call(&app, "/sessions", &create).await;
        assert_eq!(
            status,
            StatusCode::SERVICE_UNAVAILABLE,
            "22.1-09 repository busy pin: worktree creation on a reserved repository answered \
             {status} with body {body}"
        );
        assert_eq!(body, format!("repository busy: {}", repo.display()));
        assert_eq!(
            git_read(
                &repo,
                &["branch", "--list", "--format=%(refname:short)", "topic"]
            )
            .as_deref(),
            Some(""),
            "a busy refusal created the branch"
        );
        assert_world_unchanged(&app, &state_path, &before, "after the worktree busy 503").await;

        drop(hold);
        let (status, body) = removal_call(&app, "/sessions", &create).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(
            git_read(
                &repo,
                &["branch", "--list", "--format=%(refname:short)", "topic"]
            )
            .as_deref(),
            Some("topic")
        );

        removal_teardown(&shared, &root);
    }

    /// 22.1-09, T-22.1-33. A reservation is keyed by the stored repository a
    /// path joins: an unrelated repository is admitted while another one is
    /// held.
    #[tokio::test]
    async fn busy_repository_leaves_an_unrelated_admission_alone() {
        let (root, _fixture, _workspace, shared, app, id, _key) =
            removal_fixture("busy-repo-unrelated").await;
        let repository = repository_key_of_session(&app, id).await;
        let unrelated = committed_repo(&root.join("b")).canonicalize().unwrap();

        let hold = crate::manager::lock(&shared).reserve_repository_for_test(repository);
        let (status, body) = open_folder(&app, unrelated.to_str().unwrap(), None).await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "22.1-09 over-blocking pin: an unrelated repository was refused while another was \
             reserved: {body}"
        );
        let rows = rows_body(&app).await;
        assert_eq!(rows["repositories"].as_array().unwrap().len(), 2, "{rows}");
        assert_eq!(checkout_entries_at(&rows, &unrelated).len(), 1, "{rows}");
        drop(hold);

        removal_teardown(&shared, &root);
    }

    /// The status and body of a bodiless `POST` to a session route.
    async fn post_route(app: &Router, path: &str) -> (StatusCode, String) {
        let res = app.clone().oneshot(post_json(path, "")).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    /// DELETE, restart, archive and unarchive of session `id`, each pinned to
    /// 503 with `expected` as its body and checked to change nothing.
    async fn assert_session_routes_busy(
        app: &Router,
        state_path: &Path,
        id: u64,
        agent_pid: u64,
        expected: &str,
    ) {
        let before = world_snapshot(app, state_path).await;
        let archived_before = body_json(
            app.clone()
                .oneshot(get(&format!("/sessions/{id}")))
                .await
                .unwrap(),
        )
        .await["archived"]
            .clone();
        for route in ["delete", "restart", "archive", "unarchive"] {
            let (status, body) = match route {
                "delete" => delete_session_status(app, id).await,
                other => post_route(app, &format!("/sessions/{id}/{other}")).await,
            };
            assert_eq!(
                status,
                StatusCode::SERVICE_UNAVAILABLE,
                "22.1-09 session route busy pin: {route} of session {id} answered {status} with \
                 body {body}"
            );
            assert_eq!(body, expected, "{route}");
            assert_eq!(
                session_ids(app).await,
                vec![id],
                "{route} dropped the session"
            );
            let listed = body_json(
                app.clone()
                    .oneshot(get(&format!("/sessions/{id}")))
                    .await
                    .unwrap(),
            )
            .await;
            assert_eq!(listed["archived"], archived_before, "{route}: {listed}");
            assert!(pid_is_alive(agent_pid), "{route} stopped the agent");
            assert_world_unchanged(app, state_path, &before, route).await;
        }
    }

    /// 22.1-09, T-22.1-32. The session routes that change a session answer
    /// 503 while its repository is reserved, and change nothing.
    #[tokio::test]
    async fn busy_session_routes_answer_503_while_the_repository_is_reserved() {
        let (root, fixture, workspace, shared, app, id, key) =
            removal_fixture("busy-routes-repo").await;
        let state_path = removal_state_file(&root, &workspace);
        let repo = fixture.path().canonicalize().unwrap();
        let repository = repository_key_of_session(&app, id).await;
        let agent_pid = previewed_agent_pid(&preview_report(&app, key).await, key);
        assert!(pid_is_alive(agent_pid));

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let hold = crate::manager::lock(&shared).reserve_repository_for_test(repository);
        assert_session_routes_busy(
            &app,
            &state_path,
            id,
            agent_pid,
            &format!("repository busy: {}", repo.display()),
        )
        .await;

        drop(hold);
        let (status, body) = post_route(&app, &format!("/sessions/{id}/archive")).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

        removal_teardown(&shared, &root);
    }

    /// 22.1-09, T-22.1-32. The same four routes for a folder session whose
    /// standalone row is reserved.
    #[tokio::test]
    async fn busy_session_routes_answer_503_while_the_folder_is_reserved() {
        let (root, _owner, folder, workspace, shared, app) = folder_fixture("busy-routes-folder");
        let state_path = removal_state_file(&root, &workspace);
        let id = opened_folder_id(&app, &folder).await;
        let entry = only_standalone_row(&app).await;
        let key = standalone_key_typed(&entry);
        let row = serde_json::json!({ "standalone": standalone_key_of(&entry) });
        let agent_pid = only_runtime_pid(&preview_target(&app, &row).await);
        assert!(pid_is_alive(agent_pid));

        let _reapers = crate::manager::lock(&shared).runtime_reapers_for_test();
        let hold = crate::manager::lock(&shared).reserve_standalone_for_test(key);
        assert_session_routes_busy(
            &app,
            &state_path,
            id,
            agent_pid,
            &format!("folder busy: {}", folder.display()),
        )
        .await;
        assert_folder_untouched(&folder);

        drop(hold);
        let (status, body) = post_route(&app, &format!("/sessions/{id}/archive")).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

        removal_teardown(&shared, &root);
    }

    /// `POST /repositories/{key}/refresh-default` (phase 23 plan 05): the
    /// daemon asks a repository's remote for its default branch and records
    /// the answer in Git, on the pushed shape `gh repo create` leaves.
    mod refresh_default {
        use super::*;

        /// One pushed repository admitted through `POST /sessions`, behind a
        /// persisting daemon. Fields drop in declaration order, so the root
        /// directory goes last, after the redirects and the manager.
        struct RefreshFixture {
            app: Router,
            shared: Shared,
            repo_path: PathBuf,
            origin: PathBuf,
            key: u64,
            _workspace: Workspace,
            _repo: FixtureRepo,
            root: FixtureRoot,
        }

        impl Drop for RefreshFixture {
            fn drop(&mut self) {
                removal_teardown(&self.shared, &self.root);
            }
        }

        /// The fixture repository pushed to a bare `origin.git` with `push -u`,
        /// which records no `refs/remotes/origin/HEAD`, then admitted.
        async fn refresh_fixture(label: &str) -> RefreshFixture {
            let (root, repo, workspace, shared, app) = removal_setup(label);
            push_to_bare_origin(&root, repo.path());
            let repo_path = repo.path().canonicalize().unwrap();
            admit_removal_session(&shared, &app, &repo_path, None).await;
            let rows = rows_body(&app).await;
            let key = rows["repositories"][0]["repository_key"]
                .as_u64()
                .unwrap_or_else(|| panic!("an admitted repository has a key: {rows}"));
            RefreshFixture {
                app,
                shared,
                origin: root.join("origin.git"),
                repo_path,
                key,
                _workspace: workspace,
                _repo: repo,
                root,
            }
        }

        /// What `refs/remotes/origin/HEAD` names, or `None` when
        /// `git symbolic-ref -q` exits non-zero because none is recorded.
        fn recorded_origin_head(repo: &Path) -> Option<String> {
            let out = Command::new("git")
                .args(["symbolic-ref", "-q", "refs/remotes/origin/HEAD"])
                .current_dir(repo)
                .output()
                .unwrap();
            out.status
                .success()
                .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        }

        fn refresh_request(key: u64) -> Request<Body> {
            Request::post(format!("/repositories/{key}/refresh-default"))
                .body(Body::empty())
                .unwrap()
        }

        /// The status and the raw body text of one refresh.
        async fn refresh(app: &Router, key: u64) -> (StatusCode, String) {
            let response = app.clone().oneshot(refresh_request(key)).await.unwrap();
            let status = response.status();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            (status, String::from_utf8_lossy(&bytes).into_owned())
        }

        #[tokio::test]
        async fn refresh_default_records_the_remote_answer() {
            let fixture = refresh_fixture("refresh-default").await;
            assert_eq!(
                recorded_origin_head(&fixture.repo_path),
                None,
                "push -u records no origin/HEAD"
            );

            let (status, body) = refresh(&fixture.app, fixture.key).await;

            assert_eq!(status, StatusCode::OK, "{body}");
            let json: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(json["remote"], "origin", "{body}");
            assert_eq!(json["branch"], "main", "{body}");
            assert_eq!(json["outcome"], "remote", "{body}");
            assert!(
                !json["message"].as_str().unwrap_or_default().is_empty(),
                "{body}"
            );
            assert_eq!(
                recorded_origin_head(&fixture.repo_path).as_deref(),
                Some("refs/remotes/origin/main")
            );
        }

        /// The 200 body as JSON, pinned to 200 first.
        fn ok_json(status: StatusCode, body: &str) -> serde_json::Value {
            assert_eq!(status, StatusCode::OK, "{body}");
            serde_json::from_str(body).unwrap()
        }

        /// Record `refs/remotes/origin/HEAD` as `origin/main`, as
        /// `git remote set-head origin main` does.
        fn record_origin_main(repo: &Path) {
            git(
                repo,
                &[
                    "symbolic-ref",
                    "refs/remotes/origin/HEAD",
                    "refs/remotes/origin/main",
                ],
            );
        }

        /// Make the bare origin name `moved` as its default, a branch the
        /// user's repository has never fetched.
        fn move_origin_default_unfetched(origin: &Path) {
            git(origin, &["branch", "moved", "main"]);
            git(origin, &["symbolic-ref", "HEAD", "refs/heads/moved"]);
        }

        #[tokio::test]
        async fn refresh_default_corrects_a_stale_recorded_head() {
            let fixture = refresh_fixture("refresh-correct").await;
            let repo = &fixture.repo_path;
            record_origin_main(repo);
            git(repo, &["switch", "-c", "release"]);
            git(repo, &["push", "-u", "origin", "release"]);
            git(repo, &["switch", "main"]);
            git(
                &fixture.origin,
                &["symbolic-ref", "HEAD", "refs/heads/release"],
            );

            let (status, body) = refresh(&fixture.app, fixture.key).await;

            let json = ok_json(status, &body);
            assert_eq!(json["outcome"], "corrected", "{body}");
            assert_eq!(json["branch"], "release", "{body}");
            assert_eq!(
                recorded_origin_head(repo).as_deref(),
                Some("refs/remotes/origin/release")
            );
        }

        #[tokio::test]
        async fn refresh_default_unknown_repository_is_not_found() {
            let fixture = refresh_fixture("refresh-unknown").await;
            let double = baude_core::testing::ssh_double(
                &fixture.root.join("ssh-double"),
                baude_core::testing::SshBehavior::Hang,
            );
            baude_core::testing::use_ssh_double(&fixture.repo_path, "origin", &double);

            let (status, body) = refresh(&fixture.app, 999_999).await;

            assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
            assert_eq!(body, "no repository 999999");
            assert!(
                baude_core::testing::SshDouble::recorded_pid(&double.pid_file).is_none(),
                "an unknown key contacts no remote"
            );
        }

        #[tokio::test]
        async fn refresh_default_unfetched_without_recorded_head_conflicts() {
            let fixture = refresh_fixture("refresh-unfetched").await;
            move_origin_default_unfetched(&fixture.origin);

            let (status, body) = refresh(&fixture.app, fixture.key).await;

            assert_eq!(status, StatusCode::CONFLICT, "{body}");
            assert!(body.contains("git fetch origin"), "{body}");
            assert_eq!(recorded_origin_head(&fixture.repo_path), None);
        }

        #[tokio::test]
        async fn refresh_default_unfetched_with_recorded_head_keeps_it() {
            let fixture = refresh_fixture("refresh-unfetched-kept").await;
            record_origin_main(&fixture.repo_path);
            move_origin_default_unfetched(&fixture.origin);

            let (status, body) = refresh(&fixture.app, fixture.key).await;

            let json = ok_json(status, &body);
            assert_eq!(json["outcome"], "remote_moved_unfetched", "{body}");
            assert_eq!(json["branch"], "main", "{body}");
            assert!(
                json["message"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("git fetch origin"),
                "{body}"
            );
            assert_eq!(
                recorded_origin_head(&fixture.repo_path).as_deref(),
                Some("refs/remotes/origin/main")
            );
        }

        #[tokio::test]
        async fn refresh_default_unreadable_repository_body_carries_no_git_output() {
            let fixture = refresh_fixture("refresh-unreadable").await;
            let repo = &fixture.repo_path;
            std::fs::rename(repo.join(".git"), fixture.root.join("aside.git")).unwrap();
            let git_says = Command::new("git")
                .args(["rev-parse", "--git-common-dir"])
                .current_dir(repo)
                .output()
                .unwrap();
            assert!(
                String::from_utf8_lossy(&git_says.stderr).contains("fatal"),
                "Git's own error names fatal, so the body check below means something"
            );

            let (status, body) = refresh(&fixture.app, fixture.key).await;

            assert_eq!(status, StatusCode::CONFLICT, "{body}");
            assert_eq!(
                body,
                format!("repository {} could not be read by Git", fixture.key)
            );
            assert!(!body.contains("fatal"), "{body}");
            assert!(!body.contains(&repo.display().to_string()), "{body}");
        }

        #[tokio::test]
        async fn refresh_default_fallback_body_carries_no_remote_stderr() {
            let fixture = refresh_fixture("refresh-fallback-stderr").await;
            let double = baude_core::testing::ssh_double(
                &fixture.root.join("ssh-double"),
                baude_core::testing::SshBehavior::FailWithStderr {
                    marker: "secret-token".into(),
                },
            );
            baude_core::testing::use_ssh_double(&fixture.repo_path, "origin", &double);

            let (status, body) = refresh(&fixture.app, fixture.key).await;

            assert!(
                baude_core::testing::SshDouble::recorded_pid(&double.pid_file).is_some(),
                "the remote was asked through the double"
            );
            assert!(!body.contains("secret-token"), "raw body: {body}");
            let json = ok_json(status, &body);
            assert_eq!(json["outcome"], "fallback", "{body}");
            assert_eq!(json["branch"], "main", "{body}");
        }

        #[test]
        fn public_refresh_refusal_never_formats_command_detail() {
            let failure = crate::api::RefreshFailure::Resolve(
                baude_core::git::DefaultBranchUnavailable::UnsupportedCommand {
                    operation: "remote HEAD symbolic-ref",
                    detail: "fatal: secret-token".into(),
                },
            );

            let (status, body) = crate::api::public_refresh_refusal(7, &failure);

            assert_eq!(status, StatusCode::CONFLICT, "{body}");
            assert!(body.contains("remote HEAD symbolic-ref"), "{body}");
            assert!(!body.contains("secret-token"), "{body}");
        }

        /// Review 23 WR-01: a failed remote HEAD write is a conflict whose
        /// body names a held lock and carries no Git stderr.
        #[test]
        fn public_refresh_refusal_names_a_held_lock_without_git_stderr() {
            let failure = crate::api::RefreshFailure::Resolve(
                baude_core::git::DefaultBranchUnavailable::RecordFailed {
                    remote: "origin".into(),
                    lock_held: true,
                    detail: "fatal: Unable to create '/srv/repo/.git/refs/remotes/origin/HEAD.lock': File exists".into(),
                },
            );

            let (status, body) = crate::api::public_refresh_refusal(7, &failure);

            assert_eq!(status, StatusCode::CONFLICT, "{body}");
            assert!(
                body.contains("refs/remotes/origin/HEAD.lock exists"),
                "{body}"
            );
            assert!(!body.contains("File exists"), "{body}");
            assert!(!body.contains("/srv/repo"), "{body}");
            assert!(!body.contains("cannot perform"), "{body}");
        }

        #[test]
        fn public_refresh_refusal_answers_a_cancelled_query_unavailable() {
            let failure = crate::api::RefreshFailure::Resolve(
                baude_core::git::DefaultBranchUnavailable::QueryCancelled,
            );

            let (status, body) = crate::api::public_refresh_refusal(7, &failure);

            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
            assert!(body.contains("nothing was recorded"), "{body}");
        }

        // ---- concurrency: a silent remote holds no lock and no reservation ----

        type RequestTask =
            tokio::task::JoinHandle<Result<axum::response::Response, std::convert::Infallible>>;

        /// Start `request` as its own task and return its handle.
        ///
        /// The spawned future is a plain `oneshot` holding no redirect guard,
        /// so it is `Send`. Redirects still reach the handler: on a
        /// current-thread runtime every task is polled on the test thread,
        /// where the test body's one fixture scope is installed, and the
        /// handler's own `capture()` carries it into `spawn_blocking`. On a
        /// multi-thread runtime a worker thread would poll the request with no
        /// redirect at all, so that flavor is refused here, loudly.
        fn spawn_request(app: &Router, request: Request<Body>) -> RequestTask {
            assert_eq!(
                tokio::runtime::Handle::current().runtime_flavor(),
                tokio::runtime::RuntimeFlavor::CurrentThread,
                "spawned requests see the test thread's redirects only on a current-thread runtime"
            );
            tokio::spawn(app.clone().oneshot(request))
        }

        /// The status and raw body of a spawned request.
        async fn finished(task: RequestTask) -> (StatusCode, String) {
            let response = task.await.unwrap().unwrap();
            let status = response.status();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            (status, String::from_utf8_lossy(&bytes).into_owned())
        }

        /// Wait, yielding to the runtime, until the ssh double has started: its
        /// pid file exists. Bounded at five seconds.
        async fn double_started(double: &baude_core::testing::SshDouble) -> i32 {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(pid) = baude_core::testing::SshDouble::recorded_pid(&double.pid_file) {
                    return pid;
                }
                assert!(
                    Instant::now() < deadline,
                    "the ssh double never started within 5 s"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }

        /// Point `repo`'s origin at a fresh ssh double under `dir`.
        fn wire_double(
            repo: &Path,
            dir: &Path,
            behavior: baude_core::testing::SshBehavior,
        ) -> baude_core::testing::SshDouble {
            let double = baude_core::testing::ssh_double(dir, behavior);
            baude_core::testing::use_ssh_double(repo, "origin", &double);
            double
        }

        /// Remove the whole repository through `POST /removals/preview` and
        /// `POST /removals`, returning the removal's status and body.
        async fn remove_repository(app: &Router, key: u64) -> (StatusCode, String) {
            let report = preview_target(app, &serde_json::json!({ "repository": key })).await;
            removal_call(app, "/removals", &report).await
        }

        #[tokio::test]
        async fn refresh_default_serves_other_requests_while_the_remote_is_silent() {
            let fixture = refresh_fixture("refresh-silent").await;
            let double = wire_double(
                &fixture.repo_path,
                &fixture.root.join("ssh-double"),
                baude_core::testing::SshBehavior::Hang,
            );
            crate::manager::lock(&fixture.shared)
                .set_remote_query_bound_for_test(Duration::from_millis(3000));

            let refresh_task = spawn_request(&fixture.app, refresh_request(fixture.key));
            let pid = double_started(&double).await;
            let asked = Instant::now();
            let rows = fixture.app.clone().oneshot(get("/rows")).await.unwrap();
            let rows_took = asked.elapsed();
            let still_pending = !refresh_task.is_finished();

            assert_eq!(rows.status(), StatusCode::OK);
            assert!(
                rows_took < Duration::from_secs(1),
                "GET /rows took {rows_took:?} while the remote was silent"
            );
            assert!(still_pending, "the refresh was still waiting on the remote");
            let (status, body) = finished(refresh_task).await;
            let json = ok_json(status, &body);
            assert_eq!(json["outcome"], "fallback", "{body}");
            assert_eq!(json["branch"], "main", "{body}");
            assert!(
                baude_core::testing::process_is_gone(pid, Duration::from_secs(5)),
                "the silent ssh double {pid} is gone after the bound"
            );
        }

        #[tokio::test]
        async fn refresh_default_refuses_a_second_refresh_of_the_same_repository() {
            let fixture = refresh_fixture("refresh-duplicate").await;
            let double = wire_double(
                &fixture.repo_path,
                &fixture.root.join("ssh-double"),
                baude_core::testing::SshBehavior::Hang,
            );
            crate::manager::lock(&fixture.shared)
                .set_remote_query_bound_for_test(Duration::from_millis(3000));

            let first = spawn_request(&fixture.app, refresh_request(fixture.key));
            double_started(&double).await;
            let scheduled_before = crate::manager::lock(&fixture.shared)
                .default_refreshes()
                .scheduled_for_test();
            let (status, body) = refresh(&fixture.app, fixture.key).await;
            let scheduled_after = crate::manager::lock(&fixture.shared)
                .default_refreshes()
                .scheduled_for_test();

            assert_eq!(scheduled_before, 1);
            assert_eq!(status, StatusCode::CONFLICT, "{body}");
            assert!(body.contains("already running"), "{body}");
            assert_eq!(
                scheduled_after, scheduled_before,
                "the refused refresh scheduled no blocking work"
            );
            let (status, body) = finished(first).await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }

        #[tokio::test]
        async fn refresh_default_refuses_refreshes_beyond_capacity() {
            let fixture = refresh_fixture("refresh-capacity").await;
            // A second pushed repository under the same root and the same
            // redirect scope: no second fixture owner.
            let second = fixture.root.join("second");
            baude_core::testing::pushed_repo(
                &fixture.root.join("second.git"),
                &second,
                &FIXTURE_REPO,
            );
            let second = second.canonicalize().unwrap();
            admit_removal_session(&fixture.shared, &fixture.app, &second, None).await;
            let rows = rows_body(&fixture.app).await;
            let second_key = rows["repositories"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["path"].as_str() == second.to_str())
                .and_then(|row| row["repository_key"].as_u64())
                .unwrap_or_else(|| panic!("the second repository has a row: {rows}"));
            let first_double = wire_double(
                &fixture.repo_path,
                &fixture.root.join("ssh-first"),
                baude_core::testing::SshBehavior::Hang,
            );
            let second_double = wire_double(
                &second,
                &fixture.root.join("ssh-second"),
                baude_core::testing::SshBehavior::Hang,
            );
            {
                let mut manager = crate::manager::lock(&fixture.shared);
                manager.set_remote_query_bound_for_test(Duration::from_millis(3000));
                manager.set_default_refresh_capacity_for_test(1);
            }

            let first = spawn_request(&fixture.app, refresh_request(fixture.key));
            double_started(&first_double).await;
            let scheduled_before = crate::manager::lock(&fixture.shared)
                .default_refreshes()
                .scheduled_for_test();
            let (status, body) = refresh(&fixture.app, second_key).await;
            let scheduled_after = crate::manager::lock(&fixture.shared)
                .default_refreshes()
                .scheduled_for_test();

            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
            assert_eq!(
                scheduled_after, scheduled_before,
                "the refused refresh scheduled no blocking work"
            );
            let (status, body) = finished(first).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(
                baude_core::testing::SshDouble::recorded_pid(&second_double.pid_file).is_none(),
                "the refused refresh never ran its remote query"
            );
        }

        #[tokio::test]
        async fn refresh_default_discards_its_answer_after_the_repository_is_removed() {
            let fixture = refresh_fixture("refresh-removed").await;
            let double = wire_double(
                &fixture.repo_path,
                &fixture.root.join("ssh-double"),
                baude_core::testing::SshBehavior::Hang,
            );
            // Long enough that the removal ends before the query does, even on
            // a loaded host; the ordering is asserted below, not assumed.
            crate::manager::lock(&fixture.shared)
                .set_remote_query_bound_for_test(Duration::from_millis(6000));

            let refresh_task = spawn_request(&fixture.app, refresh_request(fixture.key));
            double_started(&double).await;
            let (status, body) = remove_repository(&fixture.app, fixture.key).await;
            let removal_finished_first = !refresh_task.is_finished();

            assert_eq!(status, StatusCode::OK, "removal: {body}");
            assert!(
                removal_finished_first,
                "the removal did not wait for the refresh"
            );
            let (status, body) = finished(refresh_task).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
            assert!(body.contains("was removed"), "{body}");
            assert_eq!(
                recorded_origin_head(&fixture.repo_path),
                None,
                "the fallback the refresh proposed was never applied"
            );
        }

        #[tokio::test]
        async fn refresh_default_reports_removal_over_an_unfetched_answer() {
            let fixture = refresh_fixture("refresh-removed-unfetched").await;
            move_origin_default_unfetched(&fixture.origin);
            let double = wire_double(
                &fixture.repo_path,
                &fixture.root.join("ssh-double"),
                baude_core::testing::SshBehavior::AnswerAfter {
                    delay: Duration::from_secs(2),
                    upload_pack_repo: fixture.origin.clone(),
                },
            );
            crate::manager::lock(&fixture.shared)
                .set_remote_query_bound_for_test(Duration::from_secs(8));

            let refresh_task = spawn_request(&fixture.app, refresh_request(fixture.key));
            double_started(&double).await;
            let (status, body) = remove_repository(&fixture.app, fixture.key).await;
            let removal_finished_first = !refresh_task.is_finished();

            assert_eq!(status, StatusCode::OK, "removal: {body}");
            assert!(
                removal_finished_first,
                "the removal did not wait for the refresh"
            );
            let (status, body) = finished(refresh_task).await;
            assert_eq!(
                status,
                StatusCode::NOT_FOUND,
                "removal outranks the unfetched answer: {body}"
            );
            assert!(body.contains("was removed"), "{body}");
            assert!(!body.contains("git fetch"), "{body}");
            assert_eq!(recorded_origin_head(&fixture.repo_path), None);
        }

        /// Review 24-03 MEDIUM: a refresh that moves origin/HEAD makes the
        /// next poll pass move the default row to the corrected branch.
        #[tokio::test]
        async fn default_row_refresh_default_moves_the_default_on_the_next_poll() {
            let fixture = refresh_fixture("default-refresh-moves").await;
            let repo = &fixture.repo_path;
            record_origin_main(repo);
            git(repo, &["switch", "-c", "release"]);
            git(repo, &["push", "-u", "origin", "release"]);
            git(repo, &["switch", "main"]);
            super::default_row_api::poll(&fixture.shared);
            git(
                &fixture.origin,
                &["symbolic-ref", "HEAD", "refs/heads/release"],
            );

            let (status, body) = refresh(&fixture.app, fixture.key).await;
            let json = ok_json(status, &body);
            assert_eq!(json["branch"], "release", "{body}");
            assert_eq!(super::default_row_api::poll(&fixture.shared), 1);
            let parent = super::default_row_api::only_repository(&fixture.app).await;
            assert_eq!(parent["default"]["state"], "not_created", "{parent}");
            assert_eq!(parent["default"]["branch"], "release", "{parent}");
        }

        /// Review 24-03 cycle 2 HIGH, orchestrator ruling: after a refresh
        /// the next pass resolves offline over the recorded refs and serves
        /// the branch the TUI computes from them, before and after a switch.
        #[tokio::test]
        async fn default_row_refresh_default_converges_with_the_offline_resolution() {
            let fixture = refresh_fixture("default-refresh-converges").await;
            let repo = &fixture.repo_path;
            let fork = fixture.root.join("fork.git");
            std::fs::create_dir_all(&fork).unwrap();
            git(&fork, &["init", "--bare", "-q", "-b", "develop"]);
            let fork_url = fork.to_str().unwrap();
            git(repo, &["push", "-q", fork_url, "HEAD:refs/heads/develop"]);
            git(repo, &["push", "-q", fork_url, "HEAD:refs/heads/release"]);
            git(repo, &["remote", "add", "fork", fork_url]);
            git(repo, &["fetch", "-q", "fork"]);
            git(repo, &["remote", "set-head", "fork", "develop"]);
            git(repo, &["branch", "-q", "release"]);
            git(
                repo,
                &[
                    "branch",
                    "-q",
                    "--set-upstream-to",
                    "fork/release",
                    "release",
                ],
            );
            git(
                repo,
                &["push", "-q", "origin", "release:refs/heads/release"],
            );
            git(
                &fixture.origin,
                &["symbolic-ref", "HEAD", "refs/heads/release"],
            );

            let (status, body) = refresh(&fixture.app, fixture.key).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            super::default_row_api::poll(&fixture.shared);
            let snapshot = baude_core::git::discover_repository(repo).unwrap();
            let independent = baude_core::default_row::gather_default_facts(
                &snapshot.main_worktree,
                &snapshot.common_dir,
            )
            .expect("gather after the refresh")
            .default
            .expect("resolves after the refresh");
            let parent = super::default_row_api::only_repository(&fixture.app).await;
            assert_eq!(
                parent["default"]["branch"],
                independent.local_branch.as_str(),
                "{parent}"
            );

            git(repo, &["switch", "-q", "-c", "other"]);
            super::default_row_api::poll(&fixture.shared);
            let parent = super::default_row_api::only_repository(&fixture.app).await;
            assert_eq!(
                parent["default"]["branch"],
                independent.local_branch.as_str(),
                "{parent}"
            );
        }
    }

    /// The default row in the daemon (phase 24 plan 06): the shared
    /// default-row rule runs in the daemon's poll pass, at admission, reopen
    /// and removal, and `GET /rows` serves its description.
    mod migration_api {
        use super::default_row_api::{
            baude_made_default, checkout_entry, close_session, default_row_fixture,
            default_row_fixture_with, only_repository, poll, saved_checkout, DefaultRowFixture,
        };
        use super::*;
        use baude_core::repository::{CheckoutRole, RepositoryKey, RepositoryState, SavedCheckout};

        /// MIGR-01 tracer, daemon: a `daemon-state` file v2.9.0 left behind,
        /// its default main checkout followed onto a feature branch by a
        /// real `git switch`, is migrated by a fresh daemon's restore: raw
        /// schema 4, the backup byte-equal to the v2 bytes, and `GET /rows`
        /// shows the checkout as Main on its branch with the default not
        /// created.
        #[tokio::test]
        async fn migration_tracer_daemon_restore_saves_schema_4() {
            let fixture = default_row_fixture("migration-tracer-daemon");
            let clone = fixture.clone_path();
            let (_id, key, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            crate::manager::lock(&fixture.shared).kill_all_and_reap_for_test();

            git(
                &clone,
                &["switch", "-q", "-c", "claude/deps-sweep-in-range"],
            );
            let state_file = removal_state_file(&fixture.root, &fixture.workspace);
            let mut state = baude_core::persist::load_current_at(
                &fixture.root,
                &fixture.workspace.state_file("daemon-state"),
            )
            .expect("the daemon saved its state")
            .state;
            baude_core::testing::drift_like_v2(&mut state);
            let rewritten = baude_core::testing::write_schema3_state(&state_file, &state);

            let mut restored = Manager::new(REMOVAL_AGENT_CMD.into(), true);
            restored.persist_at_for_test(&fixture.root, &fixture.workspace, None);
            restored.restore_at(&fixture.root, &fixture.workspace);
            let raw = baude_core::testing::raw_schema_version(&state_file);
            let backup = std::fs::read(baude_core::persist::backup_path_for(&state_file)).ok();
            let shared: Shared = Arc::new(Mutex::new(restored));
            let app = super::super::router(Arc::clone(&shared));
            poll(&shared);
            let parent = only_repository(&app).await;
            crate::manager::lock(&shared).kill_all_and_reap_for_test();

            assert_eq!(raw, 4);
            assert_eq!(backup, Some(rewritten), "the backup holds the v2 bytes");
            let entry = checkout_entry(&parent, key);
            assert_eq!(entry["role"], "main", "{parent}");
            assert_eq!(entry["branch"], "claude/deps-sweep-in-range", "{parent}");
            assert_eq!(parent["default"]["state"], "not_created", "{parent}");
            assert_eq!(parent["default"]["branch"], "main", "{parent}");
        }

        /// Criterion 1, daemon, on the `git init` shape: a repository pushed
        /// with `push -u` and no `refs/remotes/origin/HEAD`, its default main
        /// checkout followed onto a feature branch by a real `git switch` the
        /// v2 way, is migrated by a fresh daemon's restore. The transition is
        /// attributed to the migration itself through the report recorded at
        /// the migration boundary, and the first `GET /rows`, read before any
        /// poll, already serves it. Disk and Git agree, and a later poll
        /// changes neither the response nor the saved row.
        #[tokio::test]
        async fn migration_tracer_daemon_restore_on_an_init_repository() {
            let fixture = default_row_fixture_with(
                "migration-tracer-daemon-init",
                baude_core::testing::default_row_pushed,
            );
            let clone = fixture.clone_path();
            let refs = baude_core::testing::branch_heads(&clone);
            assert!(
                !refs
                    .lines()
                    .any(|line| line.starts_with("refs/remotes/origin/HEAD ")),
                "the pushed shape records no origin/HEAD: {refs}"
            );
            let (_id, key, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            crate::manager::lock(&fixture.shared).kill_all_and_reap_for_test();

            git(
                &clone,
                &["switch", "-q", "-c", "claude/deps-sweep-in-range"],
            );
            let (state_file, v2, _) = rewrite_like_v2(&fixture);
            let porcelain = baude_core::testing::worktree_porcelain(&clone);
            let heads = baude_core::testing::branch_heads(&clone);

            let (_, shared, app) = restored_daemon(&fixture, |_| {});
            let boundary = crate::manager::lock(&shared).last_migration_for_test();
            let first = only_repository(&app).await;
            let raw = baude_core::testing::raw_schema_version(&state_file);
            let backup = std::fs::read(baude_core::persist::backup_path_for(&state_file)).ok();
            let saved_first = saved_checkout(&fixture, key);
            let porcelain_after = baude_core::testing::worktree_porcelain(&clone);
            let heads_after = baude_core::testing::branch_heads(&clone);
            let polled = poll(&shared);
            let second = only_repository(&app).await;
            let saved_second = saved_checkout(&fixture, key);
            crate::manager::lock(&shared).kill_all_and_reap_for_test();

            // At the migration boundary, before recovery, reopen and save.
            let (report, status) = boundary.expect("the migration arm recorded its report");
            assert!(!status.blocked && !status.dirty, "{status:?}");
            assert_eq!(report.degraded, None, "{report:?}");
            assert_eq!(report.repositories.len(), 1, "{report:?}");
            assert_eq!(
                report.repositories[0].outcome,
                baude_core::migration::RepositoryMigration::Moved(
                    baude_core::default_row::DefaultRow::NotCreated {
                        branch: "main".into()
                    }
                ),
                "{report:?}"
            );
            let migrated = report
                .state
                .checkouts
                .iter()
                .find(|row| row.key == key)
                .expect("the migrated state keeps the admitted row");
            assert_eq!(migrated.role, CheckoutRole::Main);
            assert_eq!(
                migrated.observed_branch.as_deref(),
                Some("refs/heads/claude/deps-sweep-in-range")
            );

            // The first response, read before any poll.
            let entry = checkout_entry(&first, key);
            assert_eq!(entry["role"], "main", "{first}");
            assert_eq!(entry["branch"], "claude/deps-sweep-in-range", "{first}");
            assert_eq!(first["default"]["state"], "not_created", "{first}");
            assert_eq!(first["default"]["branch"], "main", "{first}");

            // Disk and Git.
            assert_eq!(raw, 4);
            assert_eq!(backup, Some(v2), "the backup holds the v2 bytes");
            assert_eq!(saved_first.role, CheckoutRole::Main);
            assert_eq!(
                saved_first.observed_branch.as_deref(),
                Some("refs/heads/claude/deps-sweep-in-range")
            );
            assert_eq!(
                porcelain_after, porcelain,
                "the restore changed no worktree"
            );
            assert_eq!(heads_after, heads, "the restore created or moved no ref");

            // Idempotence: a later poll changes nothing.
            assert_eq!(polled, 0, "the migrated repository needed no poll change");
            assert_eq!(checkout_entry(&second, key), entry, "{second}");
            assert_eq!(second["default"], first["default"], "{second}");
            assert_eq!(saved_second, saved_first);
        }

        /// The state the fixture's daemon last saved, rewritten the way a
        /// running v2.9.0 left it after whatever `git switch` the test made:
        /// followed by v2 and written at schema 3. Returns the state file, the
        /// v2 bytes and the v2 state.
        fn rewrite_like_v2(fixture: &DefaultRowFixture) -> (PathBuf, Vec<u8>, RepositoryState) {
            rewrite_like_v2_with(fixture, |_| {})
        }

        /// [`rewrite_like_v2`] with `edit` applied to the saved state first,
        /// the way a crash or a v2 action left it.
        fn rewrite_like_v2_with(
            fixture: &DefaultRowFixture,
            edit: impl FnOnce(&mut RepositoryState),
        ) -> (PathBuf, Vec<u8>, RepositoryState) {
            let state_file = removal_state_file(&fixture.root, &fixture.workspace);
            let mut state = baude_core::persist::load_current_at(
                &fixture.root,
                &fixture.workspace.state_file("daemon-state"),
            )
            .expect("the daemon saved its state")
            .state;
            edit(&mut state);
            baude_core::testing::drift_like_v2(&mut state);
            let v2 = baude_core::testing::write_schema3_state(&state_file, &state);
            (state_file, v2, state)
        }

        /// A fresh persisting daemon over the fixture's root, `configure`d
        /// before its `restore_at`, wrapped in a router. Returns how many
        /// sessions restore brought back.
        fn restored_daemon(
            fixture: &DefaultRowFixture,
            configure: impl FnOnce(&mut Manager),
        ) -> (usize, Shared, Router) {
            let mut restored = Manager::new(REMOVAL_AGENT_CMD.into(), true);
            restored.persist_at_for_test(&fixture.root, &fixture.workspace, None);
            configure(&mut restored);
            let count = restored.restore_at(&fixture.root, &fixture.workspace);
            let shared: Shared = Arc::new(Mutex::new(restored));
            let app = super::super::router(Arc::clone(&shared));
            (count, shared, app)
        }

        /// The migration lines the daemon logged.
        fn migration_lines(shared: &Shared) -> Vec<String> {
            crate::manager::lock(shared)
                .default_row_log_for_test()
                .into_iter()
                .filter(|line| line.starts_with("state migration: "))
                .collect()
        }

        /// How many gathers one poll pass makes, counted at the poll's
        /// `Gathering` hook, which fires before every gather. The gate is
        /// released at once, so the pass never parks.
        fn gathers_in_one_pass(shared: &Shared) -> usize {
            let pause = crate::manager::lock(shared)
                .pause_default_poll_for_test(crate::manager::DefaultPollPoint::Gathering);
            pause.release();
            poll(shared);
            pause.entered()
        }

        /// MIGR-01, review L107@fdd35d1: a v3 daemon started on a v2 file
        /// whose default main checkout was followed onto a feature branch
        /// serves the moved default on its very first `GET /rows`, with no
        /// poll pass run. The next pass makes no repeat gather for the
        /// freshly seeded, unchanged repository, and still gathers it once
        /// its HEAD changes. The daemon logs exactly one migration line.
        #[tokio::test]
        async fn migration_rows_are_right_on_the_first_request() {
            let fixture = default_row_fixture("migration-rows-first");
            let clone = fixture.clone_path();
            let (_id, key, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            crate::manager::lock(&fixture.shared).kill_all_and_reap_for_test();
            git(
                &clone,
                &["switch", "-q", "-c", "claude/deps-sweep-in-range"],
            );
            let (state_file, _, _) = rewrite_like_v2(&fixture);

            let (_, shared, app) = restored_daemon(&fixture, |_| {});
            let parent = only_repository(&app).await;
            let unchanged_gathers = gathers_in_one_pass(&shared);
            git(&clone, &["switch", "-q", "-c", "topic"]);
            let changed_gathers = gathers_in_one_pass(&shared);
            let lines = migration_lines(&shared);
            let boundary = crate::manager::lock(&shared).last_migration_for_test();
            crate::manager::lock(&shared).kill_all_and_reap_for_test();

            let (report, status) = boundary.expect("the migration arm recorded its report");
            assert_eq!(report.moved(), 1);
            assert!(!status.blocked && !status.dirty, "{status:?}");
            let entry = checkout_entry(&parent, key);
            assert_eq!(entry["role"], "main", "{parent}");
            assert_eq!(entry["branch"], "claude/deps-sweep-in-range", "{parent}");
            assert_eq!(parent["default"]["state"], "not_created", "{parent}");
            assert_eq!(parent["default"]["branch"], "main", "{parent}");
            assert!(parent.get("migration").is_none(), "{parent}");
            assert_eq!(
                unchanged_gathers, 0,
                "the freshly seeded, unchanged repository was gathered again"
            );
            assert_eq!(
                changed_gathers, 1,
                "a changed HEAD fingerprint is still gathered"
            );
            assert_eq!(
                lines,
                vec![format!(
                    "state migration: moved 1 default row to their default branch; backup at {}",
                    baude_core::persist::backup_path_for(&state_file).display()
                )]
            );
            assert_eq!(baude_core::testing::raw_schema_version(&state_file), 4);
        }

        /// The `GET /rows` repository entry whose display name is `name`.
        fn repository_named(rows: &serde_json::Value, name: &str) -> serde_json::Value {
            rows["repositories"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["display_name"] == name)
                .cloned()
                .unwrap_or_else(|| panic!("no repository {name} in {rows}"))
        }

        /// `repository`'s rows in `state`, in order.
        fn rows_of(state: &RepositoryState, repository: RepositoryKey) -> Vec<SavedCheckout> {
            state
                .checkouts
                .iter()
                .filter(|checkout| checkout.repository_key == repository)
                .cloned()
                .collect()
        }

        /// A real `git clone` of the fixture's upstream at `<root>/<name>`,
        /// inside the fixture's redirect, as discovery reports its path.
        fn sibling_clone(fixture: &DefaultRowFixture, name: &str) -> PathBuf {
            let clone = fixture.root.join(name);
            git(
                &fixture.root,
                &[
                    "clone",
                    "-q",
                    fixture.topology.origin.to_str().unwrap(),
                    clone.to_str().unwrap(),
                ],
            );
            clone.canonicalize().unwrap()
        }

        /// MIGR-01, PIN-03 carried: a daemon-made default worktree that v2
        /// followed to `gsd/v2.3-milestone-close`, after the main checkout
        /// went back to `main`, is served after restore as a baude-made
        /// managed branch whose folder a removal deletes, and the main
        /// checkout is the default. Restore creates and moves no worktree.
        #[tokio::test]
        async fn migration_shapes_daemon_made_default_becomes_removable() {
            let made = baude_made_default("migration-shapes-made").await;
            let fixture = &made.fixture;
            let clone = fixture.clone_path();
            // The user also works in the main checkout, on `feature`.
            let (_, main_key, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            assert_eq!(
                checkout_entry(&only_repository(&fixture.app).await, main_key)["role"],
                "main"
            );
            crate::manager::lock(&fixture.shared).kill_all_and_reap_for_test();
            git(
                &made.path,
                &["switch", "-q", "-c", "gsd/v2.3-milestone-close"],
            );
            git(&clone, &["switch", "-q", "main"]);
            rewrite_like_v2(fixture);
            let porcelain = baude_core::testing::worktree_porcelain(&clone);

            let (_, shared, app) = restored_daemon(fixture, |_| {});
            let parent = only_repository(&app).await;
            let porcelain_after = baude_core::testing::worktree_porcelain(&clone);
            let report = preview_report(&app, made.key).await;
            crate::manager::lock(&shared).kill_all_and_reap_for_test();

            let made_entry = checkout_entry(&parent, made.key);
            assert_eq!(made_entry["role"], "managed_branch", "{parent}");
            assert_eq!(made_entry["managed_by_baude"], true, "{parent}");
            assert_eq!(made_entry["branch"], "gsd/v2.3-milestone-close", "{parent}");
            let main_entry = checkout_entry(&parent, main_key);
            assert_eq!(main_entry["role"], "primary_default", "{parent}");
            assert_eq!(main_entry["branch"], "main", "{parent}");
            assert_eq!(
                parent["default"]["checkout_key"],
                main_key.get(),
                "{parent}"
            );
            assert!(parent.get("migration").is_none(), "{parent}");
            let deleted = report_paths(&report, "paths_deleted");
            assert!(
                deleted.contains(&made.path.display().to_string()),
                "{report}"
            );
            assert_eq!(porcelain_after, porcelain, "restore changed no worktree");
        }

        /// MIGR-03, D-HELD, D-LEFT, review L113@82942f6: one v2 file with a
        /// healthy drifted repository, a repository whose default another
        /// workspace holds, and a repository whose main folder was moved
        /// away while its checkout was active. The migration leaves the
        /// missing one's rows exactly as the source held them; ordinary
        /// restore then records the missing folder on the row without
        /// deleting it, the healthy session runs, the held default carries
        /// its reason, and the one log line names both left repositories.
        #[tokio::test]
        async fn migration_shapes_left_repositories_are_named_and_the_healthy_one_works() {
            let fixture = default_row_fixture("migration-shapes-left");
            let healthy = fixture.clone_path();
            let held = sibling_clone(&fixture, "held");
            let missing = sibling_clone(&fixture, "missing");
            let (_, healthy_key, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &healthy, None).await;
            admit_removal_session(&fixture.shared, &fixture.app, &held, None).await;
            let (missing_id, missing_key, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &missing, None).await;
            {
                let mut manager = crate::manager::lock(&fixture.shared);
                manager.session_id_for_test(missing_id, "resume-missing");
                manager.save();
                manager.kill_all_and_reap_for_test();
            }

            git(
                &healthy,
                &["switch", "-q", "-c", "claude/deps-sweep-in-range"],
            );
            git(&held, &["switch", "-q", "-c", "feature"]);
            // `<managed root>/<active workspace>/probe`, so two levels up is
            // the managed root another workspace's worktrees live under.
            let ours = baude_core::testing::managed_worktree_dir("probe");
            let holder = ours
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("other/repository-1/primary-1");
            std::fs::create_dir_all(holder.parent().unwrap()).unwrap();
            git(
                &held,
                &["worktree", "add", "-q", holder.to_str().unwrap(), "main"],
            );
            let (state_file, _, source) = rewrite_like_v2(&fixture);
            let moved_aside = fixture.root.join("missing-moved-aside");
            std::fs::rename(&missing, &moved_aside).unwrap();
            let source_row = source
                .checkouts
                .iter()
                .find(|row| row.key == missing_key)
                .cloned()
                .expect("the missing checkout is in the source");
            assert!(
                matches!(
                    source_row.lifecycle(),
                    baude_core::repository::CheckoutLifecycle::Active
                        | baude_core::repository::CheckoutLifecycle::Running(_)
                ),
                "the missing checkout is active, so reopen runs for it: {:?}",
                source_row.lifecycle()
            );
            assert_eq!(
                source_row.session.resume_id.as_deref(),
                Some("resume-missing")
            );
            let missing_repository = source_row.repository_key;

            let (restored, shared, app) = restored_daemon(&fixture, |_| {});
            let body = String::from_utf8(rows_bytes(&app).await).unwrap();
            let rows: serde_json::Value = serde_json::from_str(&body).unwrap();
            let sessions = body_json(app.clone().oneshot(get("/sessions")).await.unwrap()).await;
            let boundary = crate::manager::lock(&shared).last_migration_for_test();
            let lines = migration_lines(&shared);
            crate::manager::lock(&shared).kill_all_and_reap_for_test();
            let saved = saved_checkout(&fixture, missing_key);

            // At the migration boundary.
            let (report, _) = boundary.expect("the migration arm recorded its report");
            assert_eq!(
                rows_of(&report.state, missing_repository),
                rows_of(&source, missing_repository),
                "the migration left the missing repository's rows as the source held them"
            );
            let outcome = &report
                .repositories
                .iter()
                .find(|migrated| migrated.repository == missing_repository)
                .expect("the missing repository was looked at")
                .outcome;
            assert!(
                matches!(
                    outcome,
                    baude_core::migration::RepositoryMigration::Left { row: None, .. }
                ),
                "{outcome:?}"
            );

            // After the whole restore.
            assert!(restored >= 1, "restore brought back {restored}");
            let healthy_path = healthy.display().to_string();
            assert!(
                sessions
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|session| session["cwd"] == healthy_path.as_str()),
                "the healthy session runs: {sessions}"
            );
            let healthy_entry = repository_named(&rows, "clone");
            assert!(healthy_entry.get("migration").is_none(), "{healthy_entry}");
            assert_eq!(
                checkout_entry(&healthy_entry, healthy_key)["role"],
                "main",
                "{healthy_entry}"
            );
            let held_entry = repository_named(&rows, "held");
            assert_eq!(held_entry["default"]["state"], "held", "{held_entry}");
            assert_eq!(held_entry["default"]["branch"], "main", "{held_entry}");
            let held_reason = held_entry["default"]["reason"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            assert!(held_reason.contains("workspace other"), "{held_reason}");
            assert_eq!(held_entry["migration"]["state"], "demoted", "{held_entry}");
            let held_note = held_entry["migration"]["reason"]
                .as_str()
                .unwrap_or_default();
            assert!(
                held_note.starts_with("the default branch main is held: ")
                    && held_note.contains("workspace other"),
                "{held_entry}"
            );
            let missing_entry = repository_named(&rows, "missing");
            assert_eq!(
                missing_entry["migration"]["state"], "left",
                "{missing_entry}"
            );
            let left_reason = missing_entry["migration"]["reason"]
                .as_str()
                .unwrap_or_default();
            assert!(
                left_reason.contains("cannot inspect the saved main worktree with Git"),
                "{missing_entry}"
            );
            assert!(!body.contains("fatal:"), "{body}");
            let missing_view = checkout_entry(&missing_entry, missing_key);
            assert_eq!(
                missing_view["session_id"],
                serde_json::Value::Null,
                "{missing_entry}"
            );
            assert_eq!(saved.key, source_row.key);
            assert_eq!(saved.session.name, source_row.session.name);
            assert_eq!(saved.session.branch, source_row.session.branch);
            assert_eq!(saved.observed_path, source_row.observed_path);
            assert_eq!(saved.session.resume_id, source_row.session.resume_id);
            assert_ne!(
                saved.health(),
                &baude_core::repository::CheckoutHealth::Available,
                "ordinary restore records the missing folder on the row: {saved:?}"
            );
            assert_eq!(lines.len(), 1, "{lines:#?}");
            let line = &lines[0];
            assert!(
                line.starts_with(
                    "state migration: moved 1 default row; demoted 1; left 1 as it was; backup at "
                ),
                "{line}"
            );
            assert!(
                line.contains(&format!(
                    "backup at {}",
                    baude_core::persist::backup_path_for(&state_file).display()
                )),
                "{line}"
            );
            assert!(
                line.contains("; demoted held: the default branch main is held: ")
                    && line.contains(&held_reason),
                "{line}"
            );
            assert!(
                line.contains("; left missing: cannot inspect the saved main worktree with Git"),
                "{line}"
            );
            assert!(!line.contains("fatal:"), "{line}");
            assert!(moved_aside.exists() && !missing.exists());
        }

        /// MIGR-03, D-LEFT, review L106@fdd35d1: a repository the migration
        /// left with no default row, whose checkout was stopped by the user
        /// so it never enters reopen, carries its reason on the very first
        /// `GET /rows`, and loses it once a default is published for it.
        #[tokio::test]
        async fn migration_rows_left_inactive_repository_shows_its_reason_until_a_default_is_published(
        ) {
            let fixture = default_row_fixture("migration-rows-left-inactive");
            let clone = fixture.clone_path();
            let (id, key, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            close_session(&fixture.app, id).await;
            assert_eq!(
                saved_checkout(&fixture, key).lifecycle(),
                &baude_core::repository::CheckoutLifecycle::Inactive,
                "the stopped checkout never enters reopen"
            );
            crate::manager::lock(&fixture.shared).kill_all_and_reap_for_test();
            git(
                &clone,
                &["switch", "-q", "-c", "claude/deps-sweep-in-range"],
            );
            rewrite_like_v2(&fixture);
            let aside = fixture.root.join("clone-moved-aside");
            std::fs::rename(&clone, &aside).unwrap();

            let (_, shared, app) = restored_daemon(&fixture, |_| {});
            let body = String::from_utf8(rows_bytes(&app).await).unwrap();
            let first = only_repository(&app).await;
            std::fs::rename(&aside, &clone).unwrap();
            let mut published = 0;
            for _ in 0..5 {
                published += poll(&shared);
                if published > 0 {
                    break;
                }
            }
            let after = only_repository(&app).await;
            crate::manager::lock(&shared).kill_all_and_reap_for_test();

            assert_eq!(first["default"], serde_json::Value::Null, "{first}");
            assert_eq!(
                first["migration"],
                serde_json::json!({
                    "state": "left",
                    "reason": "cannot inspect the saved main worktree with Git",
                }),
                "{first}"
            );
            assert!(!body.contains("fatal:"), "{body}");
            assert!(
                published > 0,
                "a default was published once the folder came back"
            );
            assert_ne!(after["default"], serde_json::Value::Null, "{after}");
            assert!(after.get("migration").is_none(), "{after}");
        }

        /// IN-01, D-IN01, review 26-02 LOW: a removed default the v2 file
        /// still followed onto a feature branch is demoted by the migration,
        /// and the very first `GET /rows`, read before any poll, serves the
        /// removed default, which names no branch, beside a `demoted` note
        /// that says why.
        #[tokio::test]
        async fn migration_rows_removed_default_is_served_as_demoted() {
            let fixture = default_row_fixture("migration-rows-removed");
            let clone = fixture.clone_path();
            admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            crate::manager::lock(&fixture.shared).kill_all_and_reap_for_test();
            git(&clone, &["switch", "-q", "-c", "feature"]);
            // The user removed a default checkout from baude earlier; the
            // shared store records it as the repository's removed primary.
            baude_core::suppression::suppress_primary(
                &baude_core::persist::config_dir(),
                &fixture.root.join("old-default"),
                &fixture.topology.common_dir,
                1,
            )
            .unwrap();
            rewrite_like_v2_with(&fixture, |_| {});

            let (_, shared, app) = restored_daemon(&fixture, |_| {});
            let body = String::from_utf8(rows_bytes(&app).await).unwrap();
            let parent = only_repository(&app).await;
            let boundary = crate::manager::lock(&shared).last_migration_for_test();
            crate::manager::lock(&shared).kill_all_and_reap_for_test();

            assert_eq!(parent["default"]["state"], "removed", "{parent}");
            assert_eq!(
                parent["default"]["branch"],
                serde_json::Value::Null,
                "{parent}"
            );
            assert_eq!(
                parent["migration"],
                serde_json::json!({
                    "state": "demoted",
                    "reason": "the default checkout was removed from baude",
                }),
                "{parent}"
            );
            assert!(!body.contains("fatal:"), "{body}");
            let (report, _) = boundary.expect("the migration arm recorded its report");
            assert_eq!(report.repositories.len(), 1, "{:?}", report.repositories);
            assert!(
                matches!(
                    &report.repositories[0].outcome,
                    baude_core::migration::RepositoryMigration::Demoted {
                        row: baude_core::default_row::DefaultRow::Removed,
                        ..
                    }
                ),
                "{:?}",
                report.repositories[0].outcome
            );
        }

        /// IN-01, review 26-02 MEDIUM: the daemon keeps a demoted note while
        /// a poll republishes the same held default, so a phone opened after
        /// the first 30 second recheck still sees it, and drops it once a
        /// poll publishes a different default for the repository.
        #[tokio::test]
        async fn migration_rows_demoted_note_survives_an_unchanged_poll() {
            let fixture = default_row_fixture("migration-rows-demoted-lifetime");
            let clone = fixture.clone_path();
            admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            crate::manager::lock(&fixture.shared).kill_all_and_reap_for_test();
            git(&clone, &["switch", "-q", "-c", "feature"]);
            // `<managed root>/<active workspace>/probe`, so two levels up is
            // the managed root another workspace's worktrees live under.
            let ours = baude_core::testing::managed_worktree_dir("probe");
            let holder = ours
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("other/repository-1/primary-1");
            std::fs::create_dir_all(holder.parent().unwrap()).unwrap();
            git(
                &clone,
                &["worktree", "add", "-q", holder.to_str().unwrap(), "main"],
            );
            rewrite_like_v2(&fixture);

            let (_, shared, app) = restored_daemon(&fixture, |_| {});
            let first = only_repository(&app).await;
            let (report, _) = crate::manager::lock(&shared)
                .last_migration_for_test()
                .expect("the migration arm recorded its report");
            let held = report.repositories[0].repository;
            let seeded_at = crate::manager::lock(&shared)
                .default_checked_at_for_test(held)
                .expect("the migration seeded the cache");
            crate::manager::lock(&shared).forget_default_row(held);
            let republished = poll(&shared);
            let rechecked_at = crate::manager::lock(&shared)
                .default_checked_at_for_test(held)
                .expect("the cache entry is kept");
            let kept = only_repository(&app).await;

            git(
                &clone,
                &["worktree", "remove", "--force", holder.to_str().unwrap()],
            );
            let mut published = 0;
            for _ in 0..5 {
                crate::manager::lock(&shared).forget_default_row(held);
                published += poll(&shared);
                if only_repository(&app).await["default"]["state"] != "held" {
                    break;
                }
            }
            let after = only_repository(&app).await;
            crate::manager::lock(&shared).kill_all_and_reap_for_test();

            assert_eq!(first["default"]["state"], "held", "{first}");
            assert_eq!(first["migration"]["state"], "demoted", "{first}");
            assert_eq!(republished, 1, "the poll republished the held default");
            assert!(
                rechecked_at > seeded_at,
                "the poll republished the held default: {rechecked_at} > {seeded_at}"
            );
            assert_eq!(kept["default"], first["default"], "{kept}");
            assert_eq!(
                kept["migration"], first["migration"],
                "an unchanged poll keeps the demoted note: {kept}"
            );
            assert!(published > 0, "a different default was published");
            assert_ne!(after["default"]["state"], "held", "{after}");
            assert!(after.get("migration").is_none(), "{after}");
        }

        /// D-SHARED: the daemon migrates only its own file. The TUI's
        /// `state-<ws>.json` at schema 3 in the same directory stays
        /// byte-equal and gets no backup.
        #[tokio::test]
        async fn migration_own_file_leaves_the_tui_state_alone() {
            let fixture = default_row_fixture("migration-own-file-daemon");
            let clone = fixture.clone_path();
            admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            crate::manager::lock(&fixture.shared).kill_all_and_reap_for_test();
            git(
                &clone,
                &["switch", "-q", "-c", "claude/deps-sweep-in-range"],
            );
            let (state_file, v2, _) = rewrite_like_v2(&fixture);
            let tui_file = fixture.root.join(fixture.workspace.state_file("state"));
            // A v2 TUI's own schema 3 file: the same v2.8.1 bytes shape.
            std::fs::write(&tui_file, &v2).unwrap();

            let (_, shared, _) = restored_daemon(&fixture, |_| {});
            crate::manager::lock(&shared).kill_all_and_reap_for_test();

            assert_eq!(baude_core::testing::raw_schema_version(&state_file), 4);
            assert_eq!(std::fs::read(&tui_file).ok(), Some(v2));
            assert!(
                !baude_core::persist::backup_path_for(&tui_file).exists(),
                "no TUI backup"
            );
        }

        /// The Task 1 shape: the clone admitted through `POST /sessions`, its
        /// runtimes reaped, then `git switch -c claude/deps-sweep-in-range`
        /// and the saved state rewritten the way v2 left it, `edit`ed first.
        /// Returns the state file, the v2 bytes and the v2 state.
        async fn drifted_v2_daemon_file(
            fixture: &DefaultRowFixture,
            edit: impl FnOnce(&mut RepositoryState),
        ) -> (PathBuf, Vec<u8>, RepositoryState) {
            let clone = fixture.clone_path();
            admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            crate::manager::lock(&fixture.shared).kill_all_and_reap_for_test();
            git(
                &clone,
                &["switch", "-q", "-c", "claude/deps-sweep-in-range"],
            );
            rewrite_like_v2_with(fixture, edit)
        }

        /// The ending of a migration failure that left the file at schema 3.
        fn still_schema3_ending(source: &Path) -> String {
            format!(
                "; {} is still at schema 3 and the next start retries the migration",
                source.display()
            )
        }

        const UNCONFIRMED_ENDING: &str = "; restart bauded to load the state file as it is on disk";

        /// Whether any row of `state` holds a pending or recovering activation.
        fn has_pending_activation(state: &RepositoryState) -> bool {
            state.checkouts.iter().any(|row| {
                matches!(
                    row.health(),
                    baude_core::repository::CheckoutHealth::Unavailable(
                        baude_core::repository::UnavailableCause::PendingActivation { .. }
                            | baude_core::repository::UnavailableCause::ActivationRecovery { .. }
                    )
                )
            })
        }

        /// `GET /sessions` as a JSON array.
        async fn sessions_of(app: &Router) -> Vec<serde_json::Value> {
            body_json(app.clone().oneshot(get("/sessions")).await.unwrap())
                .await
                .as_array()
                .cloned()
                .unwrap_or_default()
        }

        /// MIGR-02, D-CRASH, D-KEEP, RESEARCH Pitfall 1, review L101@2c4a1bd
        /// and L36@2c4a1bd: a migration write that fails before replacement,
        /// with a real pending activation in the v2 file and a fault only the
        /// migration's write can consume, leaves the v2 file byte-equal ahead
        /// of every recovery, publishes the backup first, blocks persistence
        /// with the schema 3 hint naming the file the loader read, and the
        /// next start migrates, recovers and logs once, keeping the backup.
        #[tokio::test]
        async fn migration_failure_save_before_replacement_keeps_schema_3_and_retries() {
            let fixture = default_row_fixture("migration-failure-before-replacement");
            // A second repository in the same root, cloned, with a worktree a
            // crash mid-activation left recorded as pending.
            let second = sibling_clone(&fixture, "recovering");
            git(&second, &["branch", "occupied-before-crash"]);
            let occupied = fixture.root.join("occupied-before-crash");
            git(
                &second,
                &[
                    "worktree",
                    "add",
                    "-q",
                    occupied.to_str().unwrap(),
                    "occupied-before-crash",
                ],
            );
            let (state_file, v2, source) = drifted_v2_daemon_file(&fixture, |state| {
                let snapshot = baude_core::git::discover_repository(&second).unwrap();
                let prepared = baude_core::lifecycle::prepare_activation(
                    state,
                    &snapshot,
                    "occupied-before-crash",
                )
                .unwrap();
                baude_core::lifecycle::record_pending_activation(state, &snapshot, &prepared)
                    .unwrap();
            })
            .await;
            assert!(
                has_pending_activation(&source),
                "the v2 file holds a pending activation"
            );
            let backup = baude_core::persist::backup_path_for(&state_file);
            let file_name = state_file
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();

            let (restored, shared, app) = restored_daemon(&fixture, |manager| {
                manager.migration_failure_for_test =
                    Some(baude_core::persist::AtomicFailure::Rename);
                baude_core::persist::created_temps_for_test();
            });
            let temps = baude_core::persist::created_temps_for_test();
            let raw = baude_core::testing::raw_schema_version(&state_file);
            let bytes = std::fs::read(&state_file).unwrap();
            let backup_bytes = std::fs::read(&backup).ok();
            let sessions = sessions_of(&app).await;
            let rows = rows_body(&app).await;
            let (status, memory) = {
                let manager = crate::manager::lock(&shared);
                (
                    manager.persistence_status(),
                    manager.repository_state_for_test(),
                )
            };
            let lines = migration_lines(&shared);
            crate::manager::lock(&shared).kill_all_and_reap_for_test();
            drop(app);
            drop(shared);

            assert_eq!(
                raw, 3,
                "a save ran ahead of the migration and stamped schema {raw}"
            );
            assert_eq!(bytes, v2, "no recovery saved ahead of the migration");
            assert_eq!(
                backup_bytes.as_ref(),
                Some(&v2),
                "the backup is the v2 file"
            );
            let names: Vec<String> = temps
                .iter()
                .map(|temp| temp.file_name().unwrap().to_string_lossy().into_owned())
                .collect();
            assert!(
                names
                    .first()
                    .is_some_and(|name| name.starts_with(&format!(".{file_name}.schema3.bak.tmp-"))),
                "the backup temp is the first temp created: {names:?}"
            );
            assert!(
                names
                    .get(1)
                    .is_some_and(|name| name.starts_with(&format!(".{file_name}.schema4.tmp-"))),
                "then the migration's attempt: {names:?}"
            );
            assert!(
                !names
                    .iter()
                    .any(|name| name.starts_with(&format!(".{file_name}.tmp-"))),
                "no ordinary save ran: {names:?}"
            );
            assert_eq!(restored, 0, "no session restored");
            assert!(sessions.is_empty(), "{sessions:?}");
            assert!(status.blocked, "{status:?}");
            let error = status.error.clone().unwrap_or_default();
            assert!(error.contains(&state_file.display().to_string()), "{error}");
            assert!(
                error.ends_with(&still_schema3_ending(&state_file)),
                "{error}"
            );
            assert_eq!(memory, source, "memory holds the schema 3 rows");
            for repository in rows["repositories"].as_array().unwrap() {
                assert_eq!(repository["default"], serde_json::Value::Null, "{rows}");
                assert!(repository.get("migration").is_none(), "{rows}");
            }
            assert!(lines.is_empty(), "{lines:#?}");

            // The next start, without the failure, finishes the migration.
            let (_, retry, _) = restored_daemon(&fixture, |_| {});
            let retry_lines = migration_lines(&retry);
            let retry_state = crate::manager::lock(&retry).repository_state_for_test();
            crate::manager::lock(&retry).kill_all_and_reap_for_test();

            assert_eq!(baude_core::testing::raw_schema_version(&state_file), 4);
            assert_eq!(std::fs::read(&backup).ok(), Some(v2), "D-KEEP");
            assert!(
                !has_pending_activation(&retry_state),
                "the activation recovery ran after the migration"
            );
            assert_eq!(retry_lines.len(), 1, "{retry_lines:#?}");
            assert!(
                retry_lines[0].starts_with("state migration: moved 1 default row"),
                "{retry_lines:#?}"
            );
        }

        /// D-BACKUP: a backup that cannot be written blocks persistence,
        /// names the backup path with the schema 3 hint, and leaves no
        /// backup, no backup temp and the state file unchanged.
        #[tokio::test]
        async fn migration_failure_backup_write_blocks_and_changes_nothing() {
            let fixture = default_row_fixture("migration-failure-backup-write");
            let (state_file, v2, _) = drifted_v2_daemon_file(&fixture, |_| {}).await;
            let backup = baude_core::persist::backup_path_for(&state_file);

            let fault = baude_core::persist::fault_backups_for_test(
                baude_core::persist::BackupFault::Write,
            );
            let (restored, shared, _) = restored_daemon(&fixture, |_| {});
            drop(fault);
            let status = crate::manager::lock(&shared).persistence_status();
            crate::manager::lock(&shared).kill_all_and_reap_for_test();
            let temps: Vec<String> = std::fs::read_dir(&fixture.root)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|name| name.contains(".schema3.bak.tmp-"))
                .collect();

            assert_eq!(restored, 0);
            assert!(!backup.exists(), "no backup");
            assert!(temps.is_empty(), "no backup temp: {temps:?}");
            assert_eq!(std::fs::read(&state_file).unwrap(), v2);
            assert!(status.blocked, "{status:?}");
            let error = status.error.unwrap_or_default();
            assert!(error.contains(&backup.display().to_string()), "{error}");
            assert!(
                error.ends_with(&still_schema3_ending(&state_file)),
                "{error}"
            );
        }

        /// Review L34@fdd35d1: a read-back failure after replacement makes no
        /// claim that the file is still at schema 3, restores no session, and
        /// the next start loads the file as current with no migration line.
        #[tokio::test]
        async fn migration_failure_read_back_after_replacement_is_not_called_schema_3() {
            let fixture = default_row_fixture("migration-failure-read-back");
            let (state_file, _, _) = drifted_v2_daemon_file(&fixture, |_| {}).await;
            let backup = baude_core::persist::backup_path_for(&state_file);

            let fault = baude_core::migration::fail_read_back_for_test();
            let (restored, shared, app) = restored_daemon(&fixture, |_| {});
            drop(fault);
            let sessions = sessions_of(&app).await;
            let parent = only_repository(&app).await;
            let status = crate::manager::lock(&shared).persistence_status();
            crate::manager::lock(&shared).kill_all_and_reap_for_test();
            let raw = baude_core::testing::raw_schema_version(&state_file);

            let (_, next, _) = restored_daemon(&fixture, |_| {});
            let next_lines = migration_lines(&next);
            let next_status = crate::manager::lock(&next).persistence_status();
            crate::manager::lock(&next).kill_all_and_reap_for_test();

            assert_eq!(restored, 0);
            assert!(sessions.is_empty(), "{sessions:?}");
            assert!(status.blocked, "{status:?}");
            let error = status.error.unwrap_or_default();
            assert!(
                error.contains(&state_file.display().to_string())
                    && error.contains(&backup.display().to_string()),
                "{error}"
            );
            assert!(error.ends_with(UNCONFIRMED_ENDING), "{error}");
            assert!(!error.contains("still at schema 3"), "{error}");
            assert_eq!(raw, 4);
            assert!(parent.get("migration").is_none(), "{parent}");
            assert!(next_lines.is_empty(), "{next_lines:#?}");
            assert!(!next_status.blocked, "{next_status:?}");
        }

        /// Review L112@82942f6: a migration write that fails after
        /// replacement is a degraded success. The status the manager records
        /// at the migration arm is dirty, not blocked, with the error set;
        /// the closing save then clears it. The file is at schema 4, the
        /// line is logged once and the default is served.
        #[tokio::test]
        async fn migration_failure_after_replacement_is_degraded_at_the_migration_and_cleared_by_the_next_save(
        ) {
            let fixture = default_row_fixture("migration-failure-degraded");
            let (state_file, _, _) = drifted_v2_daemon_file(&fixture, |_| {}).await;

            let (_, shared, app) = restored_daemon(&fixture, |manager| {
                manager.fail_saves_after_for_test(
                    0,
                    1,
                    baude_core::persist::AtomicFailure::DirectorySync,
                );
            });
            let parent = only_repository(&app).await;
            let (boundary, status) = {
                let manager = crate::manager::lock(&shared);
                (
                    manager.last_migration_for_test(),
                    manager.persistence_status(),
                )
            };
            let lines = migration_lines(&shared);
            crate::manager::lock(&shared).kill_all_and_reap_for_test();

            let (report, at_migration) = boundary.expect("the migration arm recorded its report");
            assert!(report.degraded.is_some(), "{:?}", report.degraded);
            assert!(at_migration.dirty, "{at_migration:?}");
            assert!(!at_migration.blocked, "{at_migration:?}");
            assert!(
                at_migration
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("directory sync")),
                "{at_migration:?}"
            );
            assert!(!status.dirty, "the closing save cleared it: {status:?}");
            assert_eq!(status.error, None, "{status:?}");
            assert_eq!(baude_core::testing::raw_schema_version(&state_file), 4);
            assert_eq!(lines.len(), 1, "{lines:#?}");
            assert_eq!(parent["default"]["state"], "not_created", "{parent}");
            assert_eq!(parent["default"]["branch"], "main", "{parent}");
        }

        /// A second start after a successful migration loads schema 4 as
        /// current: no backup write and no migration line.
        #[tokio::test]
        async fn migration_relaunch_after_success_does_nothing_again() {
            let fixture = default_row_fixture("migration-relaunch");
            let (state_file, _, _) = drifted_v2_daemon_file(&fixture, |_| {}).await;
            let backup = baude_core::persist::backup_path_for(&state_file);
            let (_, first, _) = restored_daemon(&fixture, |_| {});
            let first_lines = migration_lines(&first);
            crate::manager::lock(&first).kill_all_and_reap_for_test();
            let backup_bytes = std::fs::read(&backup).unwrap();
            let backup_modified = std::fs::metadata(&backup).unwrap().modified().unwrap();

            let (_, second, _) = restored_daemon(&fixture, |_| {});
            let second_lines = migration_lines(&second);
            crate::manager::lock(&second).kill_all_and_reap_for_test();

            assert_eq!(first_lines.len(), 1, "{first_lines:#?}");
            assert_eq!(baude_core::testing::raw_schema_version(&state_file), 4);
            assert_eq!(std::fs::read(&backup).unwrap(), backup_bytes);
            assert_eq!(
                std::fs::metadata(&backup).unwrap().modified().unwrap(),
                backup_modified
            );
            assert!(second_lines.is_empty(), "{second_lines:#?}");
        }
    }

    mod default_row_api {
        use super::*;
        use baude_core::repository::RepositoryKey;

        /// One real repository behind a persisting daemon. Fields drop in
        /// declaration order, so the root directory goes last, after the
        /// redirects and the manager.
        pub(super) struct DefaultRowFixture {
            pub(super) app: Router,
            pub(super) shared: Shared,
            pub(super) topology: baude_core::testing::DefaultRowRepo,
            pub(super) workspace: Workspace,
            pub(super) _repo: FixtureRepo,
            pub(super) root: FixtureRoot,
        }

        impl Drop for DefaultRowFixture {
            fn drop(&mut self) {
                removal_teardown(&self.shared, &self.root);
            }
        }

        impl DefaultRowFixture {
            /// The main checkout, as discovery reports it.
            pub(super) fn clone_path(&self) -> PathBuf {
                self.topology.clone.clone()
            }
        }

        /// Build `build`'s repository under a fresh isolated root and the
        /// literal `claude` workspace, then a persisting daemon over it. No
        /// session is admitted yet.
        pub(super) fn default_row_fixture_with(
            label: &str,
            build: impl FnOnce(&Path) -> baude_core::testing::DefaultRowRepo,
        ) -> DefaultRowFixture {
            let root = removal_root(label);
            let redirect = baude_core::testing::TestRedirect::new(&root);
            let identity = baude_core::workspace::override_for_test(
                &baude_core::persist::Config {
                    workspace: Some("claude".to_string()),
                    ..baude_core::persist::Config::default()
                },
                None,
            );
            let topology = build(&root);
            let repo = FixtureRepo {
                repo: topology.clone.clone(),
                _identity: identity,
                _redirect: redirect,
            };
            let (workspace, shared, app) = removal_daemon(&root);
            DefaultRowFixture {
                app,
                shared,
                topology,
                workspace,
                _repo: repo,
                root,
            }
        }

        /// A real clone on `main` with `origin/HEAD` recorded.
        pub(super) fn default_row_fixture(label: &str) -> DefaultRowFixture {
            default_row_fixture_with(label, baude_core::testing::default_row_clone)
        }

        /// The only repository parent `GET /rows` serves.
        pub(super) async fn only_repository(app: &Router) -> serde_json::Value {
            let rows = rows_body(app).await;
            let repositories = rows["repositories"].as_array().unwrap();
            assert_eq!(repositories.len(), 1, "{rows}");
            repositories[0].clone()
        }

        /// The checkout entry of `parent` whose key is `key`.
        pub(super) fn checkout_entry(
            parent: &serde_json::Value,
            key: CheckoutKey,
        ) -> serde_json::Value {
            parent["checkouts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["checkout_key"] == key.get())
                .cloned()
                .unwrap_or_else(|| panic!("no checkout {} in {parent}", key.get()))
        }

        /// The `GET /sessions` entry whose id is `id`.
        pub(super) async fn session_entry(app: &Router, id: u64) -> serde_json::Value {
            let response = app.clone().oneshot(get("/sessions")).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let sessions = body_json(response).await;
            sessions
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["id"] == id)
                .cloned()
                .unwrap_or_else(|| panic!("no session {id}: {sessions}"))
        }

        /// One daemon default-row poll pass, as the poll thread runs it.
        pub(super) fn poll(shared: &Shared) -> usize {
            crate::manager::poll_default_rows(shared)
        }

        /// PIN-01, PIN-02, PIN-05 tracer: a real `git switch` in a
        /// daemon-admitted main checkout moves the default in `GET /rows`
        /// after one unlocked poll pass, the running session kept and no
        /// worktree created.
        #[tokio::test]
        async fn default_row_rows_follow_a_main_checkout_switch() {
            let fixture = default_row_fixture("default-follow");
            let clone = fixture.clone_path();
            let (id, key, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            // The admission transition is Task 2's; one pass establishes it here.
            poll(&fixture.shared);

            let parent = only_repository(&fixture.app).await;
            let entry = checkout_entry(&parent, key);
            assert_eq!(entry["role"], "primary_default", "{parent}");
            assert_eq!(
                parent["default"],
                serde_json::json!({
                    "state": "checkout",
                    "checkout_key": key.get(),
                    "branch": "main",
                    "path": clone.display().to_string(),
                    "reason": null,
                }),
                "{parent}"
            );

            git(&clone, &["switch", "-q", "-c", "feature"]);
            let porcelain = baude_core::testing::worktree_porcelain(&clone);
            assert_eq!(poll(&fixture.shared), 1, "one pass applies the switch");

            let parent = only_repository(&fixture.app).await;
            let entry = checkout_entry(&parent, key);
            assert_eq!(entry["role"], "main", "{parent}");
            assert_eq!(entry["branch"], "feature", "{parent}");
            assert_eq!(entry["session_id"], id, "{parent}");
            assert_eq!(parent["default"]["state"], "not_created", "{parent}");
            assert_eq!(parent["default"]["branch"], "main", "{parent}");
            assert_eq!(parent["default"]["checkout_key"], serde_json::Value::Null);
            assert_eq!(session_entry(&fixture.app, id).await["branch"], "feature");
            assert_eq!(
                baude_core::testing::worktree_porcelain(&clone),
                porcelain,
                "no worktree was created"
            );
            assert_eq!(poll(&fixture.shared), 0, "nothing changed since the pass");
        }

        /// Each `worktree` block of `git worktree list --porcelain` as its
        /// path and its `branch` line, None when detached.
        fn porcelain_worktrees(porcelain: &str) -> Vec<(String, Option<String>)> {
            porcelain
                .split("\n\n")
                .filter_map(|block| {
                    let mut path = None;
                    let mut branch = None;
                    for line in block.lines() {
                        if let Some(rest) = line.strip_prefix("worktree ") {
                            path = Some(rest.to_string());
                        } else if let Some(rest) = line.strip_prefix("branch ") {
                            branch = Some(rest.to_string());
                        }
                    }
                    path.map(|path| (path, branch))
                })
                .collect()
        }

        /// Criterion 1, PIN-05 carried, on the `git init` shape: a repository
        /// pushed with `push -u` and no `refs/remotes/origin/HEAD` walks every
        /// pinning transition through the daemon's poll. After each step
        /// `GET /rows`, the saved row's role and branch read from disk, the
        /// worktree porcelain and every ref agree.
        #[tokio::test]
        async fn e2e_daemon_pinning_walk_on_an_init_repository() {
            use baude_core::repository::CheckoutRole;
            use baude_core::testing::{branch_heads, worktree_porcelain};

            let fixture = default_row_fixture_with(
                "e2e-daemon-walk-init",
                baude_core::testing::default_row_pushed,
            );
            let main = fixture.clone_path();
            let refs = branch_heads(&main);
            assert!(
                !refs
                    .lines()
                    .any(|line| line.starts_with("refs/remotes/origin/HEAD ")),
                "the pushed shape records no origin/HEAD: {refs}"
            );

            // P1: the main checkout on main is the default.
            let (_id, main_key, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &main, None).await;
            poll(&fixture.shared);
            let parent = only_repository(&fixture.app).await;
            let entry = checkout_entry(&parent, main_key);
            assert_eq!(entry["role"], "primary_default", "{parent}");
            assert_eq!(entry["branch"], "main", "{parent}");
            assert_eq!(parent["default"]["state"], "checkout", "{parent}");
            assert_eq!(
                parent["default"]["checkout_key"],
                main_key.get(),
                "{parent}"
            );
            assert_eq!(parent["default"]["branch"], "main", "{parent}");
            let saved = saved_checkout(&fixture, main_key);
            assert_eq!(saved.role, CheckoutRole::PrimaryDefault);
            assert_eq!(saved.observed_branch.as_deref(), Some("refs/heads/main"));
            let porcelain = worktree_porcelain(&main);
            assert_eq!(porcelain_worktrees(&porcelain).len(), 1, "{porcelain}");

            // P2: a switch off the default leaves the default not created.
            git(&main, &["switch", "-q", "-c", "feature"]);
            let porcelain = worktree_porcelain(&main);
            let heads = branch_heads(&main);
            assert_eq!(poll(&fixture.shared), 1, "P2: one pass applies the switch");
            let parent = only_repository(&fixture.app).await;
            let entry = checkout_entry(&parent, main_key);
            assert_eq!(entry["role"], "main", "{parent}");
            assert_eq!(entry["branch"], "feature", "{parent}");
            assert_eq!(parent["default"]["state"], "not_created", "{parent}");
            assert_eq!(parent["default"]["branch"], "main", "{parent}");
            let saved = saved_checkout(&fixture, main_key);
            assert_eq!(saved.role, CheckoutRole::Main);
            assert_eq!(saved.observed_branch.as_deref(), Some("refs/heads/feature"));
            assert_eq!(worktree_porcelain(&main), porcelain, "P2: the poll");
            assert_eq!(branch_heads(&main), heads, "P2: the poll");

            // Back: switching to main makes it the default again.
            git(&main, &["switch", "-q", "main"]);
            let porcelain = worktree_porcelain(&main);
            let heads = branch_heads(&main);
            assert_eq!(
                poll(&fixture.shared),
                1,
                "Back: one pass applies the switch"
            );
            let parent = only_repository(&fixture.app).await;
            let entry = checkout_entry(&parent, main_key);
            assert_eq!(entry["role"], "primary_default", "{parent}");
            assert_eq!(entry["branch"], "main", "{parent}");
            assert_eq!(parent["default"]["state"], "checkout", "{parent}");
            assert_eq!(
                parent["default"]["checkout_key"],
                main_key.get(),
                "{parent}"
            );
            let saved = saved_checkout(&fixture, main_key);
            assert_eq!(saved.role, CheckoutRole::PrimaryDefault);
            assert_eq!(saved.observed_branch.as_deref(), Some("refs/heads/main"));
            assert_eq!(worktree_porcelain(&main), porcelain, "Back: the poll");
            assert_eq!(branch_heads(&main), heads, "Back: the poll");

            // P2c: off the default again, a session on main makes a
            // baude-made default worktree.
            git(&main, &["switch", "-q", "feature"]);
            assert_eq!(poll(&fixture.shared), 1, "P2c: one pass applies the switch");
            let porcelain = worktree_porcelain(&main);
            let heads = branch_heads(&main);
            let (_made_id, made_key, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &main, Some("main")).await;
            let parent = only_repository(&fixture.app).await;
            let entry = checkout_entry(&parent, made_key);
            assert_eq!(entry["role"], "primary_default", "{parent}");
            assert_eq!(entry["branch"], "main", "{parent}");
            assert_eq!(entry["managed_by_baude"], true, "{parent}");
            assert_eq!(parent["default"]["state"], "checkout", "{parent}");
            assert_eq!(
                parent["default"]["checkout_key"],
                made_key.get(),
                "{parent}"
            );
            assert_eq!(
                checkout_entry(&parent, main_key)["role"],
                "main",
                "{parent}"
            );
            let saved = saved_checkout(&fixture, made_key);
            assert_eq!(saved.role, CheckoutRole::PrimaryDefault);
            assert!(saved.managed_by_baude);
            assert_eq!(saved.observed_branch.as_deref(), Some("refs/heads/main"));
            let before = porcelain_worktrees(&porcelain);
            let after_porcelain = worktree_porcelain(&main);
            let after = porcelain_worktrees(&after_porcelain);
            assert_eq!(after.len(), before.len() + 1, "{after_porcelain}");
            let added: Vec<_> = after
                .iter()
                .filter(|worktree| !before.contains(worktree))
                .collect();
            assert_eq!(
                added,
                vec![&(
                    saved.observed_path.to_path_buf().display().to_string(),
                    Some("refs/heads/main".to_string())
                )],
                "{after_porcelain}"
            );
            assert_eq!(
                branch_heads(&main),
                heads,
                "P2c: the admission created or moved no ref"
            );
            let made_path = saved.observed_path.to_path_buf();

            // P3: a switch inside the baude-made default makes it a managed
            // branch row; the default is not created again.
            git(&made_path, &["switch", "-q", "-c", "other"]);
            let porcelain = worktree_porcelain(&main);
            let heads = branch_heads(&main);
            assert_eq!(poll(&fixture.shared), 1, "P3: one pass applies the switch");
            let parent = only_repository(&fixture.app).await;
            let entry = checkout_entry(&parent, made_key);
            assert_eq!(entry["role"], "managed_branch", "{parent}");
            assert_eq!(entry["branch"], "other", "{parent}");
            assert_eq!(entry["managed_by_baude"], true, "{parent}");
            assert_eq!(parent["default"]["state"], "not_created", "{parent}");
            assert_eq!(parent["default"]["branch"], "main", "{parent}");
            let saved = saved_checkout(&fixture, made_key);
            assert_eq!(saved.role, CheckoutRole::ManagedBranch);
            assert_eq!(saved.observed_branch.as_deref(), Some("refs/heads/other"));
            let saved_main = saved_checkout(&fixture, main_key);
            assert_eq!(saved_main.role, CheckoutRole::Main);
            assert_eq!(
                saved_main.observed_branch.as_deref(),
                Some("refs/heads/feature")
            );
            assert_eq!(worktree_porcelain(&main), porcelain, "P3: the poll");
            assert_eq!(branch_heads(&main), heads, "P3: the poll");
            assert_eq!(
                poll(&fixture.shared),
                0,
                "P3: nothing changed since the pass"
            );
        }

        /// The repository key of a `GET /rows` parent entry.
        pub(super) fn repository_key(parent: &serde_json::Value) -> RepositoryKey {
            serde_json::from_value(parent["repository_key"].clone()).unwrap()
        }

        /// The checkout entry of `parent` whose path is `path`, if any.
        pub(super) fn checkout_at(
            parent: &serde_json::Value,
            path: &Path,
        ) -> Option<serde_json::Value> {
            let path = path.display().to_string();
            parent["checkouts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["path"] == path.as_str())
                .cloned()
        }

        /// A checkout key read from a `GET /rows` entry.
        pub(super) fn key_of(entry: &serde_json::Value) -> CheckoutKey {
            serde_json::from_value(entry["checkout_key"].clone()).unwrap()
        }

        /// The row `key` as the daemon last saved it.
        pub(super) fn saved_checkout(
            fixture: &DefaultRowFixture,
            key: CheckoutKey,
        ) -> baude_core::repository::SavedCheckout {
            let loaded = baude_core::persist::load_for_workspace_strict_at(
                &fixture.root,
                "daemon-state",
                &fixture.workspace,
                |_: &baude_core::persist::SavedSession| -> baude_core::persist::LegacyReconciliation {
                    unreachable!("the daemon writes the current format")
                },
            )
            .expect("the saved state loads");
            let state = match loaded {
                baude_core::persist::LoadOutcome::Current(file) => file.state,
                baude_core::persist::LoadOutcome::Missing => panic!("no saved state"),
                baude_core::persist::LoadOutcome::NeedsDefaultMigration(_) => {
                    panic!("the daemon saves schema 4 once it has migrated")
                }
            };
            state
                .checkouts
                .into_iter()
                .find(|row| row.key == key)
                .unwrap_or_else(|| panic!("no saved checkout {}", key.get()))
        }

        /// One poll pass on its own thread, with this thread's redirects, so
        /// the test can act while it is parked at a test pause.
        pub(super) fn spawn_poll(shared: &Shared) -> std::thread::JoinHandle<usize> {
            let redirects = baude_core::testing::capture();
            let shared = Arc::clone(shared);
            std::thread::spawn(move || {
                let _redirect = baude_core::testing::TestRedirect::install(redirects);
                crate::manager::poll_default_rows(&shared)
            })
        }

        /// End a runtime the way a crashed agent does and wait until the
        /// daemon reports the session exited.
        pub(super) async fn exit_runtime(fixture: &DefaultRowFixture, id: u64, key: CheckoutKey) {
            let report = preview_report(&fixture.app, key).await;
            let pid = previewed_agent_pid(&report, key);
            assert!(Command::new("kill")
                .arg(pid.to_string())
                .status()
                .unwrap()
                .success());
            let deadline = Instant::now() + Duration::from_secs(10);
            while crate::manager::lock(&fixture.shared)
                .info(id)
                .unwrap()
                .status
                != "exited"
            {
                assert!(Instant::now() < deadline, "runtime {pid} never exited");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }

        /// Close session `id` through `DELETE /sessions/{id}`, leaving its row
        /// with no runtime, the state a protection can be stored in.
        pub(super) async fn close_session(app: &Router, id: u64) {
            let response = app
                .clone()
                .oneshot(
                    Request::delete(format!("/sessions/{id}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            assert!(status.is_success(), "close {id}: {status}");
        }

        /// Whether a `default_row_moved` message arrives within `within`.
        pub(super) async fn moved_frame(
            events: &mut EventsBody,
            within: Duration,
        ) -> Option<SseFrame> {
            let deadline = tokio::time::Instant::now() + within;
            loop {
                let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                let frame = next_sse_frame(events, left).await?;
                if frame.event == "default_row_moved" {
                    return Some(frame);
                }
            }
        }

        /// A baude-made default worktree: the main checkout on `feature`,
        /// then `POST /sessions {repo, worktree: "main"}`, which creates a
        /// managed worktree on `main` that the admission transition makes
        /// the repository's `primary_default` row.
        pub(super) struct MadeDefault {
            pub(super) id: u64,
            pub(super) key: CheckoutKey,
            pub(super) path: PathBuf,
            pub(super) fixture: DefaultRowFixture,
        }

        pub(super) async fn baude_made_default(label: &str) -> MadeDefault {
            let fixture = default_row_fixture(label);
            let clone = fixture.clone_path();
            git(&clone, &["switch", "-q", "-c", "feature"]);
            let (id, key, info) =
                admit_removal_session(&fixture.shared, &fixture.app, &clone, Some("main")).await;
            let path = PathBuf::from(info["cwd"].as_str().unwrap());
            let parent = only_repository(&fixture.app).await;
            let entry = checkout_entry(&parent, key);
            assert_eq!(entry["role"], "primary_default", "{parent}");
            assert_eq!(entry["managed_by_baude"], true, "{parent}");
            assert_eq!(parent["default"]["checkout_key"], key.get(), "{parent}");
            MadeDefault {
                id,
                key,
                path,
                fixture,
            }
        }

        /// PIN-02: an existing worktree on the default branch is reused as
        /// the default row with managed_by_baude false; the main checkout on
        /// another branch stays the main row.
        #[tokio::test]
        async fn default_row_rows_reuse_an_existing_worktree_on_default() {
            let fixture = default_row_fixture("default-reuse");
            let clone = fixture.clone_path();
            git(&clone, &["switch", "-q", "-c", "feature"]);
            let wt = fixture.root.join("wt-main");
            git(
                &clone,
                &["worktree", "add", "-q", wt.to_str().unwrap(), "main"],
            );
            let wt = wt.canonicalize().unwrap();
            let (_id, main_key, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;

            let parent = only_repository(&fixture.app).await;
            let adopted = checkout_at(&parent, &wt)
                .unwrap_or_else(|| panic!("the worktree on main is adopted: {parent}"));
            assert_eq!(adopted["role"], "primary_default", "{parent}");
            assert_eq!(adopted["managed_by_baude"], false, "{parent}");
            assert_eq!(parent["default"]["state"], "checkout", "{parent}");
            assert_eq!(parent["default"]["checkout_key"], adopted["checkout_key"]);
            assert_eq!(parent["default"]["path"], wt.display().to_string());
            assert_eq!(parent["default"]["branch"], "main", "{parent}");
            assert_eq!(
                checkout_entry(&parent, main_key)["role"],
                "main",
                "{parent}"
            );
        }

        /// PIN-04: a default held by another workspace's managed worktree is
        /// served held with HeldBranch text and no Git stderr, and no row is
        /// created for that worktree.
        #[tokio::test]
        async fn default_row_rows_held_reason_is_public() {
            let fixture = default_row_fixture("default-held");
            let clone = fixture.clone_path();
            git(&clone, &["switch", "-q", "-c", "feature/work"]);
            // `<managed root>/<active workspace>/probe`, so two levels up is
            // the managed root another workspace's worktrees live under.
            let ours = baude_core::testing::managed_worktree_dir("probe");
            let smoke = ours.parent().unwrap().parent().unwrap().join("smoke");
            let held = smoke.join("repository-1/primary-1");
            std::fs::create_dir_all(held.parent().unwrap()).unwrap();
            git(
                &clone,
                &["worktree", "add", "-q", held.to_str().unwrap(), "main"],
            );
            admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;

            let body = String::from_utf8(rows_bytes(&fixture.app).await).unwrap();
            let parent = only_repository(&fixture.app).await;
            let default = &parent["default"];
            assert_eq!(default["state"], "held", "{parent}");
            assert_eq!(default["branch"], "main", "{parent}");
            assert_eq!(default["checkout_key"], serde_json::Value::Null);
            let reason = default["reason"].as_str().unwrap_or_default();
            assert!(reason.contains("workspace"), "{reason}");
            assert!(!body.contains("fatal:"), "{body}");
            let smoke = smoke.canonicalize().unwrap();
            for entry in parent["checkouts"].as_array().unwrap() {
                assert!(
                    !PathBuf::from(entry["path"].as_str().unwrap()).starts_with(&smoke),
                    "no row points into another workspace: {parent}"
                );
            }
        }

        /// PIN-04: an unresolvable default is served unresolved with
        /// `DefaultBranchUnavailable::public_message()` and no Git stderr.
        #[tokio::test]
        async fn default_row_rows_unresolved_reason_is_public() {
            let fixture = default_row_fixture_with("default-unresolved", |root| {
                let origin = root.join("origin.git");
                let repo = root.join("repo");
                baude_core::testing::pushed_repo(
                    &origin,
                    &repo,
                    &baude_core::testing::CommittedRepo {
                        branch: Some("trunk"),
                        file: "file",
                        contents: b"one",
                        name: "Test",
                        email: "test@example.com",
                        message: "initial",
                    },
                );
                let snapshot = baude_core::git::discover_repository(&repo).unwrap();
                baude_core::testing::DefaultRowRepo {
                    root: root.to_path_buf(),
                    origin,
                    clone: snapshot.main_worktree,
                    common_dir: snapshot.common_dir,
                }
            });
            let clone = fixture.clone_path();
            let expected = baude_core::git::resolve_default_branch(
                &baude_core::git::discover_repository(&clone).unwrap(),
            )
            .expect_err("neither main nor master resolves")
            .public_message();
            admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;

            let body = String::from_utf8(rows_bytes(&fixture.app).await).unwrap();
            let parent = only_repository(&fixture.app).await;
            assert_eq!(parent["default"]["state"], "unresolved", "{parent}");
            assert_eq!(parent["default"]["reason"], expected.as_str(), "{parent}");
            assert_eq!(parent["default"]["branch"], serde_json::Value::Null);
            assert!(
                expected.contains("git remote set-head origin -a"),
                "{expected}"
            );
            assert!(!body.contains("fatal:"), "{body}");
        }

        /// A removed primary recorded in the shared store, with nothing on
        /// the default branch, is served removed.
        #[tokio::test]
        async fn default_row_rows_removed() {
            let fixture = default_row_fixture("default-removed");
            let clone = fixture.clone_path();
            git(&clone, &["switch", "-q", "-c", "feature"]);
            baude_core::suppression::suppress_primary(
                &baude_core::persist::config_dir(),
                &fixture.root.join("old-default"),
                &fixture.topology.common_dir,
                1,
            )
            .unwrap();
            admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;

            let parent = only_repository(&fixture.app).await;
            assert_eq!(parent["default"]["state"], "removed", "{parent}");
        }

        /// Reopen runs the transition first: a restart after a switch in the
        /// default main checkout is accepted with the row as main on the new
        /// branch.
        #[tokio::test]
        async fn default_row_reopen_runs_the_transition() {
            let fixture = default_row_fixture("default-reopen");
            let clone = fixture.clone_path();
            let (id, key, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            let parent = only_repository(&fixture.app).await;
            assert_eq!(checkout_entry(&parent, key)["role"], "primary_default");
            let _reapers = crate::manager::lock(&fixture.shared).runtime_reapers_for_test();
            exit_runtime(&fixture, id, key).await;
            git(&clone, &["switch", "-q", "-c", "changed"]);

            let (status, body) = removal_call(
                &fixture.app,
                &format!("/sessions/{id}/restart"),
                &serde_json::json!({}),
            )
            .await;
            assert_eq!(status, StatusCode::ACCEPTED, "{body}");
            let parent = only_repository(&fixture.app).await;
            assert_eq!(checkout_entry(&parent, key)["role"], "main", "{parent}");
            assert_eq!(
                crate::manager::lock(&fixture.shared).stored_observed_branch_for_test(key),
                Some("refs/heads/changed".to_owned())
            );
        }

        /// A second plain session on a main checkout that is the default
        /// row is stored managed_branch, so the default's later demotion to
        /// main never meets a second main row.
        #[tokio::test]
        async fn default_row_second_plain_session_on_main_keeps_one_main_role() {
            let fixture = default_row_fixture("default-two-plain");
            let clone = fixture.clone_path();
            let (_, first, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            let (_, second, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            let parent = only_repository(&fixture.app).await;
            assert_eq!(checkout_entry(&parent, first)["role"], "primary_default");
            assert_eq!(
                checkout_entry(&parent, second)["role"],
                "managed_branch",
                "{parent}"
            );

            git(&clone, &["switch", "-q", "-c", "x"]);
            assert_eq!(poll(&fixture.shared), 1, "the demotion saved");
            let parent = only_repository(&fixture.app).await;
            let mains = parent["checkouts"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|entry| entry["role"] == "main")
                .count();
            assert_eq!(mains, 1, "{parent}");
            assert!(!crate::manager::lock(&fixture.shared).persistence_dirty);
        }

        /// PIN-05 concurrency: a busy repository is skipped with its default
        /// unchanged, and applied once the reservation is free.
        #[tokio::test]
        async fn default_row_poll_skips_a_busy_repository() {
            let fixture = default_row_fixture("default-busy");
            let clone = fixture.clone_path();
            admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            let parent = only_repository(&fixture.app).await;
            let before = parent["default"].clone();
            assert_eq!(before["state"], "checkout", "{parent}");
            git(&clone, &["switch", "-q", "-c", "feature"]);

            let hold = crate::manager::lock(&fixture.shared)
                .reserve_repository_for_test(repository_key(&parent));
            assert_eq!(poll(&fixture.shared), 0);
            assert_eq!(only_repository(&fixture.app).await["default"], before);
            drop(hold);
            assert_eq!(poll(&fixture.shared), 1);
            assert_eq!(
                only_repository(&fixture.app).await["default"]["state"],
                "not_created"
            );
        }

        /// Review 24 WR-05: the default-row pass has a loop of its own, so a
        /// pass stuck in its Git work, here parked after its gather the way
        /// a hung `git` would hold it, leaves the metadata loop that drives
        /// session status and push notifications running.
        #[tokio::test]
        async fn default_row_parked_pass_leaves_the_metadata_loop_running() {
            use std::sync::atomic::{AtomicBool, Ordering};
            let fixture = default_row_fixture("default-own-loop");
            let clone = fixture.clone_path();
            admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            // A switch makes the repository due for the next pass.
            git(&clone, &["switch", "-q", "-c", "feature"]);
            let pause = crate::manager::lock(&fixture.shared)
                .pause_default_poll_for_test(crate::manager::DefaultPollPoint::Gathered);
            let running = Arc::new(AtomicBool::new(true));
            let push_state: crate::push::SharedPush = Arc::new(std::sync::Mutex::new(
                crate::push::PushState::load(false).expect("push state"),
            ));
            let spawn_loop = |body: Box<dyn FnOnce() + Send>| {
                let redirects = baude_core::testing::capture();
                std::thread::spawn(move || {
                    let _redirect = baude_core::testing::TestRedirect::install(redirects);
                    body();
                })
            };
            let polls = || crate::manager::lock(&fixture.shared).meta_polls_for_test();
            // The metadata loop starts first, so a pass it ran itself would
            // be the one to park.
            let meta_loop = {
                let shared = Arc::clone(&fixture.shared);
                let running = Arc::clone(&running);
                let push_state = Arc::clone(&push_state);
                spawn_loop(Box::new(move || {
                    crate::meta_poll_loop(&shared, &push_state, &running)
                }))
            };
            let deadline = Instant::now() + Duration::from_secs(10);
            while pause.entered() == 0 && polls() < 2 && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let default_loop = {
                let shared = Arc::clone(&fixture.shared);
                let running = Arc::clone(&running);
                spawn_loop(Box::new(move || {
                    crate::default_row_poll_loop(&shared, &running)
                }))
            };
            assert!(
                pause.wait_entered(1, Duration::from_secs(10)),
                "a default-row pass parks after its gather"
            );
            let before = polls();
            let deadline = Instant::now() + Duration::from_secs(6);
            while polls() < before + 2 && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let during = polls();
            running.store(false, Ordering::Relaxed);
            pause.release();
            default_loop.join().unwrap();
            meta_loop.join().unwrap();

            assert!(
                during >= before + 2,
                "the metadata loop kept polling while the default-row pass was parked: \
                 {before} then {during}"
            );
            assert_eq!(
                only_repository(&fixture.app).await["default"]["state"],
                "not_created",
                "the released pass applied the switch"
            );
        }

        /// Review 24 WR-03, replacing the 24-06 rule that refused it busy: a
        /// removal confirmed while a pass is parked between its gather and
        /// its commit succeeds at once, because the pass holds no
        /// reservation across its Git work. The pass then sees that the
        /// repository was reserved since its gather and discards its facts,
        /// so facts read before the removal never undo it, and the next pass
        /// serves exactly removed.
        #[tokio::test]
        async fn default_row_paused_poll_lets_a_removal_through_and_discards_its_facts() {
            let fixture = default_row_fixture("default-paused-removal");
            let clone = fixture.clone_path();
            git(&clone, &["switch", "-q", "-c", "feature"]);
            let wt = fixture.root.join("wt-user");
            git(
                &clone,
                &["worktree", "add", "-q", wt.to_str().unwrap(), "main"],
            );
            let wt = wt.canonicalize().unwrap();
            admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            let parent = only_repository(&fixture.app).await;
            let adopted = checkout_at(&parent, &wt)
                .unwrap_or_else(|| panic!("the user's worktree is adopted: {parent}"));
            assert_eq!(adopted["role"], "primary_default", "{parent}");
            let key = key_of(&adopted);
            git(&wt, &["switch", "-q", "-c", "other"]);
            git(&wt, &["switch", "-q", "main"]);

            let pause = crate::manager::lock(&fixture.shared)
                .pause_default_poll_for_test(crate::manager::DefaultPollPoint::Gathered);
            let pass = spawn_poll(&fixture.shared);
            assert!(
                pause.wait_entered(1, Duration::from_secs(10)),
                "the pass parks after its gather"
            );
            let report = preview_report(&fixture.app, key).await;
            let (status, body) = removal_call(&fixture.app, "/removals", &report).await;
            pause.release();
            let applied = pass.join().unwrap();
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(
                applied, 0,
                "the pass discarded facts read before the removal"
            );
            assert!(wt.is_dir(), "the user's directory is kept");

            assert_eq!(poll(&fixture.shared), 1);
            let parent = only_repository(&fixture.app).await;
            assert_eq!(parent["default"]["state"], "removed", "{parent}");
            assert!(checkout_at(&parent, &wt).is_none(), "{parent}");
            assert_eq!(
                baude_core::suppression::removed_primary(
                    &baude_core::persist::config_dir(),
                    &fixture.topology.common_dir
                )
                .map(|path| path.canonicalize().unwrap_or(path)),
                Some(wt.clone())
            );
        }

        /// Review 24 iteration 2 WR-03: a repository removed while a pass is
        /// parked after its gather makes the pass's staging fail. That
        /// failure follows the same generation rule as a commit, so it
        /// records no failure memo, logs nothing, and leaves no cache entry
        /// for the repository that is gone.
        #[tokio::test]
        async fn default_row_paused_poll_leaves_no_entry_for_a_repository_removed_after_its_gather()
        {
            let fixture = default_row_fixture("default-paused-repo-staged");
            let clone = fixture.clone_path();
            let (id, _, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            let repository = repository_key_of_session(&fixture.app, id).await;
            // A switch makes the repository due for the parked pass.
            git(&clone, &["switch", "-q", "-c", "feature"]);

            let pause = crate::manager::lock(&fixture.shared)
                .pause_default_poll_for_test(crate::manager::DefaultPollPoint::Gathered);
            let pass = spawn_poll(&fixture.shared);
            assert!(
                pause.wait_entered(1, Duration::from_secs(10)),
                "the pass parks after its gather"
            );
            let target = serde_json::json!({ "repository": repository.get() });
            let report = preview_target(&fixture.app, &target).await;
            let (status, body) = removal_call(&fixture.app, "/removals", &report).await;
            pause.release();
            let applied = pass.join().unwrap();

            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(applied, 0);
            let manager = crate::manager::lock(&fixture.shared);
            assert_eq!(
                manager.default_checked_at_for_test(repository),
                None,
                "no cache entry for a removed repository"
            );
            assert_eq!(manager.default_row_log_for_test(), Vec::<String>::new());
        }

        /// Review 24 iteration 2 WR-03: the same for a gather that fails
        /// because the user removed the repository from baude and deleted
        /// its folder while the pass was about to read it.
        #[tokio::test]
        async fn default_row_paused_poll_leaves_no_entry_for_a_repository_removed_during_its_gather(
        ) {
            let fixture = default_row_fixture("default-paused-repo-gathering");
            let clone = fixture.clone_path();
            let (id, _, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            let repository = repository_key_of_session(&fixture.app, id).await;
            git(&clone, &["switch", "-q", "-c", "feature"]);

            let pause = crate::manager::lock(&fixture.shared)
                .pause_default_poll_for_test(crate::manager::DefaultPollPoint::Gathering);
            let pass = spawn_poll(&fixture.shared);
            assert!(
                pause.wait_entered(1, Duration::from_secs(10)),
                "the pass parks before its gather"
            );
            let target = serde_json::json!({ "repository": repository.get() });
            let report = preview_target(&fixture.app, &target).await;
            let (status, body) = removal_call(&fixture.app, "/removals", &report).await;
            std::fs::remove_dir_all(&clone).expect("the user deletes the folder");
            pause.release();
            let applied = pass.join().unwrap();

            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(applied, 0);
            let manager = crate::manager::lock(&fixture.shared);
            assert_eq!(
                manager.default_checked_at_for_test(repository),
                None,
                "no cache entry for a removed repository"
            );
            assert_eq!(manager.default_row_log_for_test(), Vec::<String>::new());
        }

        /// Review 24 iteration 2 WR-03: a pass whose gather fails after a
        /// removal committed in the repository during it, here because the
        /// user was moving the repository's folder at that moment, records
        /// no failure memo over the removal's due mark. The next pass
        /// gathers afresh instead of trusting the entry for another 30 s.
        #[tokio::test]
        async fn default_row_paused_poll_failure_keeps_the_due_mark_of_a_removal_during_its_gather()
        {
            let fixture = default_row_fixture("default-paused-failure-due");
            let clone = fixture.clone_path();
            let (id, _, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            let repository = repository_key_of_session(&fixture.app, id).await;
            let topic = fixture.root.join("wt-topic");
            git(
                &clone,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    "topic",
                    topic.to_str().unwrap(),
                ],
            );
            let (_, topic_key, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &topic, None).await;
            // The recheck interval passes, so the next pass is due.
            crate::manager::lock(&fixture.shared)
                .age_default_row_for_test(repository, baude_core::default_row::DEFAULT_RECHECK_MS);

            let pause = crate::manager::lock(&fixture.shared)
                .pause_default_poll_for_test(crate::manager::DefaultPollPoint::Gathering);
            let pass = spawn_poll(&fixture.shared);
            assert!(
                pause.wait_entered(1, Duration::from_secs(10)),
                "the pass parks before its gather"
            );
            let report = preview_report(&fixture.app, topic_key).await;
            let (status, body) = removal_call(&fixture.app, "/removals", &report).await;
            let due = crate::manager::lock(&fixture.shared).default_checked_at_for_test(repository);
            let moved = fixture.root.join("clone-moving");
            std::fs::rename(&clone, &moved).expect("the user moves the folder");
            pause.release();
            let applied = pass.join().unwrap();
            std::fs::rename(&moved, &clone).expect("and moves it back");

            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(due, Some(0), "the removal made the entry due");
            assert_eq!(applied, 0);
            let manager = crate::manager::lock(&fixture.shared);
            assert_eq!(
                manager.default_checked_at_for_test(repository),
                Some(0),
                "the failed pass left the entry due"
            );
            assert_eq!(manager.default_row_log_for_test(), Vec::<String>::new());
        }

        /// Review 24 WR-03: background housekeeping never refuses a user. A
        /// `POST /sessions` for a repository whose pass is parked in its Git
        /// work is admitted at once, and the pass, which saw the repository
        /// reserved since its gather, commits nothing over the admission.
        #[tokio::test]
        async fn default_row_paused_poll_lets_a_new_session_in() {
            let fixture = default_row_fixture("default-paused-session");
            let clone = fixture.clone_path();
            let (main_id, main_key, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            // A switch makes the repository due for the parked pass.
            git(&clone, &["switch", "-q", "-c", "feature"]);

            let pause = crate::manager::lock(&fixture.shared)
                .pause_default_poll_for_test(crate::manager::DefaultPollPoint::Gathered);
            let pass = spawn_poll(&fixture.shared);
            assert!(
                pause.wait_entered(1, Duration::from_secs(10)),
                "the pass parks after its gather"
            );
            let body = serde_json::json!({ "repo": clone, "worktree": "topic" });
            let response = fixture
                .app
                .clone()
                .oneshot(post_json("/sessions", &body.to_string()))
                .await
                .unwrap();
            let status = response.status();
            let text = String::from_utf8(
                response
                    .into_body()
                    .collect()
                    .await
                    .unwrap()
                    .to_bytes()
                    .to_vec(),
            )
            .unwrap();
            pause.release();
            let applied = pass.join().unwrap();

            assert_eq!(status, StatusCode::CREATED, "{text}");
            assert_eq!(
                applied, 0,
                "the pass discarded facts read before the admission"
            );
            let info: serde_json::Value = serde_json::from_str(&text).unwrap();
            let topic_id = info["id"].as_u64().unwrap();
            let topic_key = crate::manager::lock(&fixture.shared)
                .checkout_key_for_runtime_for_test(topic_id)
                .expect("the new session has a row");
            poll(&fixture.shared);
            let parent = only_repository(&fixture.app).await;
            let main = checkout_entry(&parent, main_key);
            assert_eq!(main["role"], "main", "{parent}");
            assert_eq!(main["branch"], "feature", "{parent}");
            assert_eq!(main["session_id"], main_id, "{parent}");
            assert_eq!(checkout_entry(&parent, topic_key)["branch"], "topic");
            assert_eq!(parent["default"]["state"], "not_created", "{parent}");
            assert_eq!(parent["default"]["branch"], "main", "{parent}");
        }

        /// Review 24-06 cycle 2 HIGH: a main folder that now holds another
        /// repository's worktree applies nothing, is logged once, and a
        /// second pass with the same fingerprint gathers nothing.
        #[tokio::test]
        async fn default_row_poll_ignores_a_main_folder_from_another_repository() {
            let fixture = default_row_fixture("default-foreign-main");
            let clone = fixture.clone_path();
            admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            let before = only_repository(&fixture.app).await;
            let repository = repository_key(&before);
            std::fs::rename(&clone, fixture.root.join("clone-aside")).unwrap();
            let unrelated = fixture.root.join("unrelated");
            baude_core::testing::committed_repo(&unrelated, &FIXTURE_REPO);
            git(
                &unrelated,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    "elsewhere",
                    clone.to_str().unwrap(),
                ],
            );

            assert_eq!(poll(&fixture.shared), 0);
            let after = only_repository(&fixture.app).await;
            assert_eq!(after["checkouts"], before["checkouts"]);
            assert_eq!(after["default"], before["default"]);
            let (log, checked) = {
                let manager = crate::manager::lock(&fixture.shared);
                (
                    manager.default_row_log_for_test(),
                    manager.default_checked_at_for_test(repository),
                )
            };
            assert_eq!(
                log.iter()
                    .filter(|line| line.contains("repository identity changed"))
                    .count(),
                1,
                "{log:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
            assert_eq!(poll(&fixture.shared), 0);
            let manager = crate::manager::lock(&fixture.shared);
            assert_eq!(manager.default_checked_at_for_test(repository), checked);
            assert_eq!(manager.default_row_log_for_test(), log);
        }

        /// Reviews 24-06 cycles 2 and 3 HIGH: a linked demotion whose save
        /// fails before replacement publishes nothing; the next pass applies it.
        #[tokio::test]
        async fn default_row_poll_save_failure_publishes_nothing() {
            let made = baude_made_default("default-save-fails").await;
            let fixture = &made.fixture;
            let mut events = open_events(&fixture.app).await;
            git(&made.path, &["switch", "-q", "-c", "other"]);
            crate::manager::lock(&fixture.shared).fail_saves_after_for_test(
                0,
                1,
                baude_core::persist::AtomicFailure::Rename,
            );

            assert_eq!(poll(&fixture.shared), 0, "the failed save applied nothing");
            let parent = only_repository(&fixture.app).await;
            let entry = checkout_entry(&parent, made.key);
            assert_eq!(entry["role"], "primary_default", "{parent}");
            assert_eq!(entry["branch"], "main", "{parent}");
            assert_eq!(parent["default"]["state"], "checkout", "{parent}");
            assert_eq!(parent["default"]["checkout_key"], made.key.get());
            assert!(moved_frame(&mut events, Duration::from_millis(500))
                .await
                .is_none());

            assert_eq!(poll(&fixture.shared), 1, "the next pass applies it");
            let parent = only_repository(&fixture.app).await;
            assert_eq!(checkout_entry(&parent, made.key)["role"], "managed_branch");
            let frame = moved_frame(&mut events, Duration::from_secs(5))
                .await
                .expect("the applied demotion publishes its event");
            assert_eq!(moved_json(&frame)["checkout_key"], made.key.get());
            assert!(
                moved_frame(&mut events, Duration::from_millis(300))
                    .await
                    .is_none(),
                "exactly one event"
            );
        }

        /// Review 24-06 cycle 3 HIGH: while a pass verifies a protected row
        /// with the lock released, GET /rows serves the old rows; the
        /// demotion and its lift land together in one save.
        #[tokio::test]
        async fn default_row_poll_paused_during_verification_serves_the_old_rows() {
            let made = baude_made_default("default-paused-verify").await;
            let fixture = &made.fixture;
            close_session(&fixture.app, made.id).await;
            git(&made.path, &["switch", "-q", "-c", "other"]);
            crate::manager::lock(&fixture.shared).protect_checkout_for_test(made.key);
            assert!(matches!(
                saved_checkout(fixture, made.key).lifecycle(),
                baude_core::repository::CheckoutLifecycle::Protected(_)
            ));
            let mut events = open_events(&fixture.app).await;

            let pause = crate::manager::lock(&fixture.shared)
                .pause_default_poll_for_test(crate::manager::DefaultPollPoint::Verifying);
            let pass = spawn_poll(&fixture.shared);
            assert!(
                pause.wait_entered(1, Duration::from_secs(10)),
                "the pass parks while it verifies"
            );
            let during = only_repository(&fixture.app).await;
            let frame = moved_frame(&mut events, Duration::from_millis(300)).await;
            pause.release();
            assert_eq!(pass.join().unwrap(), 1);
            let after = moved_frame(&mut events, Duration::from_secs(5)).await;

            let entry = checkout_entry(&during, made.key);
            assert_eq!(entry["role"], "primary_default", "{during}");
            assert_eq!(entry["branch"], "main", "{during}");
            assert!(frame.is_none(), "no event while verifying: {frame:?}");
            let after = after.expect("one event after the one save");
            assert_eq!(moved_json(&after)["checkout_key"], made.key.get());
            let parent = only_repository(&fixture.app).await;
            let entry = checkout_entry(&parent, made.key);
            assert_eq!(entry["role"], "managed_branch", "{parent}");
            assert_eq!(entry["branch"], "other", "{parent}");
            let saved = saved_checkout(fixture, made.key);
            assert_eq!(
                saved.role,
                baude_core::repository::CheckoutRole::ManagedBranch
            );
            assert_eq!(
                saved.lifecycle(),
                &baude_core::repository::CheckoutLifecycle::Inactive
            );
        }

        /// Review 24-02 cycle 2 HIGH through the daemon: a demoted row's
        /// stale protection is lifted by the pass's verified re-check; a
        /// folder replaced by an unrelated repository stays protected.
        #[tokio::test]
        async fn default_row_poll_lifts_a_stale_protection_on_a_demoted_row() {
            for replaced in [false, true] {
                let label = if replaced {
                    "default-lift-identity"
                } else {
                    "default-lift-branch"
                };
                let made = baude_made_default(label).await;
                let fixture = &made.fixture;
                close_session(&fixture.app, made.id).await;
                git(&made.path, &["switch", "-q", "-c", "other"]);
                if replaced {
                    std::fs::remove_dir_all(&made.path).unwrap();
                    baude_core::testing::committed_repo(
                        &made.path,
                        &baude_core::testing::CommittedRepo {
                            branch: Some("other"),
                            file: "file",
                            contents: b"unrelated",
                            name: "Test",
                            email: "test@example.com",
                            message: "unrelated",
                        },
                    );
                }
                crate::manager::lock(&fixture.shared).protect_checkout_for_test(made.key);
                assert!(
                    matches!(
                        saved_checkout(fixture, made.key).lifecycle(),
                        baude_core::repository::CheckoutLifecycle::Protected(_)
                    ),
                    "{label}: the fixture protects the row first"
                );

                assert_eq!(poll(&fixture.shared), 1, "{label}");
                let saved = saved_checkout(fixture, made.key);
                assert_eq!(
                    saved.role,
                    baude_core::repository::CheckoutRole::ManagedBranch,
                    "{label}"
                );
                if replaced {
                    assert!(
                        matches!(
                            saved.lifecycle(),
                            baude_core::repository::CheckoutLifecycle::Protected(_)
                        ),
                        "{label}: {:?}",
                        saved.lifecycle()
                    );
                } else {
                    assert_eq!(
                        saved.lifecycle(),
                        &baude_core::repository::CheckoutLifecycle::Inactive,
                        "{label}"
                    );
                }
            }
        }

        /// Review 24-04 cycle 2 HIGH, applied to the daemon: a removal sent
        /// after a switch and before the next pass rechecks, answers drift,
        /// and then removes the row by its current role without writing a
        /// removed primary.
        #[tokio::test]
        async fn default_row_removal_after_a_switch_without_a_poll_rechecks() {
            let made = baude_made_default("default-removal-recheck").await;
            let fixture = &made.fixture;
            let report = preview_report(&fixture.app, made.key).await;
            git(&made.path, &["switch", "-q", "-c", "other"]);

            let (status, body) = removal_call(&fixture.app, "/removals", &report).await;
            assert_eq!(status, StatusCode::CONFLICT, "drift: {body}");
            let parent = only_repository(&fixture.app).await;
            assert_eq!(checkout_entry(&parent, made.key)["role"], "managed_branch");

            let report = preview_report(&fixture.app, made.key).await;
            let (status, body) = removal_call(&fixture.app, "/removals", &report).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(!made.path.exists(), "the managed directory is deleted");
            assert!(git_read(
                &fixture.clone_path(),
                &["rev-parse", "-q", "--verify", "refs/heads/other"]
            )
            .is_some());
            assert_eq!(
                baude_core::suppression::removed_primary(
                    &baude_core::persist::config_dir(),
                    &fixture.topology.common_dir
                ),
                None
            );
            poll(&fixture.shared);
            assert_eq!(
                only_repository(&fixture.app).await["default"]["state"],
                "not_created"
            );
        }

        /// Review 24 WR-01: a poll that makes the previewed row the default
        /// again between preview and confirm, here after an agent switched
        /// the ex-default worktree back to main, answers drift: the run
        /// would record a removed primary the preview never promised. The
        /// fresh preview's confirm then writes it.
        #[tokio::test]
        async fn default_row_removal_after_a_poll_made_the_row_the_default_again_rechecks() {
            let made = baude_made_default("default-removal-promoted").await;
            let fixture = &made.fixture;
            git(&made.path, &["switch", "-q", "-c", "other"]);
            poll(&fixture.shared);
            let parent = only_repository(&fixture.app).await;
            assert_eq!(checkout_entry(&parent, made.key)["role"], "managed_branch");
            let report = preview_report(&fixture.app, made.key).await;
            // Git allows it: the default is not created, so main is free.
            git(&made.path, &["switch", "-q", "main"]);
            poll(&fixture.shared);
            let parent = only_repository(&fixture.app).await;
            assert_eq!(checkout_entry(&parent, made.key)["role"], "primary_default");

            let (status, body) = removal_call(&fixture.app, "/removals", &report).await;
            assert_eq!(status, StatusCode::CONFLICT, "drift: {body}");
            // The fresh report a client redraws names the default it now
            // removes, which is what its confirmation shows.
            let fresh: baude_core::removal::RemovalReport =
                serde_json::from_str(&body).expect("a 409 body is a report");
            assert_eq!(
                fresh.primary_suppressed,
                vec![baude_core::removal::RowKey::Checkout(made.key)]
            );
            let previewed: baude_core::removal::RemovalReport =
                serde_json::from_value(report.clone()).expect("the preview is a report");
            assert_eq!(
                fresh.recheck_notice(&previewed),
                baude_core::removal::RECHECK_NOW_DEFAULT_NOTICE
            );
            assert!(made.path.is_dir(), "nothing deleted");
            let config = baude_core::persist::config_dir();
            assert_eq!(
                baude_core::suppression::removed_primary(&config, &fixture.topology.common_dir),
                None,
                "suppress_primary is not written"
            );

            let report = preview_report(&fixture.app, made.key).await;
            let (status, body) = removal_call(&fixture.app, "/removals", &report).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(!made.path.exists(), "the managed directory is deleted");
            assert!(baude_core::suppression::removed_primary(
                &config,
                &fixture.topology.common_dir
            )
            .is_some());
        }

        /// Review 24-04 cycle 3 HIGH, applied to the daemon: a confirm-time
        /// transition whose save fails before replacement refuses the
        /// removal; nothing is deleted or suppressed.
        #[tokio::test]
        async fn default_row_removal_refused_when_the_transition_save_fails() {
            let made = baude_made_default("default-removal-blocked").await;
            let fixture = &made.fixture;
            let report = preview_report(&fixture.app, made.key).await;
            git(&made.path, &["switch", "-q", "-c", "other"]);
            crate::manager::lock(&fixture.shared).fail_saves_after_for_test(
                0,
                1,
                baude_core::persist::AtomicFailure::Rename,
            );

            let (status, body) = removal_call(&fixture.app, "/removals", &report).await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "blocked: {body}");
            assert!(made.path.is_dir(), "nothing deleted");
            let config = baude_core::persist::config_dir();
            assert!(!baude_core::suppression::is_suppressed(&config, &made.path));
            assert_eq!(
                baude_core::suppression::removed_primary(&config, &fixture.topology.common_dir),
                None
            );
            let parent = only_repository(&fixture.app).await;
            assert_eq!(checkout_entry(&parent, made.key)["role"], "primary_default");

            // Clear the failure: a removal's own save reads the armed failure
            // directly, not through the window.
            crate::manager::lock(&fixture.shared).persist_at_for_test(
                &fixture.root,
                &fixture.workspace,
                None,
            );
            let (status, body) = removal_call(&fixture.app, "/removals", &report).await;
            assert_eq!(
                status,
                StatusCode::CONFLICT,
                "drift after the failure: {body}"
            );
            let report = preview_report(&fixture.app, made.key).await;
            let (status, body) = removal_call(&fixture.app, "/removals", &report).await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }

        /// Review 24 iteration 2 WR-02: once a removal drops the row a held
        /// default retains, GET /rows names no checkout for the default
        /// until the next pass, never the removed row's key or path.
        #[tokio::test]
        async fn default_row_rows_never_serve_a_removed_retained_checkout() {
            let made = baude_made_default("default-retained-removed").await;
            let fixture = &made.fixture;
            let clone = fixture.clone_path();
            git(&clone, &["worktree", "lock", made.path.to_str().unwrap()]);
            poll(&fixture.shared);
            let parent = only_repository(&fixture.app).await;
            assert_eq!(parent["default"]["state"], "held", "{parent}");
            assert_eq!(
                parent["default"]["checkout_key"],
                made.key.get(),
                "{parent}"
            );

            let report = preview_report(&fixture.app, made.key).await;
            let (status, body) = removal_call(&fixture.app, "/removals", &report).await;
            assert_eq!(status, StatusCode::OK, "{body}");

            let parent = only_repository(&fixture.app).await;
            let listed: Vec<u64> = parent["checkouts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|checkout| checkout["checkout_key"].as_u64().unwrap())
                .collect();
            assert!(
                !listed.contains(&made.key.get()),
                "the row is gone: {parent}"
            );
            let default = &parent["default"];
            assert_eq!(default["checkout_key"], serde_json::Value::Null, "{parent}");
            assert_eq!(default["path"], serde_json::Value::Null, "{parent}");

            poll(&fixture.shared);
            let parent = only_repository(&fixture.app).await;
            assert_eq!(parent["default"]["state"], "removed", "{parent}");
        }

        /// Review 24-01 cycle 2 HIGH: a retained default is served held with
        /// the retained checkout, the resolved branch and its reason, never
        /// the row's stale saved branch.
        #[tokio::test]
        async fn default_row_rows_serve_a_retained_default_with_its_reason() {
            let made = baude_made_default("default-retained").await;
            let fixture = &made.fixture;
            let clone = fixture.clone_path();
            git(&fixture.topology.origin, &["branch", "release"]);
            git(&clone, &["fetch", "-q", "origin"]);
            git(&clone, &["remote", "set-head", "origin", "release"]);
            git(
                &made.path,
                &["switch", "-q", "-c", "release", "origin/release"],
            );
            git(&clone, &["worktree", "lock", made.path.to_str().unwrap()]);

            poll(&fixture.shared);
            let body = String::from_utf8(rows_bytes(&fixture.app).await).unwrap();
            let parent = only_repository(&fixture.app).await;
            let default = &parent["default"];
            assert_eq!(default["state"], "held", "{parent}");
            assert_eq!(default["checkout_key"], made.key.get(), "{parent}");
            assert_eq!(default["branch"], "release", "{parent}");
            assert_eq!(
                default["path"],
                checkout_entry(&parent, made.key)["path"],
                "{parent}"
            );
            let reason = default["reason"].as_str().unwrap_or_default();
            assert!(reason.contains("is locked"), "{reason}");
            assert_eq!(checkout_entry(&parent, made.key)["branch"], "main");
            assert!(!body.contains("fatal:"), "{body}");
            git(&clone, &["worktree", "unlock", made.path.to_str().unwrap()]);
        }

        /// Review 24 WR-02: committing a removal elsewhere in the repository
        /// makes its default due again but never drops what was decided, so
        /// until the next pass `GET /rows` still serves the retained default
        /// as held with its reason, never as a usable checkout on the row's
        /// stale saved branch.
        #[tokio::test]
        async fn default_row_removal_elsewhere_keeps_serving_a_retained_default_as_held() {
            let made = baude_made_default("default-retained-after-removal").await;
            let fixture = &made.fixture;
            let clone = fixture.clone_path();
            let (_topic_id, topic_key, _) =
                admit_removal_session(&fixture.shared, &fixture.app, &clone, Some("topic")).await;
            git(&fixture.topology.origin, &["branch", "release"]);
            git(&clone, &["fetch", "-q", "origin"]);
            git(&clone, &["remote", "set-head", "origin", "release"]);
            git(
                &made.path,
                &["switch", "-q", "-c", "release", "origin/release"],
            );
            git(&clone, &["worktree", "lock", made.path.to_str().unwrap()]);
            poll(&fixture.shared);
            let before = only_repository(&fixture.app).await["default"].clone();
            assert_eq!(before["state"], "held", "{before}");
            assert_eq!(before["checkout_key"], made.key.get(), "{before}");

            let report = preview_report(&fixture.app, topic_key).await;
            let (status, body) = removal_call(&fixture.app, "/removals", &report).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let parent = only_repository(&fixture.app).await;
            git(&clone, &["worktree", "unlock", made.path.to_str().unwrap()]);

            assert_eq!(parent["default"], before, "{parent}");
            assert!(
                checkout_at(&parent, &made.path).is_some(),
                "the retained row stands: {parent}"
            );
        }

        /// Review 24-06 HIGH and MEDIUM: on both admission routes the POST
        /// response agrees with the following GET /sessions entry, and
        /// GET /rows serves the default straight after POST.
        #[tokio::test]
        async fn default_row_post_response_matches_rows_after_admission() {
            let fixture = default_row_fixture("default-post-response");
            let clone = fixture.clone_path();
            let same = |posted: &serde_json::Value, listed: &serde_json::Value| {
                for field in ["id", "name", "branch", "cwd", "repo_root", "is_worktree"] {
                    assert_eq!(
                        posted[field], listed[field],
                        "{field}: {posted} vs {listed}"
                    );
                }
            };
            let (id, key, posted) =
                admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            same(&posted, &session_entry(&fixture.app, id).await);
            let parent = only_repository(&fixture.app).await;
            assert_eq!(parent["default"]["state"], "checkout", "{parent}");
            assert_eq!(parent["default"]["checkout_key"], key.get(), "{parent}");

            git(&clone, &["switch", "-q", "-c", "feature"]);
            let (id, key, posted) =
                admit_removal_session(&fixture.shared, &fixture.app, &clone, Some("main")).await;
            same(&posted, &session_entry(&fixture.app, id).await);
            let parent = only_repository(&fixture.app).await;
            assert_eq!(parent["default"]["state"], "checkout", "{parent}");
            assert_eq!(parent["default"]["checkout_key"], key.get(), "{parent}");
        }

        /// The TUI-shaped state for one repository: PrimaryDefault at the
        /// main path plus a ManagedBranch row for the swept linked worktree.
        fn tui_shaped_state(
            main: &Path,
            common: &Path,
            linked: &Path,
            linked_branch: &str,
        ) -> (baude_core::repository::RepositoryState, RepositoryKey) {
            use baude_core::repository::{
                CheckoutLifecycle, CheckoutRole, PersistedPath, RepositoryHealth, RepositoryState,
                RetainedSessionState, SavedCheckout, SavedRepository,
            };
            let mut state = RepositoryState::default();
            let repository = state.allocate_repository_key().unwrap();
            let order = state.allocate_first_seen_order().unwrap();
            state.repositories.push(SavedRepository {
                key: repository,
                observed_common_dir: PersistedPath::from_path(common),
                observed_main_worktree: PersistedPath::from_path(main),
                first_seen_order: order,
                health: RepositoryHealth::Available,
                physical_key: repository.get().to_string(),
            });
            for (path, role, branch) in [
                (main, CheckoutRole::PrimaryDefault, "main"),
                (linked, CheckoutRole::ManagedBranch, linked_branch),
            ] {
                let key = state.allocate_checkout_key().unwrap();
                let order = state.allocate_first_seen_order().unwrap();
                let persisted = PersistedPath::from_path(path);
                state.checkouts.push(SavedCheckout::new(
                    key,
                    repository,
                    role,
                    false,
                    persisted.clone(),
                    Some(format!("refs/heads/{branch}")),
                    order,
                    CheckoutLifecycle::Inactive,
                    RetainedSessionState {
                        name: branch.to_owned(),
                        cwd: persisted,
                        repo_root: PersistedPath::from_path(main),
                        branch: Some(branch.to_owned()),
                        is_worktree: path != main,
                        shell_open: false,
                        archived: false,
                        archived_by_user: false,
                        resume_id: None,
                    },
                ));
            }
            state
                .validate_for_save()
                .expect("the TUI-shaped state validates");
            (state, repository)
        }

        /// Review 24-08 MEDIUM: after each switch, the daemon's `default`
        /// equals `describe_default` over a TUI-shaped state given the same
        /// facts.
        #[tokio::test]
        async fn default_row_rows_match_the_tui_shaped_description_after_each_switch() {
            let fixture = default_row_fixture("default-tui-shaped");
            let clone = fixture.clone_path();
            let linked = fixture.root.join("kept");
            git(
                &clone,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    "kept/feature",
                    linked.to_str().unwrap(),
                ],
            );
            let linked = linked.canonicalize().unwrap();
            admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            let common = fixture.topology.common_dir.clone();
            let (mut tui, repository) = tui_shaped_state(&clone, &common, &linked, "kept/feature");

            for step in ["none", "feature", "main"] {
                match step {
                    "none" => {}
                    "feature" => git(&clone, &["switch", "-q", "-c", "feature"]),
                    _ => git(&clone, &["switch", "-q", "main"]),
                }
                if step != "none" {
                    poll(&fixture.shared);
                }
                let facts =
                    baude_core::default_row::gather_default_facts(&clone, &common).expect("gather");
                let outcome =
                    baude_core::default_row::apply_default_transition(&mut tui, repository, &facts)
                        .expect("the TUI-shaped transition applies");
                let expected = baude_core::default_row::describe_default(
                    &tui,
                    repository,
                    Some(&outcome.default_row),
                )
                .expect("a description");
                let parent = only_repository(&fixture.app).await;
                let served = &parent["default"];
                assert_eq!(
                    served["state"],
                    serde_json::to_value(expected.state).unwrap(),
                    "{step}: {parent}"
                );
                assert_eq!(
                    served["path"],
                    serde_json::to_value(expected.path.map(|path| path.display().to_string()))
                        .unwrap(),
                    "{step}: {parent}"
                );
                assert_eq!(
                    served["branch"],
                    serde_json::to_value(expected.branch).unwrap(),
                    "{step}: {parent}"
                );
            }
        }

        /// Review 24-03 MEDIUM: with no Git change a pass gathers nothing,
        /// and once the entry is DEFAULT_RECHECK_MS old the next pass
        /// gathers again and sees the other client's suppression.
        #[tokio::test]
        async fn default_row_poll_rechecks_after_the_bounded_interval() {
            let fixture = default_row_fixture("default-recheck");
            let clone = fixture.clone_path();
            git(&clone, &["switch", "-q", "-c", "feature"]);
            let wt = fixture.root.join("wt-main");
            git(
                &clone,
                &["worktree", "add", "-q", wt.to_str().unwrap(), "main"],
            );
            let wt = wt.canonicalize().unwrap();
            admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            let parent = only_repository(&fixture.app).await;
            let repository = repository_key(&parent);
            assert_eq!(parent["default"]["state"], "checkout", "{parent}");
            assert_eq!(poll(&fixture.shared), 0, "nothing changed");

            baude_core::suppression::suppress(
                &baude_core::persist::config_dir(),
                &wt,
                &fixture.topology.common_dir,
                1,
            )
            .unwrap();
            assert_eq!(poll(&fixture.shared), 0, "the fingerprint cannot see it");
            crate::manager::lock(&fixture.shared)
                .age_default_row_for_test(repository, baude_core::default_row::DEFAULT_RECHECK_MS);
            assert_eq!(poll(&fixture.shared), 1, "the aged entry is gathered");
            let parent = only_repository(&fixture.app).await;
            assert_eq!(parent["default"]["state"], "held", "{parent}");
            let reason = parent["default"]["reason"].as_str().unwrap_or_default();
            assert!(reason.contains("removed from baude"), "{reason}");
        }

        /// The one `default_row_moved` frame, pinned to its wire framing, as
        /// JSON.
        pub(super) fn moved_json(frame: &SseFrame) -> serde_json::Value {
            assert!(
                frame.raw.starts_with("event: default_row_moved\ndata: {")
                    && frame.raw.ends_with("}\n\n")
                    && !frame.data.contains('\n'),
                "unexpected wire framing: {:?}",
                frame.raw
            );
            serde_json::from_str(&frame.data).unwrap()
        }

        /// PIN-03: a switch inside a baude-made default worktree publishes
        /// one `default_row_moved` event with the shared wording; the row is
        /// an ordinary managed branch and the default is re-established.
        #[tokio::test]
        async fn default_row_moved_event_names_the_switched_worktree() {
            let made = baude_made_default("default-moved-event").await;
            let fixture = &made.fixture;
            let mut events = open_events(&fixture.app).await;
            git(&made.path, &["switch", "-q", "-c", "other"]);

            assert_eq!(poll(&fixture.shared), 1);
            let frame = moved_frame(&mut events, Duration::from_secs(5))
                .await
                .expect("one default_row_moved event");
            let data = moved_json(&frame);
            let parent = only_repository(&fixture.app).await;
            let expected = baude_core::default_row::DefaultNotice {
                repository: repository_key(&parent),
                checkout: made.key,
                branch: Some("other".to_owned()),
                default_branch: "main".to_owned(),
                resulting: baude_core::default_row::DefaultState::NotCreated,
                resulting_detail: None,
            }
            .message(parent["display_name"].as_str().unwrap());
            assert_eq!(data["repository_key"], parent["repository_key"], "{data}");
            assert_eq!(data["checkout_key"], made.key.get(), "{data}");
            assert_eq!(data["branch"], "other", "{data}");
            assert_eq!(data["default_branch"], "main", "{data}");
            assert_eq!(data["message"], expected.as_str(), "{data}");
            assert!(
                moved_frame(&mut events, Duration::from_millis(300))
                    .await
                    .is_none(),
                "exactly one event"
            );

            let entry = checkout_entry(&parent, made.key);
            assert_eq!(entry["role"], "managed_branch", "{parent}");
            assert_eq!(entry["managed_by_baude"], true, "{parent}");
            assert_eq!(entry["branch"], "other", "{parent}");
            assert_eq!(parent["default"]["state"], "not_created", "{parent}");
            assert_eq!(parent["default"]["branch"], "main", "{parent}");
        }

        /// PIN-03: the demoted baude-made worktree is removable and its
        /// directory is listed for deletion.
        #[tokio::test]
        async fn default_row_demoted_worktree_previews_its_directory_removal() {
            let made = baude_made_default("default-moved-preview").await;
            let fixture = &made.fixture;
            git(&made.path, &["switch", "-q", "-c", "other"]);
            assert_eq!(poll(&fixture.shared), 1);
            let parent = only_repository(&fixture.app).await;
            assert_eq!(checkout_entry(&parent, made.key)["role"], "managed_branch");

            let report = preview_report(&fixture.app, made.key).await;
            let deleted = report_paths(&report, "paths_deleted");
            assert!(
                deleted.contains(&made.path.display().to_string()),
                "{report}"
            );
        }

        /// CONTEXT Notices: a main-checkout switch publishes no event.
        #[tokio::test]
        async fn default_row_main_switch_publishes_no_event() {
            let fixture = default_row_fixture("default-main-silent");
            let clone = fixture.clone_path();
            admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            let mut events = open_events(&fixture.app).await;
            git(&clone, &["switch", "-q", "-c", "feature"]);

            assert_eq!(poll(&fixture.shared), 1);
            assert_eq!(
                only_repository(&fixture.app).await["default"]["state"],
                "not_created"
            );
            let frame = moved_frame(&mut events, Duration::from_millis(500)).await;
            assert!(frame.is_none(), "{frame:?}");
        }

        /// CONTEXT Notices: the user's own worktree switched away is demoted
        /// silently, and its removal keeps the directory.
        #[tokio::test]
        async fn default_row_user_worktree_switched_away_publishes_no_event() {
            let fixture = default_row_fixture("default-user-silent");
            let clone = fixture.clone_path();
            git(&clone, &["switch", "-q", "-c", "feature"]);
            let wt = fixture.root.join("wt-user");
            git(
                &clone,
                &["worktree", "add", "-q", wt.to_str().unwrap(), "main"],
            );
            let wt = wt.canonicalize().unwrap();
            admit_removal_session(&fixture.shared, &fixture.app, &clone, None).await;
            let key = key_of(
                &checkout_at(&only_repository(&fixture.app).await, &wt)
                    .expect("the user's worktree is adopted"),
            );
            let mut events = open_events(&fixture.app).await;
            git(&wt, &["switch", "-q", "-c", "other"]);

            assert_eq!(poll(&fixture.shared), 1);
            let parent = only_repository(&fixture.app).await;
            let entry = checkout_entry(&parent, key);
            assert_eq!(entry["role"], "managed_branch", "{parent}");
            assert_eq!(entry["managed_by_baude"], false, "{parent}");
            let frame = moved_frame(&mut events, Duration::from_millis(500)).await;
            assert!(frame.is_none(), "{frame:?}");
            let report = preview_report(&fixture.app, key).await;
            assert!(
                report_paths(&report, "paths_kept").contains(&wt.display().to_string()),
                "{report}"
            );
        }
    }
}

#[cfg(test)]
mod pty_ws_tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message as WsMessage;

    use super::tests::api_scope;
    use crate::manager::{lock, Manager};

    #[tokio::test]
    async fn pty_websocket_round_trip() {
        // Declared first so it drops last: the spawned `axum::serve` task and
        // the PTY it drives run on this same current-thread runtime, so the
        // thread-local redirect must outlive the socket, not just the setup.
        let _scope = api_scope("pty-websocket");
        // Wrap the shell so the spawn-site permission flag (appended to the
        // base cmd, default `--dangerously-skip-permissions`) lands as the
        // harmless `$0` of `sh -c` instead of breaking bash's arg parsing.
        // Production uses `claude`, which accepts the flag.
        let state = Arc::new(Mutex::new(Manager::new(
            "sh -c 'exec bash --norc -i'".into(),
            false,
        )));
        let id = lock(&state).create("/tmp", None, None).unwrap().id;
        let app = super::router(Arc::clone(&state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        tokio::time::sleep(Duration::from_millis(800)).await; // shell prompt up

        // unknown session: clean 404, no upgrade
        let err = tokio_tungstenite::connect_async(format!("ws://{addr}/sessions/99/pty")).await;
        assert!(err.is_err());

        let (mut ws, _) =
            tokio_tungstenite::connect_async(format!("ws://{addr}/sessions/{id}/pty"))
                .await
                .unwrap();

        // First frame is the redraw snapshot.
        let first = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("no snapshot frame")
            .unwrap()
            .unwrap();
        assert!(
            matches!(first, WsMessage::Binary(_)),
            "snapshot must be binary"
        );

        // Type a command through the socket, expect its output back.
        ws.send(WsMessage::Binary(b"echo ws-round-trip\r".to_vec().into()))
            .await
            .unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let mut seen = String::new();
        while !seen.contains("ws-round-trip") {
            assert!(
                tokio::time::Instant::now() < deadline,
                "no echo back: {seen}"
            );
            if let Ok(Some(Ok(WsMessage::Binary(b)))) =
                tokio::time::timeout(Duration::from_millis(500), ws.next()).await
            {
                seen.push_str(&String::from_utf8_lossy(&b));
            }
        }

        // Resize via control frame reaches the PTY.
        ws.send(WsMessage::Text(r#"{"resize":[30,100]}"#.into()))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let shot = lock(&state).screen(id).unwrap();
        assert_eq!((shot.rows, shot.cols), (30, 100));

        drop(ws);
        lock(&state).kill_all_and_reap_for_test();
    }
}
