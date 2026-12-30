//! `/api/application/users`

use axum::extract::{Path, State};
use axum::response::Response;
use serde_json::{json, Value};

use super::common::*;
use super::rules::{Rule, Validation};
use super::transform::{one, render_users, Inc};
use crate::activity::{Activity, USER_CLASS};
use crate::auth::{AppResource, Auth};
use crate::error::{as_bool, ApiError, ApiResult};
use crate::fractal::ListQuery;
use crate::models::User;
use crate::state::AppState;

const SPEC: ListSpec = ListSpec {
    filters: &[
        ("email", "email", FilterKind::Partial),
        ("uuid", "uuid", FilterKind::Partial),
        ("username", "username", FilterKind::Partial),
        ("external_id", "external_id", FilterKind::Partial),
    ],
    sorts: &[("id", "id"), ("uuid", "uuid")],
};

pub const LANGUAGES: &[&str] = &["en"];

async fn find(state: &AppState, id: &str) -> ApiResult<User> {
    let id = parse_id(id)?;
    sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(ApiError::not_found)
}

pub async fn index(State(st): State<AppState>, auth: Auth, q: ListQuery) -> ApiResult<Response> {
    acl(&auth, AppResource::Users, false)?;
    let (where_sql, binds) = filters_sql(&q, &SPEC)?;
    let order = sort_sql(&q, &SPEC, "id")?;
    let (page, per_page) = page_params(&q)?;
    let count_sql = format!("SELECT COUNT(*) FROM users WHERE 1=1{where_sql}");

    let total: i64 = crate::bind_all!(sqlx::query_scalar(&count_sql), &binds)
        .fetch_one(&st.db)
        .await?;
    let sql = format!(
        "SELECT * FROM users WHERE 1=1{where_sql}{order} LIMIT {per_page} OFFSET {}",
        (page - 1) * per_page
    );
    let rows: Vec<User> = crate::bind_all!(sqlx::query_as(&sql), &binds)
        .fetch_all(&st.db)
        .await?;
    let data = render_users(&st, &auth, rows, Inc::new(&q.include)).await?;
    Ok(ok(paginate(
        data,
        total as u64,
        page,
        per_page,
        &st.url("/api/application/users"),
    )))
}

pub async fn view(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let user = find(&st, &id).await?;
    acl(&auth, AppResource::Users, false)?;
    Ok(ok(one(render_users(
        &st,
        &auth,
        vec![user],
        Inc::new(&q.include),
    ))
    .await?))
}

pub async fn external(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(ext): Path<String>,
) -> ApiResult<Response> {
    acl(&auth, AppResource::Users, false)?;
    let user: User = sqlx::query_as("SELECT * FROM users WHERE external_id = ? LIMIT 1")
        .bind(&ext)
        .fetch_optional(&st.db)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(ok(one(render_users(
        &st,
        &auth,
        vec![user],
        Inc::new(&q.include),
    ))
    .await?))
}

fn validation<'a>(body: &'a Value, ignore: Option<u32>) -> Validation<'a> {
    let unique = |col: &str| Rule::Unique {
        table: "users",
        column: col.into(),
        ignore: ignore.map(|i| ("id".to_string(), i as u64)),
        wheres: vec![],
    };
    let langs = format!("in:{}", LANGUAGES.join(","));
    Validation::new(body)
        .rule_list(
            "email",
            vec![
                "required".into(),
                "email:strict".into(),
                "between:1,191".into(),
                unique("email"),
            ],
        )
        .rule_list(
            "external_id",
            vec![
                "sometimes".into(),
                "nullable".into(),
                "string".into(),
                "max:191".into(),
                unique("external_id"),
            ],
        )
        .rule_list(
            "username",
            vec![
                "required".into(),
                "between:1,191".into(),
                unique("username"),
                Rule::Username,
            ],
        )
        .rules("password", "sometimes|nullable|string")
        .rules("root_admin", "boolean")
        .rule_list("language", vec!["string".into(), Rule::Text(langs)])
        .rules("first_name", "required|string|between:1,191")
        .rules("last_name", "required|string|between:1,191")
        .attribute("external_id", "Third Party Identifier")
        .attribute("root_admin", "Root Administrator Status")
}

