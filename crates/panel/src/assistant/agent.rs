//! The loop: ask the model, do what it asks for, show it the result, again,
//! until it has nothing more to do or needs the person.
//!
//! A run belongs to the panel, not to the browser: closing the tab doesn't stop
//! it, and opening the chat again picks it up where it is.

use std::sync::Arc;
use std::time::Duration;

use dashmap::mapref::entry::Entry;
use dashmap::DashMap;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::sync::{broadcast, watch};

use super::chat::{self, Chat, Raw, Status, Tool, Turn};
use super::providers::{self, Delta, Failure, Request, Stop, Target};
use super::tools::{self, Risk};
use super::{connections, Settings};
use crate::auth::Auth;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Answers of the model in one run. Enough for real work, and an end to a loop
/// that goes nowhere.
const MAX_STEPS: usize = 60;
const MAX_RUNS_PER_USER: usize = 3;

pub struct Run {
    user: u32,
    chat: Mutex<Chat>,
    events: broadcast::Sender<Arc<str>>,
    stop: watch::Sender<bool>,
}

static RUNS: Lazy<DashMap<String, Arc<Run>>> = Lazy::new(DashMap::new);

impl Run {
    fn emit(&self, v: Value) {
        let _ = self.events.send(v.to_string().into());
    }
    fn show_last(&self) {
        let mut v = self.chat.lock().view_last();
        v["t"] = json!("turn");
        self.emit(v);
    }
    /// Now, and everything after it, with nothing in between lost.
    pub fn follow(&self) -> (Value, broadcast::Receiver<Arc<str>>) {
        let chat = self.chat.lock();
        (chat.view(true), self.events.subscribe())
    }
    pub fn view(&self) -> Value {
        self.chat.lock().view(true)
    }
    pub fn stop(&self) {
        let _ = self.stop.send(true);
    }
}

pub fn running(id: &str, user: u32) -> Option<Arc<Run>> {
    RUNS.get(id)
        .filter(|r| r.user == user)
        .map(|r| r.value().clone())
}

/// Take the chat from here. Fails if it's already going.
pub fn start(state: AppState, auth: Auth, chat: Chat) -> ApiResult<Value> {
    let user = auth.user.id;
    if RUNS.iter().filter(|r| r.user == user).count() >= MAX_RUNS_PER_USER {
        return Err(ApiError::conflict(
            "The assistant is already working in other chats. Wait for one to finish or stop it.",
        ));
    }
    let run = Arc::new(Run {
        user,
        chat: Mutex::new(chat),
        events: broadcast::channel(2048).0,
        stop: watch::channel(false).0,
    });
    let id = run.chat.lock().id.clone();
    match RUNS.entry(id.clone()) {
        Entry::Occupied(_) => {
            return Err(ApiError::conflict(
                "The assistant is still working on this chat.",
            ))
        }
        Entry::Vacant(e) => e.insert(run.clone()),
    };
    let view = run.view();
    tokio::spawn(async move {
        // In a task of its own, so that a panic can't leave the chat "running".
        let work = tokio::spawn({
            let (run, state) = (run.clone(), state.clone());
            async move { drive(&run, &state, auth).await }
        });
        if work.await.is_err() {
            fail(
                &run,
                "Something went wrong in the panel. Its log has the details.",
            );
        }
        let chat = {
            let mut c = run.chat.lock();
            // Only what waits for the person stays open.
            for t in c.turns.iter_mut().flat_map(|t| t.tools_mut()) {
                if matches!(t.status, Status::Queued | Status::Running) {
                    t.close(Status::Failed, "Stopped before this finished.");
                }
            }
            c.clone()
        };
        if let Err(e) = chat::save(&state, &chat).await {
            tracing::error!(error = ?e, "couldn't save an assistant chat");
        }
        RUNS.remove(&id);
        run.emit(json!({ "t": "end", "chat": chat.view(false) }));
    });
    Ok(view)
}

fn fail(run: &Run, message: &str) {
    let mut c = run.chat.lock();
    match c.turns.last_mut() {
        Some(Turn::Assistant { error, .. }) => *error = Some(message.into()),
        _ => c.turns.push(Turn::Assistant {
            text: String::new(),
            thought: String::new(),
            tools: vec![],
            raw: None,
            error: Some(message.into()),
            model: String::new(),
        }),
    }
}

