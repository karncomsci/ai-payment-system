use axum::{Router, http::StatusCode, routing::get};

pub fn routes() -> Router {
    Router::new()
        .route("/api/health/live", get(healthy))
        .route("/api/health/ready", get(healthy))
}

async fn healthy() -> StatusCode {
    StatusCode::NO_CONTENT
}
