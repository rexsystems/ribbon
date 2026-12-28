use axum::Router;

use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
}

/// Background jobs owned by the client side (schedules). Started once at boot.
pub fn start_background(_state: AppState) {}
