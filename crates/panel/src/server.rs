//! HTTP server assembly.

use axum::http::HeaderValue;
use axum::routing::get;
use axum::{middleware, Router};
use std::net::SocketAddr;
use tower_http::compression::CompressionLayer;
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::trace::TraceLayer;

use crate::state::AppState;

pub fn router(state: AppState) -> Router {
    let api = Router::new()
        .nest(
            "/api/application",
            crate::api::application::routes()
                .layer(middleware::from_fn_with_state(
                    state.clone(),
                    crate::api::application::require_two_factor,
                ))
                .layer(middleware::from_fn_with_state(
                    state.clone(),
                    application_rate_limit,
                )),
        )
        .nest("/api/client", crate::api::client::routes())
        .merge(crate::web::routes())
        .merge(crate::extensions::public_routes())
        .merge(crate::assistant::public_routes())
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::resolve,
        ));

    Router::new()
        .merge(api)
        // Node daemons authenticate with their own token, not users.
        .nest("/api/remote", crate::api::remote::routes())
        .route("/healthz", get(|| async { "ok" }))
        .fallback(crate::web::static_files)
        .layer(CompressionLayer::new())
        .layer(SetResponseHeaderLayer::if_not_present(axum::http::header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")))
        .layer(TraceLayer::new_for_http().make_span_with(|req: &axum::http::Request<_>| {
            tracing::debug_span!("http", method = %req.method(), path = %req.uri().path())
        }))
        .with_state(state)
}

pub async fn serve(state: AppState) -> anyhow::Result<()> {
    let addr: SocketAddr = state.config.listen.parse()?;
    let app = router(state.clone());
    crate::api::client::start_background(state.clone());
    crate::update::spawn_checker(state.clone());
    match crate::services::locations::ensure_default(&state.db).await {
        Ok(true) => tracing::info!("created the \"Default\" location"),
        Ok(false) => {}
        Err(e) => tracing::warn!("couldn't create the default location: {e:#}"),
    }
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(
        "Ribbon {} listening on http://{addr} (APP_URL {})",
        ribbon_updater::VERSION,
        state.config.app_url
    );
    // Laravel treats `/api/client/` and `/api/client` the same.
    let app = tower::Layer::layer(
        &tower_http::normalize_path::NormalizePathLayer::trim_trailing_slash(),
        app,
    );
    axum::serve(listener, axum::ServiceExt::<axum::extract::Request>::into_make_service_with_connect_info::<SocketAddr>(app))
        .with_graceful_shutdown(async {
            let ctrl_c = tokio::signal::ctrl_c();
            #[cfg(unix)]
            let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal");
            #[cfg(unix)]
            tokio::select! { _ = ctrl_c => {}, _ = term.recv() => {} }
            #[cfg(not(unix))]
            let _ = ctrl_c.await;
            tracing::info!("shutting down");
        })
        .await?;
    Ok(())
}

/// Pterodactyl's `api.application` limiter: APP_API_APPLICATION_RATELIMIT
/// requests per minute per user (default 256).
async fn application_rate_limit(
    axum::extract::State(state): axum::extract::State<AppState>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if req
        .extensions()
        .get::<crate::assistant::Internal>()
        .is_some()
    {
        return next.run(req).await;
    }
    let (parts, body) = req.into_parts();
    let key = match parts.extensions.get::<crate::auth::Auth>() {
        Some(a) => a.user.uuid.clone(),
        None => crate::auth::client_ip(&parts, &state).to_string(),
    };
    let req = axum::extract::Request::from_parts(parts, body);
    let per = crate::api::client::common::env_int(&state, "APP_API_APPLICATION_RATELIMIT", 256)
        .max(1) as u32;
    if !state.limiter.hit(
        &format!("api.application:{key}"),
        per,
        std::time::Duration::from_secs(60),
    ) {
        return crate::error::ApiError::new(
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            "ThrottleRequestsException",
            "Too Many Attempts.",
        )
        .into_response();
    }
    next.run(req).await
}
