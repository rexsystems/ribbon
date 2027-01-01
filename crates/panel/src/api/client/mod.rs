//! The Client API (`/api/client/*`): what the panel's frontend and user API
//! keys use, matching Pterodactyl 1.15's `routes/api-client.php`.

use axum::routing::{delete, get, post, put};
use axum::{middleware, Router};

use crate::state::AppState;

mod account;
mod backups;
pub mod common;
pub mod cron;
mod databases;
mod files;
pub mod hashids;
pub mod list;
mod network;
mod schedules;
pub mod servers;
pub mod sshkey;
mod subusers;
mod transform;

pub use transform::operation_progress;

pub fn routes() -> Router<AppState> {
    let server = Router::new()
        .route("/websocket", get(servers::websocket))
        .route("/resources", get(servers::resources))
        .route("/console", get(servers::console))
        .route("/activity", get(servers::activity))
        .route("/command", post(servers::command))
        .route("/power", post(servers::power))
        .route("/databases", get(databases::index).post(databases::store))
        .route(
            "/databases/{database}/rotate-password",
            post(databases::rotate),
        )
        .route("/databases/{database}", delete(databases::delete))
        .route("/files/list", get(files::list_dir))
        .route("/files/contents", get(files::contents))
        .route("/files/download", get(files::download))
        .route("/files/rename", put(files::rename))
        .route("/files/copy", post(files::copy))
        .route("/files/write", post(files::write))
        .route("/files/compress", post(files::compress))
        .route("/files/decompress", post(files::decompress))
        .route("/files/delete", post(files::delete))
        .route("/files/create-folder", post(files::create_folder))
        .route("/files/chmod", post(files::chmod))
        .route("/files/pull", post(files::pull))
        .route("/files/upload", get(files::upload))
        .route("/files/operations", get(files::operations))
        .route("/files/trash", get(files::trash).post(files::trash_put))
        .route("/files/trash/restore", post(files::trash_restore))
        .route("/files/trash/delete", post(files::trash_delete))
        .route("/files/search", post(files::search))
        .route("/schedules", get(schedules::index).post(schedules::store))
        .route(
            "/schedules/{schedule}",
            get(schedules::view)
                .post(schedules::update)
                .delete(schedules::delete),
        )
        .route("/schedules/{schedule}/execute", post(schedules::execute))
        .route("/schedules/{schedule}/tasks", post(schedules::task_store))
        .route(
            "/schedules/{schedule}/tasks/{task}",
            post(schedules::task_update).delete(schedules::task_delete),
        )
        .route(
            "/network/allocations",
            get(network::index).post(network::store),
        )
        .route(
            "/network/allocations/{allocation}",
            post(network::update).delete(network::delete),
        )
        .route(
            "/network/allocations/{allocation}/primary",
            post(network::set_primary),
        )
        .route("/users", get(subusers::index).post(subusers::store))
        .route(
            "/users/{user}",
            get(subusers::view)
                .post(subusers::update)
                .delete(subusers::delete),
        )
        .route("/backups", get(backups::index).post(backups::store))
        .route("/backups/progress", get(backups::progress))
        .route(
            "/backups/{backup}",
            get(backups::view).delete(backups::delete),
        )
        .route("/backups/{backup}/download", get(backups::download))
        .route("/backups/{backup}/lock", post(backups::toggle_lock))
        .route("/backups/{backup}/restore", post(backups::restore))
        .route("/startup", get(servers::startup))
        .route("/startup/variable", put(servers::startup_update))
        .route("/startup/command", put(servers::startup_command_update))
        .route("/settings/rename", post(servers::rename))
        .route("/settings/reinstall", post(servers::reinstall))
        .route("/settings/docker-image", put(servers::docker_image))
        .merge(crate::extensions::server_routes());

    Router::new()
        .route("/", get(servers::index))
        .route("/server-list", get(list::view).put(list::save))
        .route("/server-list/live", get(list::live))
        .route("/permissions", get(servers::permissions))
        .route("/account", get(account::index))
        .route(
            "/account/two-factor",
            get(account::two_factor_index).post(account::two_factor_store),
        )
        .route(
            "/account/two-factor/disable",
            post(account::two_factor_delete),
        )
        .route("/account/email", put(account::update_email))
        .route("/account/password", put(account::update_password))
        .route("/account/activity", get(account::activity))
        .route(
            "/account/api-keys",
            get(account::api_keys).post(account::api_key_store),
        )
        .route(
            "/account/api-keys/{identifier}",
            delete(account::api_key_delete),
        )
        .route(
            "/account/ssh-keys",
            get(account::ssh_keys).post(account::ssh_key_store),
        )
        .route("/account/ssh-keys/remove", post(account::ssh_key_delete))
        .route("/servers/{server}", get(servers::view))
        .nest("/servers/{server}", server)
        .merge(crate::assistant::client_routes())
        .route_layer(middleware::from_fn(common::guard))
}

/// Background jobs owned by the client side (schedules). Started once at boot.
pub fn start_background(state: AppState) {
    common::set_global(state.clone());
    list::start(state.clone());
    schedules::start(state);
}
