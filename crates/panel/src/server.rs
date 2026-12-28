//! HTTP server assembly.

use std::net::SocketAddr;
use axum::http::HeaderValue;
use axum::routing::get;
use axum::{middleware, Router};
use tower_http::compression::CompressionLayer;
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::trace::TraceLayer;

use crate::state::AppState;

pub fn router(state: AppState) -> Router {
    let api = Router::new()
        .nest("/api/application", crate::api::application::routes())
        .nest("/api/client", crate::api::client::routes())
        .merge(crate::web::routes())
        .layer(middleware::from_fn_with_state(state.clone(), crate::auth::resolve));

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
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!("Rexactyl {} listening on http://{addr} (APP_URL {})", env!("CARGO_PKG_VERSION"), state.config.app_url);
    // Laravel treats `/api/client/` and `/api/client` the same.
    let app = tower::Layer::layer(&tower_http::normalize_path::NormalizePathLayer::trim_trailing_slash(), app);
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
