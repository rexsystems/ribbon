//! `/servers/{server}/schedules` and the schedule runner (Pterodactyl's
//! `p:schedule:process`, `ProcessScheduleService` and `RunTaskJob`).

use std::time::Duration;

use axum::response::Response;
use chrono::{DateTime, Timelike, Utc};
use reqwest::Method;
use serde_json::{json, Value};

use super::common::*;
use super::transform;
use crate::activity::{SCHEDULE_CLASS, TASK_CLASS};
use crate::api::application::rules::{Rule, Validation};
use crate::error::{ApiError, ApiResult};
use crate::fractal::list;
use crate::models::{Node, Schedule, Server, Task};
use crate::state::AppState;

fn invalid_cron() -> ApiError {
    display(
        "DisplayException",
        "The cron data provided does not evaluate to a valid expression.",
    )
}

pub fn task_permission(action: &str, payload: Option<&str>) -> Option<&'static str> {
    match action {
        "command" => Some("control.console"),
        "backup" => Some("backup.create"),
        "power" => super::servers::power_permission(payload.unwrap_or("")),
        _ => None,
    }
}

async fn render_one(st: &AppState, s: &Schedule) -> ApiResult<Value> {
    let tasks = transform::tasks_for(st, &[s.id])
        .await?
        .remove(&s.id)
        .unwrap_or_default();
    Ok(transform::schedule(s, &tasks))
}

async fn load_schedule(st: &AppState, id: u32) -> ApiResult<Schedule> {
    Ok(sqlx::query_as("SELECT * FROM schedules WHERE id = ?")
        .bind(id)
        .fetch_one(&st.db)
        .await?)
}

pub async fn index(srv: Srv) -> ApiResult<Response> {
    srv.authorize("schedule.read")?;
    let rows: Vec<Schedule> =
        sqlx::query_as("SELECT * FROM schedules WHERE server_id = ? ORDER BY id")
            .bind(srv.server.id)
            .fetch_all(&srv.state.db)
            .await?;
    let ids: Vec<u32> = rows.iter().map(|s| s.id).collect();
    let mut tasks = transform::tasks_for(&srv.state, &ids).await?;
    Ok(ok(list(
        rows.iter()
            .map(|s| transform::schedule(s, &tasks.remove(&s.id).unwrap_or_default()))
            .collect(),
    )))
}

pub async fn view(srv: Srv) -> ApiResult<Response> {
    srv.authorize("schedule.read")?;
    let s = srv.schedule.as_ref().ok_or_else(model_not_found)?;
    Ok(ok(render_one(&srv.state, s).await?))
}

fn validate_schedule(input: &ClientInput) -> ApiResult<()> {
    Validation::new(&input.data)
        .rules("name", "required|string|max:191")
        .rules("is_active", "filled|boolean")
        .rules("minute", "required|string")
        .rules("hour", "required|string")
        .rules("day_of_month", "required|string")
        .rules("day_of_week", "required|string")
        .run_sync()
}

fn next_run_from(input: &ClientInput) -> ApiResult<DateTime<Utc>> {
    let f = |k: &str| input.str(k);
    let (Some(mi), Some(h), Some(dm), Some(dw)) =
        (f("minute"), f("hour"), f("day_of_month"), f("day_of_week"))
    else {
        return Err(invalid_cron());
    };
    // A missing month is a type error in Pterodactyl (500).
    let mo = f("month").ok_or_else(|| {
        ApiError::Internal(anyhow::anyhow!("month is required to compute the next run"))
    })?;
    super::cron::next_run(&mi, &h, &dm, &mo, &dw).ok_or_else(invalid_cron)
}

fn cron_fields(input: &ClientInput) -> [Option<String>; 5] {
    ["day_of_week", "month", "day_of_month", "hour", "minute"].map(|k| input.str(k))
}

pub async fn store(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    resource_limit(&srv.state, &srv.server, "schedule")?;
    srv.authorize("schedule.create")?;
    validate_schedule(&input)?;
    let next = next_run_from(&input)?;
    let [dow, month, dom, hour, minute] = cron_fields(&input);
    let st = &srv.state;
    let res = sqlx::query("INSERT INTO schedules (server_id, name, cron_day_of_week, cron_month, cron_day_of_month, cron_hour, cron_minute, is_active, is_processing, only_when_online, next_run_at, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())")
        .bind(srv.server.id)
        .bind(input.str("name"))
        .bind(dow)
        .bind(month)
        .bind(dom)
        .bind(hour)
        .bind(minute)
        .bind(input.boolean("is_active"))
        .bind(input.boolean("only_when_online"))
        .bind(next.naive_utc())
        .execute(&st.db)
        .await?;
    let s = load_schedule(st, res.last_insert_id() as u32).await?;
    srv.activity("server:schedule.create")
        .subject(SCHEDULE_CLASS, s.id as u64)
        .prop("name", s.name.clone())
        .log(st)
        .await;
    Ok(ok(render_one(st, &s).await?))
}

