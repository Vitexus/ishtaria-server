//! Public statistics of the world: how many characters live in it and how many are online now.
//!
//! Deliberately anonymous and cheap (two counts, no names) so the portal website can show
//! them for every known server. The answer is public, so it carries `Access-Control-Allow-Origin: *`
//! (CORS is not authentication; nothing secret is in it).

use super::players::Error;
use super::AppState;
use axum::{
    extract::State,
    http::{header, HeaderValue},
    response::{AppendHeaders, IntoResponse},
    routing::get,
    Json, Router,
};
use serde::Serialize;
use sqlx::FromRow;

/// A character counts as online when its client polled within this many seconds (as in `social`).
const ONLINE_SECONDS: i32 = 30;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/stats", get(stats))
}

#[derive(Serialize, FromRow)]
struct Stats {
    server_name: String,
    #[sqlx(skip)]
    server_version: &'static str,
    /// Living, not banned characters.
    players: i64,
    /// Of them, those whose client polled in the last 30 seconds.
    online: i64,
}

async fn stats(State(state): State<AppState>) -> Result<impl IntoResponse, Error> {
    let mut stats: Stats = sqlx::query_as(&format!(
        "SELECT worlds.server_name, \
         count(players.id) FILTER (WHERE players.died_at IS NULL AND players.banned_at IS NULL) AS players, \
         count(players.id) FILTER (WHERE players.died_at IS NULL AND players.banned_at IS NULL \
           AND players.last_seen_at > now() - make_interval(secs => {ONLINE_SECONDS})) AS online \
         FROM worlds LEFT JOIN players ON players.world_id = worlds.id \
         WHERE worlds.id = $1 GROUP BY worlds.server_name"
    ))
    .bind(state.world_id)
    .fetch_one(&state.pool)
    .await?;
    stats.server_version = env!("CARGO_PKG_VERSION");
    Ok((
        AppendHeaders([
            (
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                HeaderValue::from_static("*"),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=30"),
            ),
        ]),
        Json(stats),
    ))
}
