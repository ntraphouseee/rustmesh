mod circuit_breaker;
mod config;
mod metrics;
mod router;

use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, HeaderName, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use circuit_breaker::CircuitBreaker;
use config::Config;
use metrics::Metrics;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use uuid::Uuid;

const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;

struct AppState {
    config: Config,
    client: reqwest::Client,
    breaker: Arc<CircuitBreaker>,
    metrics: Metrics,
}

#[tokio::main]
async fn main() {
    let config = Config::from_env();
    let breaker = CircuitBreaker::new(config.cb_failure_threshold, config.cb_recovery_timeout_secs);
    let metrics = Metrics::new(config.service_name.clone());
    let client = reqwest::Client::builder()
        .build()
        .expect("failed to build reqwest client");

    println!(
        "[{}] starting on port {} upstream_v1={} upstream_v2={:?} canary_weight_v2={}",
        config.service_name,
        config.listen_port,
        config.upstream_v1,
        config.upstream_v2,
        config.canary_weight_v2
    );

    let state = Arc::new(AppState {
        config,
        client,
        breaker,
        metrics,
    });

    let listen_port = state.config.listen_port;

    let app = Router::new()
        .route("/health", get(health_handler))
        .route("/metrics", get(metrics_handler))
        .fallback(proxy_handler)
        .with_state(state);

    let addr = format!("0.0.0.0:{}", listen_port);
    let listener = TcpListener::bind(&addr)
        .await
        .unwrap_or_else(|e| panic!("failed to bind {}: {}", addr, e));

    axum::serve(listener, app).await.expect("server error");
}

async fn health_handler(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let cb_state = state.breaker.state();
    let body = serde_json::json!({
        "status": "ok",
        "service": state.config.service_name,
        "circuit_breaker": cb_state.as_str(),
    });
    (StatusCode::OK, Json(body))
}

async fn metrics_handler(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let cb_code = state.breaker.state().as_code();
    let text = state.metrics.render(cb_code);
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; version=0.0.4")],
        text,
    )
}

fn circuit_open_response(service_name: &str) -> Response {
    let body = serde_json::json!({
        "error": "circuit_breaker_open",
        "service": service_name,
    });
    (StatusCode::SERVICE_UNAVAILABLE, Json(body)).into_response()
}

async fn proxy_handler(State(state): State<Arc<AppState>>, req: Request) -> Response {
    if !state.breaker.allow_request() {
        return circuit_open_response(&state.config.service_name);
    }

    let method = req.method().clone();
    let uri = req.uri().clone();
    let path_and_query = uri
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/")
        .to_string();

    let mut headers = req.headers().clone();

    let body_bytes = match axum::body::to_bytes(req.into_body(), MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return (StatusCode::PAYLOAD_TOO_LARGE, "request body too large").into_response();
        }
    };

    headers.remove(header::HOST);
    headers.remove(header::CONTENT_LENGTH);
    headers.remove(header::TRANSFER_ENCODING);

    let request_id = headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    if let Ok(value) = HeaderValue::from_str(&request_id) {
        headers.insert(HeaderName::from_static("x-request-id"), value);
    }
    if let Ok(value) = HeaderValue::from_str(&state.config.service_name) {
        headers.insert(HeaderName::from_static("x-mesh-sidecar"), value);
    }

    let (upstream, base_url) = router::pick_upstream(&state.config);
    let target_url = format!("{}{}", base_url.trim_end_matches('/'), path_and_query);

    let max_attempts = state.config.max_retries + 1;
    let start = Instant::now();

    let mut last_status: u16 = 502;
    let mut last_response: Option<reqwest::Response> = None;
    let mut last_error = false;

    for attempt in 0..max_attempts {
        if attempt > 0 {
            let backoff_ms = state.config.retry_backoff_ms * 2u64.pow(attempt - 1);
            tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
            state.metrics.record_retry();
        }

        let result = state
            .client
            .request(method.clone(), &target_url)
            .headers(headers.clone())
            .body(body_bytes.clone())
            .send()
            .await;

        match result {
            Ok(resp) => {
                let status = resp.status().as_u16();
                last_status = status;
                last_error = false;
                last_response = Some(resp);
                if status < 500 {
                    break;
                }
            }
            Err(_) => {
                last_error = true;
                last_status = 502;
                last_response = None;
            }
        }
    }

    let duration_ms = start.elapsed().as_secs_f64() * 1000.0;
    state
        .metrics
        .record_request(upstream.as_label(), last_status, duration_ms);

    if last_error || last_status >= 500 {
        state.breaker.record_failure();
    } else {
        state.breaker.record_success();
    }

    match last_response {
        Some(resp) => build_proxied_response(resp, &request_id, &state.config.service_name).await,
        None => {
            let body = serde_json::json!({
                "error": "upstream_unreachable",
                "service": state.config.service_name,
            });
            (StatusCode::BAD_GATEWAY, Json(body)).into_response()
        }
    }
}

async fn build_proxied_response(
    resp: reqwest::Response,
    request_id: &str,
    service_name: &str,
) -> Response {
    let status_code =
        StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let upstream_headers = resp.headers().clone();
    let body_bytes = resp.bytes().await.unwrap_or_default();

    let mut builder = Response::builder().status(status_code);

    for (name, value) in upstream_headers.iter() {
        let name_str = name.as_str();
        if name_str.eq_ignore_ascii_case("content-length")
            || name_str.eq_ignore_ascii_case("transfer-encoding")
        {
            continue;
        }
        if let (Ok(header_name), Ok(header_value)) = (
            HeaderName::from_bytes(name.as_str().as_bytes()),
            HeaderValue::from_bytes(value.as_bytes()),
        ) {
            builder = builder.header(header_name, header_value);
        }
    }

    builder = builder.header("x-request-id", request_id);
    builder = builder.header("x-mesh-sidecar", service_name);

    builder
        .body(Body::from(body_bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}