pub async fn store(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Input(body): Input,
) -> ApiResult<Response> {
    acl(&auth, AppResource::Users, true)?;
    validation(&body, None).run(&st.db).await?;
    let s = |k: &str| body.get(k).and_then(|v| v.as_str()).map(String::from);
    let password = s("password").filter(|p| !p.is_empty());
    let reset = password.is_none();
    let hash =
        crate::crypto::hash_password(&password.unwrap_or_else(|| crate::crypto::random_string(30)));
    let root_admin = body.get("root_admin").and_then(as_bool).unwrap_or(false);
    let uuid = uuid::Uuid::new_v4().to_string();
    let mut tx = st.db.begin().await?;
    let res = sqlx::query(
        "INSERT INTO users (external_id, uuid, username, email, name_first, name_last, password, language, root_admin, use_totp, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 0, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(body.get("external_id").and_then(crate::error::as_str))
    .bind(&uuid)
    .bind(s("username"))
    .bind(s("email"))
    .bind(s("first_name"))
    .bind(s("last_name"))
    .bind(&hash)
    .bind(s("language").unwrap_or_else(|| "en".into()))
    .bind(root_admin)
    .execute(&mut *tx)
    .await?;
    let id = res.last_insert_id() as u32;
    let mut token = None;
    if reset {
        let t = crate::crypto::random_string(64);
        let email = s("email").unwrap_or_default();
        sqlx::query("DELETE FROM password_resets WHERE email = ?")
            .bind(&email)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO password_resets (email, token, created_at) VALUES (?, ?, UTC_TIMESTAMP())",
        )
        .bind(&email)
        .bind(crate::crypto::hash_password(&t))
        .execute(&mut *tx)
        .await?;
        token = Some(t);
    }
    tx.commit().await?;
    let user: User = sqlx::query_as("SELECT * FROM users WHERE id = ?")
        .bind(id)
        .fetch_one(&st.db)
        .await?;
    send_account_created(&st, &user, token);
    Activity::new("user:user.create")
        .by(&auth)
        .subject(USER_CLASS, id as u64)
        .props(json!({ "email": user.email, "username": user.username, "admin": user.root_admin != 0 }))
        .log(&st)
        .await;
    let mut out = one(render_users(
        &st,
        &auth,
        vec![user],
        Inc::new(&includes(&q, &body)),
    ))
    .await?;
    out["meta"] = json!({ "resource": st.url(&format!("/api/application/users/{id}")) });
    Ok(created(out))
}

fn send_account_created(st: &AppState, user: &User, token: Option<String>) {
    let st = st.clone();
    let user = user.clone();
    tokio::spawn(async move {
        let app_name = crate::db::setting(&st.db, "app:name")
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| st.config.app_name.clone());
        let name = format!(
            "{} {}",
            user.name_first.clone().unwrap_or_default(),
            user.name_last.clone().unwrap_or_default()
        );
        let mut body = format!(
            "Hello {}!\n\nYou are receiving this email because an account has been created for you on {app_name}.\n\nUsername: {}\nEmail: {}\n",
            name.trim(),
            user.username,
            user.email
        );
        if let Some(t) = token {
            let email: String =
                url::form_urlencoded::byte_serialize(user.email.as_bytes()).collect();
            body.push_str(&format!(
                "\nSetup Your Account: {}\n",
                st.url(&format!("/auth/password/reset/{t}?email={email}"))
            ));
        }
        if let Err(e) = crate::mail::send(&st, &user.email, "Account Created", &body).await {
            tracing::warn!(error = %e, "could not send the account created mail");
        }
    });
}

