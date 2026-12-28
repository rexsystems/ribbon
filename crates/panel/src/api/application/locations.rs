//! `/api/application/locations`

use axum::extract::{Path, State};
use axum::response::Response;
use serde_json::{json, Value};

use super::common::*;
use super::rules::{Rule, Validation};
use super::transform::{one, render_locations, Inc};
use crate::auth::{AppResource, Auth};
use crate::error::{ApiError, ApiResult};
use crate::fractal::ListQuery;
use crate::models::Location;
use crate::state::AppState;

const SPEC: ListSpec = ListSpec {
    filters: &[
        ("short", "short", FilterKind::Partial),
        ("long", "`long`", FilterKind::Partial),
    ],
    sorts: &[("id", "id")],
};

async fn find(state: &AppState, id: &str) -> ApiResult<Location> {
    let id = parse_id(id)?;
    sqlx::query_as::<_, Location>("SELECT * FROM locations WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(ApiError::not_found)
}

pub async fn index(State(st): State<AppState>, auth: Auth, q: ListQuery) -> ApiResult<Response> {
    acl(&auth, AppResource::Locations, false)?;
    let (w, binds) = filters_sql(&q, &SPEC)?;
    let order = sort_sql(&q, &SPEC, "id")?;
    let (page, per_page) = page_params(&q)?;
    let count_sql = format!("SELECT COUNT(*) FROM locations WHERE 1=1{w}");

    let total: i64 = crate::bind_all!(sqlx::query_scalar(&count_sql), &binds)
        .fetch_one(&st.db)
        .await?;
    let sql = format!(
        "SELECT * FROM locations WHERE 1=1{w}{order} LIMIT {per_page} OFFSET {}",
        (page - 1) * per_page
    );
    let rows: Vec<Location> = crate::bind_all!(sqlx::query_as(&sql), &binds)
        .fetch_all(&st.db)
        .await?;
    let data = render_locations(&st, &auth, rows, Inc::new(&q.include)).await?;
    Ok(ok(paginate(
        data,
        total as u64,
        page,
        per_page,
        &st.url("/api/application/locations"),
    )))
}

pub async fn view(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let loc = find(&st, &id).await?;
    acl(&auth, AppResource::Locations, false)?;
    Ok(ok(one(render_locations(
        &st,
        &auth,
        vec![loc],
        Inc::new(&q.include),
    ))
    .await?))
}

fn validation(body: &Value, ignore: Option<u32>) -> Validation<'_> {
    Validation::new(body)
        .rule_list(
            "short",
            vec![
                "required".into(),
                "string".into(),
                "between:1,60".into(),
                Rule::Unique {
                    table: "locations",
                    column: "short".into(),
                    ignore: ignore.map(|i| ("id".into(), i as u64)),
                    wheres: vec![],
                },
            ],
        )
        .rules("long", "string|nullable|between:1,191")
        .attribute("long", "Location Description")
        .attribute("short", "Location Identifier")
}

pub async fn store(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Input(body): Input,
) -> ApiResult<Response> {
    acl(&auth, AppResource::Locations, true)?;
    validation(&body, None).run(&st.db).await?;
    let res = sqlx::query("INSERT INTO locations (short, `long`, created_at, updated_at) VALUES (?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())")
        .bind(body["short"].as_str())
        .bind(body.get("long").and_then(|v| v.as_str()))
        .execute(&st.db)
        .await?;
    let id = res.last_insert_id() as u32;
    let loc = find(&st, &id.to_string()).await?;
    let mut out = one(render_locations(
        &st,
        &auth,
        vec![loc],
        Inc::new(&includes(&q, &body)),
    ))
    .await?;
    out["meta"] = json!({ "resource": st.url(&format!("/api/application/locations/{id}")) });
    Ok(created(out))
}

pub async fn update(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
    Input(body): Input,
) -> ApiResult<Response> {
    let loc = find(&st, &id).await?;
    acl(&auth, AppResource::Locations, true)?;
    validation(&body, Some(loc.id)).run(&st.db).await?;
    let long = if body.get("long").is_some() {
        body.get("long").and_then(|v| v.as_str()).map(String::from)
    } else {
        loc.long.clone()
    };
    sqlx::query(
        "UPDATE locations SET short = ?, `long` = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?",
    )
    .bind(body["short"].as_str())
    .bind(long)
    .bind(loc.id)
    .execute(&st.db)
    .await?;
    let loc = find(&st, &id).await?;
    Ok(ok(one(render_locations(
        &st,
        &auth,
        vec![loc],
        Inc::new(&includes(&q, &body)),
    ))
    .await?))
}

pub async fn delete(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let loc = find(&st, &id).await?;
    acl(&auth, AppResource::Locations, true)?;
    let nodes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM nodes WHERE location_id = ?")
        .bind(loc.id)
        .fetch_one(&st.db)
        .await?;
    if nodes > 0 {
        return Err(display_err(
            "HasActiveNodesException",
            "Cannot delete a location that has active nodes attached to it.",
        ));
    }
    sqlx::query("DELETE FROM locations WHERE id = ?")
        .bind(loc.id)
        .execute(&st.db)
        .await?;
    Ok(no_content())
}
