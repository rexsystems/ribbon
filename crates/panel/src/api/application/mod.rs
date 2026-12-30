//! The Application API (`/api/application/*`): Pterodactyl's admin API plus the
//! Ribbon admin additions documented in `docs/API.md`.

use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::Router;

use crate::state::AppState;

mod admin;
pub mod common;
mod locations;
pub mod look;
mod nests;
mod nodes;
pub mod rules;
mod servers;
pub mod transform;
mod users;

pub fn routes() -> Router<AppState> {
    Router::new()
        // Users
        .route("/users", get(users::index).post(users::store))
        .route(
            "/users/{id}",
            get(users::view).patch(users::update).delete(users::delete),
        )
        .route("/users/external/{external_id}", get(users::external))
        // Nodes
        .route("/nodes", get(nodes::index).post(nodes::store))
        .route("/nodes/deployable", get(nodes::deployable))
        .route(
            "/nodes/{id}",
            get(nodes::view).patch(nodes::update).delete(nodes::delete),
        )
        .route("/nodes/{id}/configuration", get(nodes::configuration))
        .route("/nodes/{id}/system", get(nodes::system))
        .route("/nodes/{id}/reset-token", post(nodes::reset_token))
        .route(
            "/nodes/{id}/allocations",
            get(nodes::allocations).post(nodes::allocations_store),
        )
        .route(
            "/nodes/{id}/allocations/{allocation}",
            delete(nodes::allocations_delete),
        )
        // Locations
        .route("/locations", get(locations::index).post(locations::store))
        .route(
            "/locations/{id}",
            get(locations::view)
                .patch(locations::update)
                .delete(locations::delete),
        )
        // Servers
        .route("/servers", get(servers::index).post(servers::store))
        .route("/servers/external/{external_id}", get(servers::external))
        .route("/servers/{id}", get(servers::view).delete(servers::delete))
        .route("/servers/{id}/{force}", delete(servers::delete_force))
        .route("/servers/{id}/details", patch(servers::details))
        .route("/servers/{id}/build", patch(servers::build))
        .route("/servers/{id}/startup", patch(servers::startup))
        .route("/servers/{id}/suspend", post(servers::suspend))
        .route("/servers/{id}/unsuspend", post(servers::unsuspend))
        .route("/servers/{id}/reinstall", post(servers::reinstall))
        .route(
            "/servers/{id}/transfer",
            get(servers::transfer_status).post(servers::transfer),
        )
        .route("/servers/{id}/mounts", post(admin::server_mount_add))
        .route(
            "/servers/{id}/mounts/{mount}",
            delete(admin::server_mount_remove),
        )
        .route(
            "/servers/{id}/databases",
            get(servers::databases).post(servers::database_store),
        )
        .route(
            "/servers/{id}/databases/{database}",
            get(servers::database).delete(servers::database_delete),
        )
        .route(
            "/servers/{id}/databases/{database}/reset-password",
            post(servers::database_reset),
        )
        // Nests and eggs
        .route("/nests", get(nests::index).post(nests::store))
        .route("/egg-library", get(nests::library).post(nests::library_add))
        .route(
            "/nests/{id}",
            get(nests::view).patch(nests::update).delete(nests::delete),
        )
        .route("/nests/{id}/eggs", get(nests::eggs).post(nests::egg_store))
        .route("/nests/{id}/eggs/import", post(nests::egg_import))
        .route(
            "/nests/{id}/eggs/{egg}",
            get(nests::egg)
                .patch(nests::egg_update)
                .delete(nests::egg_delete),
        )
        .route("/nests/{id}/eggs/{egg}/export", get(nests::egg_export))
        .route(
            "/nests/{id}/eggs/{egg}/variables",
            post(nests::variable_store),
        )
        .route(
            "/nests/{id}/eggs/{egg}/variables/{variable}",
            patch(nests::variable_update).delete(nests::variable_delete),
        )
        // Ribbon admin additions
        .route("/overview", get(admin::overview))
        .route("/theme", get(look::get).put(look::put))
        .route(
            "/theme/images",
            post(look::upload).layer(axum::extract::DefaultBodyLimit::max(look::MAX_IMAGE)),
        )
        .route("/update", get(admin::update_get).post(admin::update_start))
        .route("/update/check", post(admin::update_check))
        .route(
            "/settings",
            get(admin::settings_get).patch(admin::settings_update),
        )
        .merge(crate::extensions::admin_routes())
        .merge(crate::assistant::admin_routes())
        .route("/api-keys", get(admin::keys_index).post(admin::keys_store))
        .route("/api-keys/{identifier}", delete(admin::keys_delete))
        .route(
            "/database-hosts",
            get(admin::hosts_index).post(admin::hosts_store),
        )
        .route(
            "/database-hosts/{id}",
            get(admin::hosts_view)
                .patch(admin::hosts_update)
                .delete(admin::hosts_delete),
        )
        .route(
            "/mounts",
            get(admin::mounts_index).post(admin::mounts_store),
        )
        .route(
            "/mounts/{id}",
            get(admin::mounts_view)
                .patch(admin::mounts_update)
                .delete(admin::mounts_delete),
        )
        .route(
            "/mounts/{id}/eggs",
            post(admin::mounts_add_eggs).delete(admin::mounts_remove_eggs),
        )
        .route("/mounts/{id}/eggs/{egg}", delete(admin::mounts_remove_egg))
        .route(
            "/mounts/{id}/nodes",
            post(admin::mounts_add_nodes).delete(admin::mounts_remove_nodes),
        )
        .route(
            "/mounts/{id}/nodes/{node}",
            delete(admin::mounts_remove_node),
        )
}

/// Enforces the panel's two-factor requirement on the Application API, the same
/// way [`crate::api::client::common::guard`] does for the client API. Without
/// this an admin whose password was stolen could use the full admin API even
/// when the panel requires 2FA, since the requirement was only checked on
/// `/api/client`.
pub async fn require_two_factor(
    axum::extract::State(state): axum::extract::State<AppState>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if let Some(auth) = req.extensions().get::<crate::auth::Auth>().cloned() {
        if crate::api::client::common::two_factor_required(&state, &auth).await {
            return crate::error::ApiError::new(
                axum::http::StatusCode::BAD_REQUEST,
                "TwoFactorAuthRequiredException",
                "Two-factor authentication is required on this account in order to access this endpoint.",
            )
            .into_response();
        }
    }
    next.run(req).await
}