pub async fn update(
    State(st): State<AppState>,
    auth: Auth,
    q: ListQuery,
    Path(id): Path<String>,
    Input(body): Input,
) -> ApiResult<Response> {
    let user = find(&st, &id).await?;
    acl(&auth, AppResource::Users, true)?;
    validation(&body, Some(user.id)).run(&st.db).await?;
    let s = |k: &str| body.get(k).and_then(|v| v.as_str()).map(String::from);
    let mut sets = vec![
        "email = ?",
        "username = ?",
        "name_first = ?",
        "name_last = ?",
    ];
    let mut binds: Vec<Option<String>> =
        vec![s("email"), s("username"), s("first_name"), s("last_name")];
    if body.get("external_id").is_some() {
        sets.push("external_id = ?");
        binds.push(body.get("external_id").and_then(crate::error::as_str));
    }
    let password = s("password").filter(|p| !p.is_empty());
    if let Some(p) = &password {
        sets.push("password = ?");
        binds.push(Some(crate::crypto::hash_password(p)));
    }
    if let Some(r) = body.get("root_admin").and_then(as_bool) {
        sets.push("root_admin = ?");
        binds.push(Some(if r { "1".into() } else { "0".into() }));
    }
    if let Some(l) = s("language") {
        sets.push("language = ?");
        binds.push(Some(l));
    }
    let sql = format!(
        "UPDATE users SET {}, updated_at = UTC_TIMESTAMP() WHERE id = ?",
        sets.join(", ")
    );
    crate::bind_all!(sqlx::query(&sql), &binds)
        .bind(user.id)
        .execute(&st.db)
        .await?;
    if password.is_some() {
        // End the user's panel sessions too, so a changed password actually
        // locks out whoever was signed in (the password reset flow does this;
        // an admin-driven change must as well).
        sqlx::query("DELETE FROM sessions WHERE user_id = ?")
            .bind(user.id)
            .execute(&st.db)
            .await?;
        revoke_on_nodes(&st, &user);
    }
    let fresh = find(&st, &user.id.to_string()).await?;
    Ok(ok(one(render_users(
        &st,
        &auth,
        vec![fresh],
        Inc::new(&includes(&q, &body)),
    ))
    .await?))
}

pub async fn delete(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let user = find(&st, &id).await?;
    acl(&auth, AppResource::Users, true)?;
    let servers: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM servers WHERE owner_id = ?")
        .bind(user.id)
        .fetch_one(&st.db)
        .await?;
    if servers > 0 {
        return Err(display_err("DisplayException", "Cannot delete a user with active servers attached to their account. Please delete their servers before continuing."));
    }
    revoke_on_nodes(&st, &user);
    sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(user.id)
        .execute(&st.db)
        .await?;
    Ok(no_content())
}

/// Pterodactyl's RevocationListener: disconnect the user from SFTP and
/// websockets on every node they can reach (after a password change or deletion).
fn revoke_on_nodes(st: &AppState, user: &User) {
    let st = st.clone();
    let (uid, uuid) = (user.id, user.uuid.clone());
    tokio::spawn(async move {
        let nodes: Vec<crate::models::Node> = match sqlx::query_as(
            "SELECT * FROM nodes WHERE id IN (SELECT DISTINCT servers.node_id FROM servers LEFT JOIN subusers ON subusers.server_id = servers.id WHERE servers.owner_id = ? OR subusers.user_id = ?)",
        )
        .bind(uid)
        .bind(uid)
        .fetch_all(&st.db)
        .await
        {
            Ok(n) => n,
            Err(e) => return tracing::warn!(error = %e, "could not list nodes to revoke user access"),
        };
        for node in nodes {
            let body = json!({ "user": uuid, "servers": [] });
            if let Err(e) = crate::wings::Wings::new(&st, &node)
                .json(reqwest::Method::POST, "/api/deauthorize-user", Some(&body))
                .await
            {
                tracing::warn!(error = ?e, node = node.id, "could not revoke user access on node");
            }
        }
    });
}