/// The person as they are now: an admin may have changed what they can do, or
/// turned the assistant off, since the run began.
async fn refresh(state: &AppState, auth: &mut Auth) -> ApiResult<Settings> {
    auth.user = crate::auth::find_user(state, auth.user.id)
        .await?
        .ok_or_else(ApiError::unauthenticated)?;
    super::allowed(state, auth).await
}

async fn drive(run: &Run, state: &AppState, mut auth: Auth) {
    let mut stop = run.stop.subscribe();
    for step in 0..=MAX_STEPS {
        let settings = match refresh(state, &mut auth).await {
            Ok(s) => s,
            Err(e) => return fail(run, &e.message()),
        };
        if !use_tools(run, state, &auth, &settings).await || *stop.borrow() {
            return;
        }
        if step == MAX_STEPS {
            return fail(
                run,
                "That took a lot of steps, so I stopped here. Say \"continue\" to go on.",
            );
        }
        let (conn, model) = {
            let c = run.chat.lock();
            (c.conn.clone(), c.model.clone())
        };
        let target = match connections::target(state, &auth, &settings, &conn, &model).await {
            Ok(t) => t,
            Err(e) => return fail(run, &e.message()),
        };
        if let Err(e) = ask(run, &target, &mut stop).await {
            return fail(run, &e.message);
        }
        let done = {
            let mut c = run.chat.lock();
            let server = c.server();
            let level = c.level.min(settings.level_for(&auth));
            let last = c
                .turns
                .last_mut()
                .map(|t| t.tools_mut())
                .unwrap_or_default();
            for t in last.iter_mut() {
                check(t, server.as_deref(), level, &settings, &auth);
            }
            last.is_empty()
        };
        run.show_last();
        save(run, state).await;
        if done || *stop.borrow() {
            return;
        }
    }
}

async fn save(run: &Run, state: &AppState) {
    let chat = run.chat.lock().clone();
    if let Err(e) = chat::save(state, &chat).await {
        tracing::warn!(error = ?e, "couldn't save an assistant chat");
    }
}

/// Decide what happens to a call the model made: run it, ask, or refuse.
fn check(
    t: &mut Tool,
    server: Option<&str>,
    level: super::Level,
    settings: &Settings,
    auth: &Auth,
) {
    if t.status != Status::Queued {
        return;
    }
    let plan = match tools::plan(&t.name, &t.input, server) {
        Ok(p) => p,
        Err(e) => return t.close(Status::Failed, e),
    };
    t.title = plan.title;
    t.server = plan.server;
    t.risk = plan.risk;
    if let Err(e) = settings.covers(auth, plan.group) {
        return t.close(Status::Denied, e);
    }
    match tools::gate(level, plan.risk) {
        None => {}
        Some(true) => t.status = Status::Asking,
        Some(false) => t.close(
            Status::Denied,
            "This chat may only look, not change anything. Tell the user what you would do; they can pick another access level under the message box.",
        ),
    }
}

/// Run what is ready. False when something waits for the person.
async fn use_tools(run: &Run, state: &AppState, auth: &Auth, settings: &Settings) -> bool {
    loop {
        let next = {
            let mut c = run.chat.lock();
            let server = c.server();
            let level = c.level.min(settings.level_for(auth));
            let Some(turn) = c.turns.last_mut() else {
                return false;
            };
            let Some(t) = turn
                .tools_mut()
                .iter_mut()
                .find(|t| t.status == Status::Queued)
            else {
                return !c.asking();
            };
            // Again, right before doing it: the level or the rules may have
            // changed since, and a yes counts only for what was shown.
            let ok = t.approved;
            check(t, server.as_deref(), level, settings, auth);
            if ok && t.status == Status::Asking {
                t.status = Status::Queued;
            }
            if t.status == Status::Queued {
                t.status = Status::Running;
                Some((t.id.clone(), t.name.clone(), t.input.clone(), server))
            } else {
                None
            }
        };
        run.show_last();
        let Some((id, name, input, server)) = next else {
            continue;
        };
        let result = if *run.stop.borrow() {
            Err("The user stopped this.".to_string())
        } else {
            match tools::plan(&name, &input, server.as_deref()) {
                Ok(p) => tools::run(state, auth, &name, &input, &p).await,
                Err(e) => Err(e),
            }
        };
        {
            let mut c = run.chat.lock();
            let t = c
                .turns
                .last_mut()
                .and_then(|t| t.tools_mut().iter_mut().find(|t| t.id == id));
            if let Some(t) = t {
                match result {
                    Ok(o) => t.close(Status::Done, o),
                    Err(e) => t.close(Status::Failed, tools::trim_output(&e)),
                }
            }
        }
        run.show_last();
        save(run, state).await;
    }
}

