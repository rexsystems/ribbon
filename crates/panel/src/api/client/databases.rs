//! `/servers/{server}/databases`.

use axum::response::Response;
use serde_json::{json, Value};

use super::common::*;
use crate::activity::DATABASE_CLASS;
use crate::api::application::rules::{Rule, Validation};
use crate::error::{ApiError, ApiResult};
use crate::fractal::{item, list, null_resource};
use crate::models::{Database, DatabaseHost};
use crate::services::databases as dbsvc;

fn render(
    srv: &Srv,
    d: &Database,
    host: Option<&DatabaseHost>,
    with_password: bool,
    hide_max: bool,
) -> Value {
    let mut it = item(
        "server_database",
        json!({
            "id": super::hashids::encode(&srv.state, d.id as u64),
            "host": { "address": host.map(|h| h.host.clone()), "port": host.map(|h| h.port) },
            "name": d.database,
            "username": d.username,
            "connections_from": d.remote,
            "max_connections": if hide_max { Value::Null } else { json!(d.max_connections) },
        }),
    );
    if with_password {
        let rel = if srv.can("database.view_password") {
            item(
                "database_password",
                json!({ "password": srv.state.enc.decrypt(&d.password).unwrap_or_default() }),
            )
        } else {
            null_resource()
        };
        it["attributes"]["relationships"] = json!({ "password": rel });
    }
    it
}

async fn host_of(srv: &Srv, d: &Database) -> ApiResult<Option<DatabaseHost>> {
    Ok(sqlx::query_as("SELECT * FROM database_hosts WHERE id = ?")
        .bind(d.database_host_id)
        .fetch_optional(&srv.state.db)
        .await?)
}

pub async fn index(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("database.read")?;
    let rows: Vec<Database> =
        sqlx::query_as("SELECT * FROM `databases` WHERE server_id = ? ORDER BY id")
            .bind(srv.server.id)
            .fetch_all(&srv.state.db)
            .await?;
    let hosts: Vec<DatabaseHost> = sqlx::query_as("SELECT * FROM database_hosts")
        .fetch_all(&srv.state.db)
        .await?;
    let with_password = includes(&input.data).iter().any(|i| i == "password");
    let data = rows
        .iter()
        .map(|d| {
            render(
                &srv,
                d,
                hosts.iter().find(|h| h.id == d.database_host_id),
                with_password,
                false,
            )
        })
        .collect();
    Ok(ok(list(data)))
}

pub async fn store(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    resource_limit(&srv.state, &srv.server, "database")?;
    srv.authorize("database.create")?;
    let st = &srv.state;
    let requested = input.str("database").unwrap_or_default();
    let name = dbsvc::unique_name(&requested, srv.server.id);
    Validation::new(&input.data)
        .rule_list(
            "database",
            vec![
                "required".into(),
                "alpha_dash".into(),
                "min:3".into(),
                "max:48".into(),
                Rule::Unique {
                    table: "databases",
                    column: "database".into(),
                    ignore: None,
                    wheres: vec![
                        ("server_id".into(), json!(srv.server.id)),
                        ("database".into(), json!(name)),
                    ],
                },
            ],
        )
        .rules("remote", r"required|string|regex:/^[\w\-\/.%:]+$/")
        .run(&st.db)
        .await
        .map_err(|e| {
            with_message(
                e,
                "database",
                "unique",
                "The database name you have selected is already in use by this server.",
            )
        })?;
    let _turn = one_at_a_time(Making::Database(srv.server.id)).await;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM `databases` WHERE server_id = ?")
        .bind(srv.server.id)
        .fetch_one(&st.db)
        .await?;
    // `count >= null` is always true in PHP, so no limit means no client databases.
    if srv
        .server
        .database_limit
        .map(|l| count >= l as i64)
        .unwrap_or(true)
    {
        return Err(display(
            "DisplayException",
            "Cannot create additional databases on this server: limit has been reached.",
        ));
    }
    let hosts: Vec<DatabaseHost> = sqlx::query_as("SELECT * FROM database_hosts ORDER BY RAND()")
        .fetch_all(&st.db)
        .await?;
    if hosts.is_empty() {
        return Err(display(
            "NoSuitableDatabaseHostException",
            "No database host was found that meets the requirements for this server.",
        ));
    }
    let node_hosts: Vec<&DatabaseHost> = hosts
        .iter()
        .filter(|h| h.node_id == Some(srv.server.node_id))
        .collect();
    if node_hosts.is_empty() && !env_bool(st, "PTERODACTYL_CLIENT_DATABASES_ALLOW_RANDOM", true) {
        return Err(display(
            "NoSuitableDatabaseHostException",
            "No database host was found that meets the requirements for this server.",
        ));
    }
    if !env_bool(st, "PTERODACTYL_CLIENT_DATABASES_ENABLED", true) {
        return Err(ApiError::Internal(anyhow::anyhow!(
            "Client database creation is not enabled in this Panel."
        )));
    }
    let host = node_hosts.first().copied().unwrap_or(&hosts[0]).clone();
    let exists: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM `databases` WHERE server_id = ? AND `database` = ?",
    )
    .bind(srv.server.id)
    .bind(&name)
    .fetch_one(&st.db)
    .await?;
    if exists > 0 {
        return Err(display(
            "DuplicateDatabaseNameException",
            "A database with that name already exists for this server.",
        ));
    }
    let remote = input.str("remote").unwrap_or_else(|| "%".into());
    let id = dbsvc::create(st, srv.server.id, &host, &name, &remote, None).await?;
    let d: Database = sqlx::query_as("SELECT * FROM `databases` WHERE id = ?")
        .bind(id)
        .fetch_one(&st.db)
        .await?;
    srv.activity("server:database.create")
        .subject(DATABASE_CLASS, id as u64)
        .prop("name", d.database.clone())
        .log(st)
        .await;
    Ok(ok(render(&srv, &d, Some(&host), true, true)))
}

pub async fn rotate(srv: Srv) -> ApiResult<Response> {
    srv.authorize("database.update")?;
    let d = srv.database.clone().ok_or_else(model_not_found)?;
    dbsvc::rotate_password(&srv.state, &d).await?;
    srv.activity("server:database.rotate-password")
        .subject(DATABASE_CLASS, d.id as u64)
        .prop("name", d.database.clone())
        .log(&srv.state)
        .await;
    let fresh: Database = sqlx::query_as("SELECT * FROM `databases` WHERE id = ?")
        .bind(d.id)
        .fetch_one(&srv.state.db)
        .await?;
    let host = host_of(&srv, &fresh).await?;
    Ok(ok(render(&srv, &fresh, host.as_ref(), true, false)))
}

pub async fn delete(srv: Srv) -> ApiResult<Response> {
    srv.authorize("database.delete")?;
    let d = srv.database.clone().ok_or_else(model_not_found)?;
    dbsvc::delete(&srv.state, &d).await?;
    srv.activity("server:database.delete")
        .subject(DATABASE_CLASS, d.id as u64)
        .prop("name", d.database.clone())
        .log(&srv.state)
        .await;
    Ok(no_content())
}