pub async fn update(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    srv.authorize("schedule.update")?;
    validate_schedule(&input)?;
    let s = srv.schedule.clone().ok_or_else(model_not_found)?;
    let next = next_run_from(&input)?;
    let active = input.boolean("is_active");
    let [dow, month, dom, hour, minute] = cron_fields(&input);
    let st = &srv.state;
    sqlx::query("UPDATE schedules SET name = ?, cron_day_of_week = ?, cron_month = ?, cron_day_of_month = ?, cron_hour = ?, cron_minute = ?, is_active = ?, only_when_online = ?, next_run_at = ?, is_processing = IF(?, 0, is_processing), updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(input.str("name"))
        .bind(dow)
        .bind(month)
        .bind(dom)
        .bind(hour)
        .bind(minute)
        .bind(active)
        .bind(input.boolean("only_when_online"))
        .bind(next.naive_utc())
        .bind(s.is_active != active)
        .bind(s.id)
        .execute(&st.db)
        .await?;
    srv.activity("server:schedule.update")
        .subject(SCHEDULE_CLASS, s.id as u64)
        .props(json!({ "name": s.name, "active": active }))
        .log(st)
        .await;
    let fresh = load_schedule(st, s.id).await?;
    Ok(ok(render_one(st, &fresh).await?))
}

pub async fn execute(srv: Srv) -> ApiResult<Response> {
    srv.authorize("schedule.update")?;
    let s = srv.schedule.clone().ok_or_else(model_not_found)?;
    process_schedule(&srv.state, &s, true).await?;
    srv.activity("server:schedule.execute")
        .subject(SCHEDULE_CLASS, s.id as u64)
        .prop("name", s.name.clone())
        .log(&srv.state)
        .await;
    Ok(accepted())
}

pub async fn delete(srv: Srv) -> ApiResult<Response> {
    srv.authorize("schedule.delete")?;
    let s = srv.schedule.clone().ok_or_else(model_not_found)?;
    let mut tx = srv.state.db.begin().await?;
    sqlx::query("DELETE FROM tasks WHERE schedule_id = ?")
        .bind(s.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM schedules WHERE id = ?")
        .bind(s.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    srv.activity("server:schedule.delete")
        .subject(SCHEDULE_CLASS, s.id as u64)
        .prop("name", s.name.clone())
        .log(&srv.state)
        .await;
    Ok(no_content())
}

// ---------------------------------------------------------------- tasks

fn authorize_task(srv: &Srv, input: &ClientInput) -> ApiResult<()> {
    srv.authorize("schedule.update")?;
    let action = input.str("action").unwrap_or_default();
    let payload = input.str("payload");
    if let Some(p) = task_permission(&action, payload.as_deref()) {
        srv.authorize(p)?;
    }
    Ok(())
}

fn validate_task(input: &ClientInput) -> ApiResult<()> {
    let mut v = Validation::new(&input.data)
        .rules("action", "required|in:command,power,backup")
        .rules("payload", "required_unless:action,backup|string|nullable")
        .rules("time_offset", "required|numeric|min:0|max:900")
        .rules("sequence_id", "sometimes|required|numeric|min:1")
        .rules("continue_on_failure", "sometimes|required|boolean");
    if input.str("action").as_deref() == Some("power") {
        v = v.rule_list(
            "payload",
            vec![Rule::Custom {
                name: "in",
                check: Box::new(|x: &Value| {
                    crate::error::as_str(x)
                        .map(|s| ["start", "stop", "restart", "kill"].contains(&s.as_str()))
                        .unwrap_or(false)
                }),
                message: "The selected :attribute is invalid.".into(),
            }],
        );
    }
    v.run_sync()
}

/// Laravel `$request->integer()`.
fn integer(input: &ClientInput, key: &str) -> Option<i64> {
    input.get(key).map(|v| match v {
        Value::Number(n) => n
            .as_i64()
            .unwrap_or_else(|| n.as_f64().unwrap_or(0.0) as i64),
        Value::Bool(b) => *b as i64,
        Value::String(s) => {
            let t = s.trim_start();
            let end = t
                .char_indices()
                .take_while(|(i, c)| c.is_ascii_digit() || (*i == 0 && (*c == '-' || *c == '+')))
                .map(|(i, c)| i + c.len_utf8())
                .last()
                .unwrap_or(0);
            t[..end].parse().unwrap_or(0)
        }
        _ => 0,
    })
}

fn offset_value(input: &ClientInput) -> i64 {
    input
        .get("time_offset")
        .and_then(crate::api::application::rules::php_number)
        .map(|f| f as i64)
        .unwrap_or(0)
}

pub async fn task_store(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    authorize_task(&srv, &input)?;
    validate_task(&input)?;
    let st = &srv.state;
    let s = srv.schedule.clone().ok_or_else(model_not_found)?;
    let limit = env_int(st, "PTERODACTYL_PER_SCHEDULE_TASK_LIMIT", 10);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE schedule_id = ?")
        .bind(s.id)
        .fetch_one(&st.db)
        .await?;
    if count >= limit {
        return Err(display("ServiceLimitExceededException", format!("Schedules may not have more than {limit} tasks associated with them. Creating this task would put this schedule over the limit.")));
    }
    let action = input.str("action").unwrap_or_default();
    if srv.server.backup_limit == 0 && action == "backup" {
        return Err(http_forbidden(
            "A backup task cannot be created when the server's backup limit is set to 0.",
        ));
    }
    let last: Option<u32> =
        sqlx::query_scalar("SELECT MAX(sequence_id) FROM tasks WHERE schedule_id = ?")
            .bind(s.id)
            .fetch_one(&st.db)
            .await?;
    let mut tx = st.db.begin().await?;
    let mut sequence = last.unwrap_or(0) as i64 + 1;
    let requested = integer(&input, "sequence_id").unwrap_or(sequence).max(1);
    if requested < sequence {
        sqlx::query("UPDATE tasks SET sequence_id = sequence_id + 1, updated_at = UTC_TIMESTAMP() WHERE schedule_id = ? AND sequence_id >= ?").bind(s.id).bind(requested).execute(&mut *tx).await?;
        sequence = requested;
    }
    let payload = input.str("payload").unwrap_or_default();
    let res = sqlx::query("INSERT INTO tasks (schedule_id, sequence_id, action, payload, time_offset, is_queued, continue_on_failure, created_at, updated_at) VALUES (?, ?, ?, ?, ?, 0, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())")
        .bind(s.id)
        .bind(sequence)
        .bind(&action)
        .bind(&payload)
        .bind(offset_value(&input))
        .bind(input.boolean("continue_on_failure"))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let t: Task = sqlx::query_as("SELECT * FROM tasks WHERE id = ?")
        .bind(res.last_insert_id())
        .fetch_one(&st.db)
        .await?;
    srv.activity("server:task.create")
        .subject(SCHEDULE_CLASS, s.id as u64)
        .subject(TASK_CLASS, t.id as u64)
        .props(json!({ "name": s.name, "action": t.action, "payload": t.payload }))
        .log(st)
        .await;
    Ok(ok(transform::task(&t)))
}

pub async fn task_update(srv: Srv, input: ClientInput) -> ApiResult<Response> {
    authorize_task(&srv, &input)?;
    validate_task(&input)?;
    let st = &srv.state;
    let s = srv.schedule.clone().ok_or_else(model_not_found)?;
    let t = srv.task.clone().ok_or_else(model_not_found)?;
    if srv.server.backup_limit == 0 && input.str("action").as_deref() == Some("backup") {
        return Err(http_forbidden(
            "A backup task cannot be created when the server's backup limit is set to 0.",
        ));
    }
    let current = t.sequence_id as i64;
    let sequence = integer(&input, "sequence_id").unwrap_or(current).max(1);
    let mut tx = st.db.begin().await?;
    if sequence < current {
        sqlx::query("UPDATE tasks SET sequence_id = sequence_id + 1, updated_at = UTC_TIMESTAMP() WHERE schedule_id = ? AND sequence_id >= ? AND sequence_id < ?").bind(s.id).bind(sequence).bind(current).execute(&mut *tx).await?;
    } else if sequence > current {
        sqlx::query("UPDATE tasks SET sequence_id = sequence_id - 1, updated_at = UTC_TIMESTAMP() WHERE schedule_id = ? AND sequence_id > ? AND sequence_id <= ?").bind(s.id).bind(current).bind(sequence).execute(&mut *tx).await?;
    }
    sqlx::query("UPDATE tasks SET sequence_id = ?, action = ?, payload = ?, time_offset = ?, continue_on_failure = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(sequence)
        .bind(input.str("action"))
        .bind(input.str("payload").unwrap_or_default())
        .bind(offset_value(&input))
        .bind(input.boolean("continue_on_failure"))
        .bind(t.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    srv.activity("server:task.update")
        .subject(SCHEDULE_CLASS, s.id as u64)
        .subject(TASK_CLASS, t.id as u64)
        .props(json!({ "name": s.name, "action": t.action, "payload": t.payload }))
        .log(st)
        .await;
    let fresh: Task = sqlx::query_as("SELECT * FROM tasks WHERE id = ?")
        .bind(t.id)
        .fetch_one(&st.db)
        .await?;
    Ok(ok(transform::task(&fresh)))
}

pub async fn task_delete(srv: Srv) -> ApiResult<Response> {
    let s = srv.schedule.clone().ok_or_else(model_not_found)?;
    let t = srv.task.clone().ok_or_else(model_not_found)?;
    if !srv.can("schedule.update") {
        return Err(http_forbidden(
            "You do not have permission to perform this action.",
        ));
    }
    let st = &srv.state;
    sqlx::query("UPDATE tasks SET sequence_id = sequence_id - 1, updated_at = UTC_TIMESTAMP() WHERE schedule_id = ? AND sequence_id > ?").bind(s.id).bind(t.sequence_id).execute(&st.db).await?;
    sqlx::query("DELETE FROM tasks WHERE id = ?")
        .bind(t.id)
        .execute(&st.db)
        .await?;
    srv.activity("server:task.delete")
        .subject(SCHEDULE_CLASS, s.id as u64)
        .subject(TASK_CLASS, t.id as u64)
        .prop("name", s.name.clone())
        .log(st)
        .await;
    Ok(no_content())
}

// ---------------------------------------------------------------- runner

fn next_run_of(s: &Schedule) -> Option<DateTime<Utc>> {
    super::cron::next_run(
        &s.cron_minute,
        &s.cron_hour,
        &s.cron_day_of_month,
        &s.cron_month,
        &s.cron_day_of_week,
    )
}

async fn unqueue(st: &AppState, task_id: u32) {
    let _ =
        sqlx::query("UPDATE tasks SET is_queued = 0, updated_at = UTC_TIMESTAMP() WHERE id = ?")
            .bind(task_id)
            .execute(&st.db)
            .await;
}

async fn mark_complete(st: &AppState, schedule_id: u32) {
    let _ = sqlx::query("UPDATE schedules SET is_processing = 0, last_run_at = UTC_TIMESTAMP(), updated_at = UTC_TIMESTAMP() WHERE id = ?").bind(schedule_id).execute(&st.db).await;
}

/// `RunTaskJob::failed()`.
async fn task_failed(st: &AppState, t: &Task) {
    unqueue(st, t.id).await;
    mark_complete(st, t.schedule_id).await;
}

async fn node_for(st: &AppState, server: &Server) -> ApiResult<Node> {
    crate::wings::node_by_id(st, server.node_id).await
}

fn is_daemon_error(e: &ApiError) -> bool {
    matches!(
        e,
        ApiError::Http {
            code: "DaemonConnectionException",
            ..
        }
    )
}

/// False as well when the node doesn't answer.
async fn is_online(st: &AppState, server_id: u32) -> ApiResult<bool> {
    let server = crate::services::servers::load(st, server_id).await?;
    let node = node_for(st, &server).await?;
    let d = Daemon {
        state: st,
        node: &node,
    };
    let path = format!("/api/servers/{}", server.uuid);
    let Ok(details) = d.call_raw(Method::GET, &path, None).await else {
        return Ok(false);
    };
    let state = details.get("state").and_then(|v| v.as_str());
    Ok(!matches!(state, None | Some("offline" | "stopping")))
}

/// `ProcessScheduleService::handle`.
pub async fn process_schedule(st: &AppState, s: &Schedule, now: bool) -> ApiResult<()> {
    let first: Option<Task> =
        sqlx::query_as("SELECT * FROM tasks WHERE schedule_id = ? ORDER BY sequence_id LIMIT 1")
            .bind(s.id)
            .fetch_optional(&st.db)
            .await?;
    let Some(task) = first else {
        return Err(display(
            "DisplayException",
            "Cannot process schedule for task execution: no tasks are registered.",
        ));
    };
    let next = next_run_of(s).ok_or_else(|| {
        ApiError::Internal(anyhow::anyhow!(
            "schedule {} has an invalid cron expression",
            s.id
        ))
    })?;
    let mut tx = st.db.begin().await?;
    let claimed = sqlx::query("UPDATE schedules SET is_processing = 1, next_run_at = ?, updated_at = UTC_TIMESTAMP() WHERE id = ? AND (? OR is_processing = 0)").bind(next.naive_utc()).bind(s.id).bind(now).execute(&mut *tx).await?;
    if claimed.rows_affected() == 0 {
        // Another panel instance picked it up first.
        return Ok(());
    }
    sqlx::query("UPDATE tasks SET is_queued = 1, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(task.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    if s.only_when_online != 0 {
        match is_online(st, s.server_id).await {
            Ok(true) => {}
            other => {
                task_failed(st, &task).await;
                return other.map(|_| ());
            }
        }
    }

    if now {
        if let Err(e) = run_task(st.clone(), task.clone(), true).await {
            task_failed(st, &task).await;
            return Err(e);
        }
    } else {
        spawn_task(st.clone(), task, false);
    }
    Ok(())
}

/// Queue a task to run after its time offset.
fn spawn_task(st: AppState, task: Task, manual: bool) {
    let wait = Duration::from_secs(task.time_offset as u64);
    spawn_task_in(st, task, wait, manual);
}

fn spawn_task_in(st: AppState, task: Task, wait: Duration, manual: bool) {
    tokio::spawn(async move {
        tokio::time::sleep(wait).await;
        if let Err(e) = run_task(st.clone(), task.clone(), manual).await {
            tracing::warn!(task = task.id, schedule = task.schedule_id, error = ?e, "schedule task failed");
            task_failed(&st, &task).await;
        }
    });
}

/// `RunTaskJob::handle`.
fn run_task(
    st: AppState,
    task: Task,
    manual: bool,
) -> futures::future::BoxFuture<'static, ApiResult<()>> {
    Box::pin(async move {
        let Some(task) = sqlx::query_as::<_, Task>("SELECT * FROM tasks WHERE id = ?")
            .bind(task.id)
            .fetch_optional(&st.db)
            .await?
        else {
            return Ok(());
        };
        // Whoever takes it off the queue runs it: another panel on this database, or
        // this one after a restart, may be waiting for the same task.
        let taken = sqlx::query("UPDATE tasks SET is_queued = 0, updated_at = UTC_TIMESTAMP() WHERE id = ? AND is_queued = 1")
            .bind(task.id)
            .execute(&st.db)
            .await?;
        if taken.rows_affected() == 0 {
            return Ok(());
        }
        let schedule = load_schedule(&st, task.schedule_id).await?;
        if !schedule.is_active && !manual {
            mark_complete(&st, schedule.id).await;
            return Ok(());
        }
        let server = crate::services::servers::load(&st, schedule.server_id).await?;
        if server.status.is_some() {
            task_failed(&st, &task).await;
            return Ok(());
        }
        let node = node_for(&st, &server).await?;
        let d = Daemon {
            state: &st,
            node: &node,
        };
        let result: ApiResult<()> = match task.action.as_str() {
            "power" => d
                .call(
                    Method::POST,
                    &format!("/api/servers/{}/power", server.uuid),
                    Some(&json!({ "action": task.payload })),
                )
                .await
                .map(|_| ()),
            "command" => d
                .call(
                    Method::POST,
                    &format!("/api/servers/{}/commands", server.uuid),
                    Some(&json!({ "commands": [task.payload] })),
                )
                .await
                .map(|_| ()),
            "backup" => {
                let ignored = task.payload.split('\n').map(String::from).collect();
                super::backups::initiate_backup(&st, &server, &node, None, ignored, false, true)
                    .await
                    .map(|_| ())
            }
            other => Err(ApiError::Internal(anyhow::anyhow!(
                "Invalid task action provided: {other}"
            ))),
        };
        if let Err(e) = result {
            if !(task.continue_on_failure != 0 && is_daemon_error(&e)) {
                return Err(e);
            }
        }
        let next: Option<Task> = sqlx::query_as("SELECT * FROM tasks WHERE schedule_id = ? AND sequence_id > ? ORDER BY sequence_id ASC LIMIT 1").bind(task.schedule_id).bind(task.sequence_id).fetch_optional(&st.db).await?;
        match next {
            None => mark_complete(&st, task.schedule_id).await,
            Some(n) => {
                sqlx::query(
                    "UPDATE tasks SET is_queued = 1, updated_at = UTC_TIMESTAMP() WHERE id = ?",
                )
                .bind(n.id)
                .execute(&st.db)
                .await?;
                spawn_task(st.clone(), n, manual);
            }
        }
        Ok(())
    })
}

/// A task this late isn't made up for any more: "restart" hours after the warning about
/// it would surprise people.
const TOO_LATE: i64 = 600;

/// How long a task queued at `queued` still has to wait, or None when its time passed
/// too long ago.
fn time_left(queued: DateTime<Utc>, offset: i64, now: DateTime<Utc>) -> Option<Duration> {
    let left = offset - (now - queued).num_seconds();
    (left > -TOO_LATE).then(|| Duration::from_secs(left.max(0) as u64))
}

/// Waiting tasks are only in this process. After a restart (an update is one too) this
/// goes on with them where they were, and frees schedules that would otherwise stay
/// marked as running and never run again.
async fn resume(st: &AppState) -> ApiResult<()> {
    let open: Vec<Schedule> =
        sqlx::query_as("SELECT * FROM schedules WHERE is_processing = 1 ORDER BY id")
            .fetch_all(&st.db)
            .await?;
    for s in open {
        let task: Option<Task> = sqlx::query_as("SELECT * FROM tasks WHERE schedule_id = ? AND is_queued = 1 ORDER BY sequence_id LIMIT 1")
            .bind(s.id)
            .fetch_optional(&st.db)
            .await?;
        let left = task.as_ref().and_then(|t| {
            let queued = t.updated_at?;
            time_left(queued, t.time_offset as i64, Utc::now())
        });
        match (task, left) {
            (Some(t), Some(left)) => {
                tracing::info!(
                    schedule = s.id,
                    task = t.id,
                    ?left,
                    "going on with a schedule the restart interrupted"
                );
                spawn_task_in(st.clone(), t, left, false);
            }
            (task, _) => {
                tracing::info!(
                    schedule = s.id,
                    "a schedule was interrupted, it runs again at its next time"
                );
                if let Some(t) = task {
                    unqueue(st, t.id).await;
                }
                mark_complete(st, s.id).await;
            }
        }
    }
    Ok(())
}

/// One pass of `p:schedule:process`.
pub async fn process_due(st: &AppState) -> ApiResult<usize> {
    let due: Vec<Schedule> = sqlx::query_as(
        "SELECT schedules.* FROM schedules JOIN servers ON servers.id = schedules.server_id
         WHERE servers.status IS NULL AND schedules.is_active = 1 AND schedules.is_processing = 0 AND schedules.next_run_at <= UTC_TIMESTAMP()
           AND EXISTS (SELECT 1 FROM tasks WHERE tasks.schedule_id = schedules.id)",
    )
    .fetch_all(&st.db)
    .await?;
    let n = due.len();
    for s in due {
        if let Err(e) = process_schedule(st, &s, false).await {
            tracing::error!(schedule = s.id, error = ?e, "An error was encountered while processing Schedule #{}", s.id);
        }
    }
    Ok(n)
}

/// Every minute, on the minute.
pub fn start(st: AppState) {
    tokio::spawn(async move {
        if let Err(e) = resume(&st).await {
            tracing::error!(error = ?e, "could not look for interrupted schedules");
        }
        loop {
            let now = Utc::now();
            let wait = 60 - now.second() as u64;
            tokio::time::sleep(Duration::from_millis(
                wait * 1000 - (now.nanosecond() as u64 / 1_000_000).min(999),
            ))
            .await;
            match process_due(&st).await {
                Ok(0) => {}
                Ok(n) => tracing::info!("processed {n} due schedule(s)"),
                Err(e) => tracing::warn!(error = ?e, "schedule runner pass failed"),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restart_goes_on_with_the_wait() {
        let queued = Utc::now();
        let after = |s: i64| queued + chrono::Duration::seconds(s);
        let secs = |s| Some(Duration::from_secs(s));
        assert_eq!(time_left(queued, 300, after(100)), secs(200));
        // Due while the panel was away for a moment.
        assert_eq!(time_left(queued, 300, after(330)), secs(0));
        assert_eq!(time_left(queued, 0, after(5)), secs(0));
        // The panel was off for hours.
        assert_eq!(time_left(queued, 300, after(7200)), None);
    }
}