/// One answer of the model, added to the chat as it arrives.
async fn ask(run: &Run, target: &Target, stop: &mut watch::Receiver<bool>) -> Result<(), Failure> {
    let mut turns = run.chat.lock().turns.clone();
    let system = run.chat.lock().system.clone();
    run.chat.lock().turns.push(Turn::Assistant {
        text: String::new(),
        thought: String::new(),
        tools: vec![],
        raw: None,
        error: None,
        model: target.model.clone(),
    });
    run.show_last();
    let mut tries = 0;
    let mut stripped = false;
    let reply = loop {
        let request = Request {
            system: &system,
            tools: &tools::SPECS,
            turns: &turns,
        };
        let got = providers::complete(target, &request, stop, &mut |d| {
            let mut c = run.chat.lock();
            let Some(Turn::Assistant { text, thought, .. }) = c.turns.last_mut() else {
                return;
            };
            let v = match d {
                Delta::Text(s) => {
                    text.push_str(s);
                    json!({ "t": "text", "d": s })
                }
                Delta::Thought(s) => {
                    thought.push_str(s);
                    json!({ "t": "thought", "d": s })
                }
            };
            run.emit(v);
        })
        .await;
        match got {
            Ok(r) => break r,
            // Kept reasoning can become unreadable to its own model, for example
            // when an update of the panel changed the tools. Go on without it.
            Err(e) if e.status == 400 && !stripped && forget_raw(&mut turns) => {
                stripped = true;
                forget_raw(&mut run.chat.lock().turns);
            }
            Err(e) if !e.started && tries < 2 && matches!(e.status, 0 | 408 | 429 | 500..=599) => {
                tries += 1;
                let wait = e.retry_after.unwrap_or(2 * tries);
                if wait > 30 {
                    return Err(e);
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(wait)) => {}
                    _ = stop.wait_for(|s| *s) => return Ok(()),
                }
            }
            Err(e) => return Err(e),
        }
    };
    let mut c = run.chat.lock();
    let Some(Turn::Assistant {
        text,
        tools,
        raw,
        error,
        ..
    }) = c.turns.last_mut()
    else {
        return Ok(());
    };
    if reply.stop != Stop::Cancelled {
        *text = reply.text;
    }
    *raw = reply.raw.map(|content| Raw {
        conn: target.conn.clone(),
        model: target.model.clone(),
        content,
    });
    *tools = reply
        .calls
        .into_iter()
        .map(|call| {
            let mut t = Tool {
                id: call.id,
                name: call.name,
                risk: Risk::Read,
                ..Default::default()
            };
            match call.input {
                Ok(v) => t.input = v,
                Err(bad) => {
                    t.input = json!({});
                    t.title = t.name.clone();
                    t.close(
                        Status::Failed,
                        format!("The arguments weren't valid JSON: {bad}"),
                    );
                }
            }
            t
        })
        .collect();
    *error = match reply.stop {
        Stop::Length => Some("The answer got too long and was cut off.".into()),
        Stop::Refused(why) if why.is_empty() => Some(
            "The model declined to answer this. Try saying it differently, or another model."
                .into(),
        ),
        Stop::Refused(why) => Some(format!("The model declined to answer this: {why}")),
        Stop::Done if text.trim().is_empty() && tools.is_empty() => {
            Some("The model gave an empty answer.".into())
        }
        _ => None,
    };
    Ok(())
}

fn forget_raw(turns: &mut [Turn]) -> bool {
    let mut any = false;
    for t in turns {
        if let Turn::Assistant { raw, .. } = t {
            any |= raw.take().is_some();
        }
    }
    any
}
