//! `/servers/{server}/users` (subusers).

use axum::response::Response;
use serde_json::{json, Map, Value};

use super::common::*;
use super::transform;
use crate::activity::USER_CLASS;
use crate::api::application::rules::Validation;
use crate::crypto;
use crate::error::ApiResult;
use crate::fractal::list;
use crate::models::{Subuser, User};
use crate::state::AppState;

/// `getDefaultPermissions`: the valid requested permissions plus
/// `websocket.connect`, de-duplicated the way PHP's `array_unique` does
/// (which can leave gaps in the keys, stored as a JSON object then).
pub fn default_permissions(input: &Value) -> Value {
    let requested: Vec<String> = match input.get("permissions") {
        Some(Value::Array(a)) => a.iter().filter_map(crate::error::as_str).collect(),
        Some(Value::Object(o)) => o.values().filter_map(crate::error::as_str).collect(),
        _ => vec![],
    };
    let mut merged: Vec<String> = requested
        .into_iter()
        .filter(|p| crate::permissions::is_valid(p))
        .collect();
    merged.push("websocket.connect".into());
    let mut kept: Vec<(usize, String)> = vec![];
    for (i, p) in merged.into_iter().enumerate() {
        if !kept.iter().any(|(_, x)| *x == p) {
            kept.push((i, p));
        }
    }
    if kept.iter().enumerate().all(|(n, (i, _))| n == *i) {
        Value::Array(kept.into_iter().map(|(_, p)| Value::String(p)).collect())
    } else {
        Value::Object(
            kept.into_iter()
                .map(|(i, p)| (i.to_string(), Value::String(p)))
                .collect::<Map<String, Value>>(),
        )
    }
}

fn perm_list(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().filter_map(crate::error::as_str).collect(),
        Value::Object(o) => o.values().filter_map(crate::error::as_str).collect(),
        _ => vec![],
    }
}

/// `SubuserRequest::authorize` minus the permission (checked by the caller).
fn check_request(srv: &Srv, input: Option<&ClientInput>) -> ApiResult<()> {
    if let Some((u, _)) = &srv.target {
        if u.uuid == srv.auth.user.uuid {
            return Err(unauthorized());
        }
    }
    if let Some(input) = input {
        if input.has("permissions") {
            if !matches!(
                input.data.get("permissions"),
                Some(Value::Array(_)) | Some(Value::Object(_)) | Some(Value::Null)
            ) {
                // `validatePermissionsCanBeAssigned(array ...)` gets a non-array: a TypeError.
                return Err(crate::error::ApiError::Internal(anyhow::anyhow!(
                    "permissions must be an array"
                )));
            }
            let me = &srv.auth.user;
            if me.root_admin == 0 && me.id != srv.server.owner_id {
                let mine = srv.permissions();
                let wanted = input
                    .data
                    .get("permissions")
                    .map(perm_list)
                    .unwrap_or_default();
                if wanted.iter().any(|p| !mine.contains(p)) {
                    return Err(http_forbidden("Cannot assign permissions to a subuser that your account does not actively possess."));
                }
            }
        }
    }
    Ok(())
}

pub async fn index(srv: Srv) -> ApiResult<Response> {
    srv.authorize("user.read")?;
    check_request(&srv, None)?;
    let rows: Vec<Subuser> =
        sqlx::query_as("SELECT * FROM subusers WHERE server_id = ? ORDER BY id")
            .bind(srv.server.id)
            .fetch_all(&srv.state.db)
            .await?;
    let users: Vec<User> = sqlx::query_as("SELECT users.* FROM users JOIN subusers ON subusers.user_id = users.id WHERE subusers.server_id = ?").bind(srv.server.id).fetch_all(&srv.state.db).await?;
    let data = rows
        .iter()
        .filter_map(|s| {
            users
                .iter()
                .find(|u| u.id == s.user_id)
                .map(|u| transform::subuser(u, s))
        })
        .collect();
    Ok(ok(list(data)))
}

pub async fn view(srv: Srv) -> ApiResult<Response> {
    srv.authorize("user.read")?;
    check_request(&srv, None)?;
    let (u, s) = srv.target.as_ref().ok_or_else(model_not_found)?;
    Ok(ok(transform::subuser(u, s)))
}

