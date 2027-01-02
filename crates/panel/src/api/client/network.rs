//! `/servers/{server}/network/allocations`.

use axum::response::Response;
use rand::seq::IndexedRandom;
use serde_json::json;

use super::common::*;
use super::transform;
use crate::activity::ALLOCATION_CLASS;
use crate::api::application::rules::Validation;
use crate::error::ApiResult;
use crate::fractal::list;
use crate::models::Allocation;

fn label(a: &Allocation) -> String {
    format!("{}:{}", a.ip, a.port)
}

pub async fn index(srv: Srv) -> ApiResult<Response> {
    srv.authorize("allocation.read")?;
    let rows: Vec<Allocation> =
        sqlx::query_as("SELECT * FROM allocations WHERE server_id = ? ORDER BY id")
            .bind(srv.server.id)
            .fetch_all(&srv.state.db)
            .await?;
    Ok(ok(list(
        rows.iter()
            .map(|a| transform::allocation(a, Some(srv.server.allocation_id), false))
            .collect(),
    )))
}

pub async fn update(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("allocation.update")?;
    Validation::new(&input.data)
        .rules("notes", "nullable|string|max:256|present")
        .run_sync()?;
    let a = srv.allocation.clone().ok_or_else(model_not_found)?;
    let notes = input.str("notes");
    sqlx::query("UPDATE allocations SET notes = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(&notes)
        .bind(a.id)
        .execute(&srv.state.db)
        .await?;
    if a.notes != notes {
        srv.activity("server:allocation.notes")
            .subject(ALLOCATION_CLASS, a.id as u64)
            .props(json!({ "allocation": label(&a), "old": a.notes, "new": notes }))
            .log(&srv.state)
            .await;
    }
    let mut fresh = a.clone();
    fresh.notes = notes;
    Ok(ok(transform::allocation(
        &fresh,
        Some(srv.server.allocation_id),
        false,
    )))
}

pub async fn set_primary(srv: Srv) -> ApiResult<Response> {
    srv.authorize("allocation.update")?;
    let a = srv.allocation.clone().ok_or_else(model_not_found)?;
    sqlx::query("UPDATE servers SET allocation_id = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(a.id)
        .bind(srv.server.id)
        .execute(&srv.state.db)
        .await?;
    srv.activity("server:allocation.primary")
        .subject(ALLOCATION_CLASS, a.id as u64)
        .prop("allocation", label(&a))
        .log(&srv.state)
        .await;
    Ok(ok(transform::allocation(&a, Some(a.id), false)))
}

pub async fn store(srv: Srv) -> ApiResult<Response> {
    resource_limit(&srv.state, &srv.server, "allocation")?;
    srv.authorize("allocation.create")?;
    let st = &srv.state;
    let _turn = one_at_a_time(Making::Allocation(srv.server.node_id)).await;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM allocations WHERE server_id = ?")
        .bind(srv.server.id)
        .fetch_one(&st.db)
        .await?;
    if srv
        .server
        .allocation_limit
        .map(|l| count >= l as i64)
        .unwrap_or(true)
    {
        return Err(display(
            "DisplayException",
            "Cannot assign additional allocations to this server: limit has been reached.",
        ));
    }
    if !truthy(
        &setting(
            st,
            "pterodactyl:client_features:allocations:enabled",
            "PTERODACTYL_CLIENT_ALLOCATIONS_ENABLED",
            "false",
        )
        .await,
    ) {
        return Err(display(
            "AutoAllocationNotEnabledException",
            "Server auto-allocation is not enabled for this instance.",
        ));
    }
    let primary: Allocation = sqlx::query_as("SELECT * FROM allocations WHERE id = ?")
        .bind(srv.server.allocation_id)
        .fetch_one(&st.db)
        .await?;
    let free: Vec<Allocation> = sqlx::query_as(
        "SELECT * FROM allocations WHERE node_id = ? AND ip = ? AND server_id IS NULL",
    )
    .bind(srv.server.node_id)
    .bind(&primary.ip)
    .fetch_all(&st.db)
    .await?;
    let pick = free.choose(&mut rand::rng()).cloned();
    let chosen = match pick {
        Some(a) => a,
        None => {
            let no_space = || {
                display(
                    "NoAutoAllocationSpaceAvailableException",
                    "Cannot assign additional allocation: no more space available on node.",
                )
            };
            let start = setting(
                st,
                "pterodactyl:client_features:allocations:range_start",
                "PTERODACTYL_CLIENT_ALLOCATIONS_RANGE_START",
                "",
            )
            .await;
            let end = setting(
                st,
                "pterodactyl:client_features:allocations:range_end",
                "PTERODACTYL_CLIENT_ALLOCATIONS_RANGE_END",
                "",
            )
            .await;
            let (Ok(start), Ok(end)) = (start.trim().parse::<u32>(), end.trim().parse::<u32>())
            else {
                return Err(no_space());
            };
            if start == 0 || end == 0 {
                return Err(no_space());
            }
            let used: Vec<u32> = sqlx::query_scalar("SELECT port FROM allocations WHERE node_id = ? AND ip = ? AND port BETWEEN ? AND ?").bind(srv.server.node_id).bind(&primary.ip).bind(start.min(end)).bind(start.max(end)).fetch_all(&st.db).await?;
            let available: Vec<u32> = (start.min(end)..=start.max(end))
                .filter(|p| !used.contains(p))
                .collect();
            let pick = available.choose(&mut rand::rng()).copied();
            let Some(port) = pick else {
                return Err(no_space());
            };
            crate::services::nodes::assign_allocations(
                st,
                srv.server.node_id,
                &primary.ip,
                &[port.to_string()],
                None,
            )
            .await?;
            sqlx::query_as("SELECT * FROM allocations WHERE node_id = ? AND ip = ? AND port = ?")
                .bind(srv.server.node_id)
                .bind(&primary.ip)
                .bind(port)
                .fetch_one(&st.db)
                .await?
        }
    };
    sqlx::query("UPDATE allocations SET server_id = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(srv.server.id)
        .bind(chosen.id)
        .execute(&st.db)
        .await?;
    let fresh: Allocation = sqlx::query_as("SELECT * FROM allocations WHERE id = ?")
        .bind(chosen.id)
        .fetch_one(&st.db)
        .await?;
    srv.activity("server:allocation.create")
        .subject(ALLOCATION_CLASS, fresh.id as u64)
        .prop("allocation", label(&fresh))
        .log(st)
        .await;
    Ok(ok(transform::allocation(
        &fresh,
        Some(srv.server.allocation_id),
        false,
    )))
}

pub async fn delete(srv: Srv) -> ApiResult<Response> {
    srv.authorize("allocation.delete")?;
    let a = srv.allocation.clone().ok_or_else(model_not_found)?;
    if srv.server.allocation_limit.unwrap_or(0) == 0 {
        return Err(display(
            "DisplayException",
            "You cannot delete allocations for this server: no allocation limit is set.",
        ));
    }
    if a.id == srv.server.allocation_id {
        return Err(display(
            "DisplayException",
            "You cannot delete the primary allocation for this server.",
        ));
    }
    sqlx::query("UPDATE allocations SET notes = NULL, server_id = NULL WHERE id = ?")
        .bind(a.id)
        .execute(&srv.state.db)
        .await?;
    srv.activity("server:allocation.delete")
        .subject(ALLOCATION_CLASS, a.id as u64)
        .prop("allocation", label(&a))
        .log(&srv.state)
        .await;
    Ok(no_content())
}