fn mail_later(state: &AppState, to: String, subject: &'static str, body: String) {
    let st = state.clone();
    tokio::spawn(async move {
        if let Err(e) = crate::mail::send(&st, &to, subject, &body).await {
            tracing::warn!(error = %e, "could not send {subject} mail");
        }
    });
}

async fn create_user(srv: &Srv, email: &str) -> ApiResult<User> {
    let st = &srv.state;
    let local = email.split('@').next().unwrap_or("");
    let cleaned: String = local
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.' || *c == '-')
        .collect();
    let username = format!(
        "{}{}",
        cleaned.chars().take(64).collect::<String>(),
        crypto::random_string(3)
    );
    let data = json!({ "email": email, "username": username, "name_first": "Server", "name_last": "Subuser" });
    Validation::new(&data)
        .rules("email", "required|email:strict|between:1,191")
        .rule_list(
            "email",
            vec![crate::api::application::rules::Rule::Unique {
                table: "users",
                column: "email".into(),
                ignore: None,
                wheres: vec![],
            }],
        )
        .rules("username", "required|between:1,191")
        .rule_list(
            "username",
            vec![
                crate::api::application::rules::Rule::Unique {
                    table: "users",
                    column: "username".into(),
                    ignore: None,
                    wheres: vec![],
                },
                crate::api::application::rules::Rule::Username,
            ],
        )
        .run(&st.db)
        .await?;
    let uuid = uuid::Uuid::new_v4().to_string();
    let token = crypto::random_string(64);
    let mut tx = st.db.begin().await?;
    let res = sqlx::query("INSERT INTO users (uuid, username, email, name_first, name_last, password, language, root_admin, use_totp, created_at, updated_at) VALUES (?, ?, ?, 'Server', 'Subuser', ?, 'en', 0, 0, UTC_TIMESTAMP(), UTC_TIMESTAMP())")
        .bind(&uuid)
        .bind(&username)
        .bind(email)
        .bind(crypto::hash_password(&crypto::random_string(30)))
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM password_resets WHERE email = ?")
        .bind(email)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO password_resets (email, token, created_at) VALUES (?, ?, UTC_TIMESTAMP())",
    )
    .bind(email)
    .bind(crypto::hash_password(&token))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let id = res.last_insert_id() as u32;
    let user: User = sqlx::query_as("SELECT * FROM users WHERE id = ?")
        .bind(id)
        .fetch_one(&st.db)
        .await?;
    let app_name = setting(st, "app:name", "APP_NAME", &st.config.app_name).await;
    let enc_email: String = url::form_urlencoded::byte_serialize(email.as_bytes()).collect();
    let body = format!(
        "Hello Server Subuser!\n\nYou are receiving this email because an account has been created for you on {app_name}.\n\nUsername: {username}\nEmail: {email}\n\nSetup Your Account: {}\n",
        st.url(&format!("/auth/password/reset/{token}?email={enc_email}"))
    );
    mail_later(st, email.to_string(), "Account Created", body);
    srv.activity("user:user.create")
        .subject(USER_CLASS, id as u64)
        .props(json!({ "email": user.email, "username": user.username, "admin": false }))
        .log(st)
        .await;
    Ok(user)
}

pub async fn store(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    resource_limit(&srv.state, &srv.server, "subuser")?;
    srv.authorize("user.create")?;
    check_request(&srv, Some(&input))?;
    Validation::new(&input.data)
        .rules("email", "required|email:strict|between:1,191")
        .rules("permissions", "required|array")
        .rules("permissions.*", "string")
        .run_sync()?;
    let st = &srv.state;
    let email = input.str("email").unwrap_or_default();
    let perms = default_permissions(&input.data);
    let existing: Option<User> = sqlx::query_as("SELECT * FROM users WHERE email = ? LIMIT 1")
        .bind(&email)
        .fetch_optional(&st.db)
        .await?;
    let user = match existing {
        Some(u) => {
            if u.id == srv.server.owner_id {
                return Err(display(
                    "UserIsServerOwnerException",
                    "You cannot add the server owner as a subuser for this server.",
                ));
            }
            let n: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM subusers WHERE user_id = ? AND server_id = ?",
            )
            .bind(u.id)
            .bind(srv.server.id)
            .fetch_one(&st.db)
            .await?;
            if n != 0 {
                return Err(display("ServerSubuserExistsException", "A user with that email address is already assigned as a subuser for this server."));
            }
            u
        }
        None => create_user(&srv, &email).await?,
    };
    let res = sqlx::query("INSERT INTO subusers (user_id, server_id, permissions, created_at, updated_at) VALUES (?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())").bind(user.id).bind(srv.server.id).bind(perms.to_string()).execute(&st.db).await?;
    let sub: Subuser = sqlx::query_as("SELECT * FROM subusers WHERE id = ?")
        .bind(res.last_insert_id())
        .fetch_one(&st.db)
        .await?;
    mail_later(
        st,
        user.email.clone(),
        "Added To Server",
        format!(
            "Hello {}!\n\nYou have been added as a subuser for the following server, allowing you certain control over the server.\n\nServer Name: {}\n\nVisit Server: {}\n",
            user.name_first.clone().unwrap_or_default(),
            srv.server.name,
            st.url(&format!("/server/{}", srv.server.uuid_short))
        ),
    );
    srv.activity("server:subuser.create")
        .subject(USER_CLASS, user.id as u64)
        .props(json!({ "email": email, "permissions": perms }))
        .log(st)
        .await;
    Ok(ok(transform::subuser(&user, &sub)))
}

pub async fn update(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("user.update")?;
    check_request(&srv, Some(&input))?;
    Validation::new(&input.data)
        .rules("permissions", "required|array")
        .rules("permissions.*", "string")
        .run_sync()?;
    let st = &srv.state;
    let (user, sub) = srv.target.clone().ok_or_else(model_not_found)?;
    let perms = default_permissions(&input.data);
    let mut new_sorted = perm_list(&perms);
    new_sorted.sort();
    let mut current = super::common::subuser_permissions(&sub);
    current.sort();
    if new_sorted != current {
        sqlx::query(
            "UPDATE subusers SET permissions = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?",
        )
        .bind(perms.to_string())
        .bind(sub.id)
        .execute(&st.db)
        .await?;
        revoke_sftp_access(st, &srv.node, &user.uuid, &srv.server.uuid);
        srv.activity("server:subuser.update")
            .subject(USER_CLASS, user.id as u64)
            .props(
                json!({ "email": user.email, "old": current, "new": new_sorted, "revoked": true }),
            )
            .log(st)
            .await;
    }
    let fresh: Subuser = sqlx::query_as("SELECT * FROM subusers WHERE id = ?")
        .bind(sub.id)
        .fetch_one(&st.db)
        .await?;
    Ok(ok(transform::subuser(&user, &fresh)))
}

pub async fn delete(srv: Srv) -> ApiResult<Response> {
    srv.authorize("user.delete")?;
    check_request(&srv, None)?;
    let st = &srv.state;
    let (user, sub) = srv.target.clone().ok_or_else(model_not_found)?;
    sqlx::query("DELETE FROM subusers WHERE id = ?")
        .bind(sub.id)
        .execute(&st.db)
        .await?;
    revoke_sftp_access(st, &srv.node, &user.uuid, &srv.server.uuid);
    srv.activity("server:subuser.delete")
        .subject(USER_CLASS, user.id as u64)
        .prop("email", user.email.clone())
        .prop("revoked", true)
        .log(st)
        .await;
    mail_later(
        st,
        user.email.clone(),
        "Removed From Server",
        format!("Hello {}.\n\nYou have been removed as a subuser for the following server.\n\nServer Name: {}\n\nVisit Panel: {}\n", user.name_first.clone().unwrap_or_default(), srv.server.name, st.url("/")),
    );
    Ok(no_content())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_permissions_like_php() {
        assert_eq!(
            default_permissions(&json!({"permissions": ["control.console", "bogus"]})),
            json!(["control.console", "websocket.connect"])
        );
        assert_eq!(
            default_permissions(&json!({"permissions": ["websocket.connect", "file.read"]})),
            json!(["websocket.connect", "file.read"])
        );
        assert_eq!(
            default_permissions(
                &json!({"permissions": ["file.read", "file.read", "control.start"]})
            ),
            json!({"0": "file.read", "2": "control.start", "3": "websocket.connect"})
        );
        assert_eq!(
            default_permissions(&json!({})),
            json!(["websocket.connect"])
        );
    }
}
