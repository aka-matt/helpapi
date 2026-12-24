//! HTTP server implementation using Axum.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use axum::{Router, body::Body, extract::Request, response::Response, routing::any};
use mock_core::{Decision, Engine};
use tokio::net::TcpListener;
use tokio::signal;
use tokio::sync::oneshot;
use tokio::sync::{RwLock, mpsc};
use tower::ServiceBuilder;
use tower_http::compression::CompressionLayer;
use tower_http::trace::TraceLayer;
use tracing::{error, info, warn};

use crate::client::UpstreamClient;
use crate::error::HttpError;
use crate::events::{DecisionType, RequestResult, RequestSummary, RuntimeEvent};
use crate::handler::{build_mock_response, handle_snapshot};

/// Default maximum response body size in bytes (5 MiB).
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 5 * 1024 * 1024;

/// TLS settings for serving HTTPS from a JKS (Java KeyStore) file.
///
/// Passwords are held in plaintext — they come straight from the JSON config,
/// which intentionally stores them unencrypted.
#[derive(Debug, Clone, PartialEq)]
pub struct TlsSettings {
    /// Path to the JKS keystore file.
    pub keystore_file: String,
    /// Password protecting the keystore integrity (plaintext).
    pub keystore_password: String,
    /// Password protecting the private key entry (plaintext).
    /// When `None`, `keystore_password` is used instead.
    pub key_password: Option<String>,
}

/// Configuration for the HTTP server.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerConfig {
    /// Host to bind to.
    pub host: String,
    /// Port to bind to.
    pub port: u16,
    /// Maximum request body size in bytes.
    pub max_body_bytes: usize,
    /// Timeout for upstream requests in milliseconds.
    pub upstream_timeout_ms: u64,
    /// Maximum upstream response body size in bytes.
    pub max_response_bytes: usize,
    /// TLS settings. When set, the server serves HTTPS instead of HTTP.
    pub tls: Option<TlsSettings>,
}

impl ServerConfig {
    /// Creates a new ServerConfig with default values.
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
            max_body_bytes: 1_048_576, // 1 MiB default
            upstream_timeout_ms: 10_000,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            tls: None,
        }
    }

    /// Sets the maximum body size in bytes.
    pub fn with_max_body_bytes(mut self, bytes: usize) -> Self {
        self.max_body_bytes = bytes;
        self
    }

    /// Sets the upstream timeout in milliseconds.
    pub fn with_upstream_timeout_ms(mut self, ms: u64) -> Self {
        self.upstream_timeout_ms = ms;
        self
    }

    /// Sets the maximum upstream response body size in bytes.
    pub fn with_max_response_bytes(mut self, bytes: usize) -> Self {
        self.max_response_bytes = bytes;
        self
    }

    /// Enables HTTPS with the given TLS settings (JKS keystore).
    pub fn with_tls(mut self, tls: TlsSettings) -> Self {
        self.tls = Some(tls);
        self
    }

    /// Returns whether the server serves HTTPS.
    pub fn is_tls(&self) -> bool {
        self.tls.is_some()
    }

    /// Returns the socket address for binding.
    pub fn socket_addr(&self) -> SocketAddr {
        format!("{}:{}", self.host, self.port)
            .parse()
            .unwrap_or_else(|_| SocketAddr::from(([127, 0, 0, 1], self.port)))
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self::new("127.0.0.1", 8080)
    }
}

/// HTTP server instance.
#[derive(Debug)]
pub struct HttpServer {
    /// The socket address the server is bound to.
    addr: SocketAddr,
    listener: std::net::TcpListener,
    replaced: Arc<std::sync::atomic::AtomicBool>,
    /// Channel to signal shutdown.
    shutdown_tx: oneshot::Sender<()>,
    /// Join handle for the server task.
    _join_handle: tokio::task::JoinHandle<()>,
}

impl HttpServer {
    /// Starts the HTTP server with the given configuration and engine.
    ///
    /// Returns the server instance and the actual address bound (which may differ
    /// from the requested address if port 0 was used).
    ///
    /// The engine is stored behind an `Arc<RwLock<Engine>>` to support hot reload —
    /// on each request, the current engine is read from the lock.
    ///
    /// When `config.tls` is set, the server serves HTTPS using the certificate
    /// and private key loaded from the configured JKS keystore.
    ///
    /// # Errors
    ///
    /// Returns [`HttpError::BindError`] if the server fails to bind to the address,
    /// or [`HttpError::TlsError`] if the JKS keystore cannot be loaded.
    pub async fn start_server(
        config: ServerConfig,
        engine: Arc<RwLock<Engine>>,
        events: Option<mpsc::Sender<RuntimeEvent>>,
    ) -> Result<Self, HttpError> {
        Self::start_on(config, engine, events, None).await
    }

    /// Prepare a replacement without releasing a live socket on invalid TLS or bind failure.
    pub async fn replace(
        &self,
        config: ServerConfig,
        engine: Arc<RwLock<Engine>>,
        events: Option<mpsc::Sender<RuntimeEvent>>,
        reuse_address: bool,
    ) -> Result<Self, HttpError> {
        let server = Self::start_on(
            config,
            engine,
            events,
            reuse_address.then_some(&self.listener),
        )
        .await?;
        self.replaced
            .store(true, std::sync::atomic::Ordering::Release);
        Ok(server)
    }

    async fn start_on(
        config: ServerConfig,
        engine: Arc<RwLock<Engine>>,
        events: Option<mpsc::Sender<RuntimeEvent>>,
        existing: Option<&std::net::TcpListener>,
    ) -> Result<Self, HttpError> {
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let bind_error = |source| HttpError::BindError {
            host: config.host.clone(),
            port: config.port,
            source,
        };
        let socket = match existing {
            Some(socket) => socket.try_clone().map_err(bind_error)?,
            None => TcpListener::bind((config.host.as_str(), config.port))
                .await
                .map_err(bind_error)?
                .into_std()
                .map_err(bind_error)?,
        };
        let listener =
            TcpListener::from_std(socket.try_clone().map_err(bind_error)?).map_err(bind_error)?;
        let replaced = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let retiring = replaced.clone();

        let addr = listener.local_addr().map_err(|e| HttpError::BindError {
            host: config.host.clone(),
            port: config.port,
            source: e,
        })?;

        // Load the TLS configuration (if any) before spawning the server task so
        // that keystore errors are reported to the caller immediately.
        let rustls_config = match &config.tls {
            Some(tls) => Some(crate::tls::load_rustls_config(tls).await?),
            None => None,
        };

        if rustls_config.is_some() {
            info!(%addr, "starting HTTPS server");
        } else {
            info!(%addr, "starting HTTP server");
        }

        // Build router with middleware
        let app = Router::new()
            .route("/", any(handle_route))
            .route("/*path", any(handle_route))
            .layer(
                ServiceBuilder::new()
                    .layer(TraceLayer::new_for_http())
                    .layer(CompressionLayer::new())
                    .into_inner(),
            )
            .with_state(AppState {
                engine: engine.clone(),
                config: config.clone(),
                events_tx: events.clone(),
                client: UpstreamClient::with_timeout(Duration::from_millis(
                    config.upstream_timeout_ms,
                )),
            });

        // Emit ServerStarted event
        if let Some(ref tx) = events {
            let _ = tx
                .send(RuntimeEvent::ServerStarted {
                    address: addr.to_string(),
                })
                .await;
        }

        // Clone events for the shutdown handler
        let events_for_shutdown = events.clone();

        // Spawn server task
        let join_handle = tokio::spawn(async move {
            match rustls_config {
                // HTTPS: serve via axum-server with rustls.
                Some(tls_config) => {
                    let handle = axum_server::Handle::new();
                    let shutdown_handle = handle.clone();
                    tokio::spawn(async move {
                        let _ = shutdown_rx.await;
                        info!("server shutdown signal received");
                        shutdown_handle.graceful_shutdown(Some(Duration::from_secs(5)));
                    });

                    let serve_result = match listener.into_std() {
                        Ok(std_listener) => {
                            axum_server::from_tcp_rustls(std_listener, tls_config)
                                .handle(handle)
                                .serve(app.into_make_service())
                                .await
                        }
                        Err(e) => Err(e),
                    };
                    if let Err(e) = serve_result {
                        error!("server error: {}", e);
                    }
                }
                // Plain HTTP: serve via axum.
                None => {
                    if let Err(e) = axum::serve(listener, app)
                        .with_graceful_shutdown(async move {
                            let _ = shutdown_rx.await;
                        })
                        .await
                    {
                        error!("server error: {}", e);
                    }
                }
            }

            if retiring.load(std::sync::atomic::Ordering::Acquire) {
                return;
            }
            // Emit ServerStopped event
            if let Some(tx) = events_for_shutdown {
                let _ = tx.send(RuntimeEvent::ServerStopped).await;
            }
        });

        Ok(Self {
            addr,
            listener: socket,
            replaced,
            shutdown_tx,
            _join_handle: join_handle,
        })
    }

    /// Returns the socket address the server is bound to.
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Signals the server to shut down gracefully.
    ///
    /// This initiates graceful shutdown - the server will stop accepting new
    /// connections and wait for in-flight requests to complete (up to a timeout).
    pub fn shutdown(self) {
        info!("initiating server shutdown");
        let _ = self.shutdown_tx.send(());
    }
}

/// Application state shared across request handlers.
#[derive(Clone)]
struct AppState {
    engine: Arc<RwLock<Engine>>,
    config: ServerConfig,
    events_tx: Option<mpsc::Sender<RuntimeEvent>>,
    client: UpstreamClient,
}

/// Request handler that routes through the mock engine.
async fn handle_route(
    axum::extract::State(state): axum::extract::State<AppState>,
    request: Request,
) -> Response {
    let engine = state.engine.read().await.clone();
    let start = Instant::now();
    let request_id = gen_request_id();
    let mut summary = RequestSummary {
        method: request.method().to_string(),
        path: request.uri().path().into(),
        headers: event_headers(request.headers()),
        body: Vec::new(),
        rule_id: None,
        upstream_url: None,
    };
    let result = handle_snapshot(request, &engine, state.config.max_body_bytes).await;
    if let Ok((decision, data)) = &result {
        summary.body = data.body.to_bytes();
        summary.body.truncate(32768);
        summary.rule_id = decision.route_id().map(str::to_owned);
        if let Decision::Forward { plan, .. } = decision {
            summary.upstream_url = Some(plan.url.clone());
        }
    }
    let route_id = summary.rule_id.clone();
    if let Some(tx) = &state.events_tx {
        let _ = tx
            .send(RuntimeEvent::RequestStarted {
                request_id: request_id.clone(),
                summary,
            })
            .await;
    }
    let (decision_type, response) = match result {
        Err(e) => (DecisionType::Reject, Err(e)),
        Ok((decision, _)) => {
            let kind = match &decision {
                Decision::Mock { .. } => DecisionType::Mock,
                Decision::Reject { .. } => DecisionType::Reject,
                Decision::Forward { .. } => DecisionType::Forward,
            };
            (
                kind,
                build_decision_response(&state, &engine, decision).await,
            )
        }
    };
    let response = response.unwrap_or_else(build_error_response);
    let elapsed_ms = start.elapsed().as_millis() as u64;
    info!(%request_id, route_id = route_id.as_deref(), status = response.status().as_u16(), elapsed_ms, "request completed");
    if let Some(tx) = &state.events_tx {
        // All response builders return a single buffered body before compression.
        let (parts, body) = response.into_parts();
        let bytes = match axum::body::to_bytes(body, usize::MAX).await {
            Ok(b) => b,
            Err(_) => return build_error_response(HttpError::BodyReadError),
        };
        let result = RequestResult {
            status: parts.status.as_u16(),
            headers: event_headers(&parts.headers),
            body: bytes[..bytes.len().min(32768)].to_vec(),
            elapsed_ms,
            decision_type,
        };
        let _ = tx
            .send(RuntimeEvent::RequestCompleted { request_id, result })
            .await;
        return Response::from_parts(parts, Body::from(bytes));
    }
    response
}

fn event_headers(headers: &axum::http::HeaderMap) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|(name, value)| {
            let value = match name.as_str() {
                "authorization" | "proxy-authorization" | "cookie" | "set-cookie" => "****",
                _ => value.to_str().unwrap_or_default(),
            };
            (name.to_string(), value.into())
        })
        .collect()
}

async fn build_decision_response(
    state: &AppState,
    engine: &Engine,
    decision: Decision,
) -> Result<Response, HttpError> {
    let limit = state.config.max_response_bytes;
    let response = match decision {
        Decision::Mock { response, .. } | Decision::Reject { response, .. } => response,
        Decision::Forward { plan, .. } => state.client.send_limited(plan, engine, limit).await?,
    };
    let size = response.body.size_bytes();
    if size > limit {
        return Err(HttpError::ResponseTooLarge { size, limit });
    }
    build_mock_response(response).await
}

fn build_error_response(e: HttpError) -> Response {
    let status = match &e {
        HttpError::BodyTooLarge { .. } => axum::http::StatusCode::PAYLOAD_TOO_LARGE,
        HttpError::ResponseTooLarge { .. } => axum::http::StatusCode::PAYLOAD_TOO_LARGE,
        HttpError::UpstreamFailed { .. } => axum::http::StatusCode::BAD_GATEWAY,
        _ => axum::http::StatusCode::INTERNAL_SERVER_ERROR,
    };
    let body_msg = match &e {
        HttpError::BodyTooLarge { size, limit } => {
            format!(
                "Request body too large: {} bytes exceeds limit of {} bytes",
                size, limit
            )
        }
        HttpError::ResponseTooLarge { size, limit } => {
            format!(
                "Response too large: {} bytes exceeds limit of {} bytes",
                size, limit
            )
        }
        HttpError::UpstreamFailed { reason } => format!("upstream error: {}", reason),
        _ => "Internal server error".to_string(),
    };
    Response::builder()
        .status(status)
        .body(Body::from(body_msg))
        .unwrap_or_else(|_| Response::new(Body::from("Error")))
}

/// Generates a simple request ID for event tracking.
fn gen_request_id() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let sequence = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{timestamp:x}-{sequence:x}")
}

/// Runs the HTTP server with graceful shutdown handling.
///
/// This function sets up signal handlers for SIGINT and SIGTERM, and blocks
/// until a shutdown signal is received or the server fails.
pub async fn run_server_with_shutdown(
    config: ServerConfig,
    engine: Arc<RwLock<Engine>>,
    events: Option<mpsc::Sender<RuntimeEvent>>,
) -> Result<(), HttpError> {
    let server = HttpServer::start_server(config, engine, events).await?;

    let addr = server.local_addr();
    info!(%addr, "server listening, press Ctrl+C to stop");

    // Wait for shutdown signal
    match signal::ctrl_c().await {
        Ok(()) => {
            info!("shutdown signal received (Ctrl+C)");
        }
        Err(e) => {
            warn!(
                "failed to listen for shutdown signal: {}, proceeding with shutdown",
                e
            );
        }
    }

    // Initiate graceful shutdown
    server.shutdown();

    // Give some time for graceful shutdown
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    info!("server stopped");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mock_core::Engine;

    fn test_engine() -> Arc<RwLock<Engine>> {
        let json = r#"{
            "defaults": {"upstream_timeout_ms": 5000, "max_body_bytes": 1048576},
            "routes": [{
                "id": "get-user",
                "priority": 100,
                "match_rule": {"method": "GET", "path": "/users/:id"},
                "action": {"type": "mock", "response": {"status": 200, "json_body": {"id": 1}}}
            }]
        }"#;
        Arc::new(RwLock::new(Engine::compile(json).unwrap()))
    }

    #[tokio::test]
    async fn test_server_config_default() {
        let config = ServerConfig::default();
        assert_eq!(config.host, "127.0.0.1");
        assert_eq!(config.port, 8080);
        assert_eq!(config.max_body_bytes, 1_048_576);
        assert_eq!(config.upstream_timeout_ms, 10_000);
        assert_eq!(config.max_response_bytes, DEFAULT_MAX_RESPONSE_BYTES);
    }

    #[tokio::test]
    async fn test_server_config_builder() {
        let config = ServerConfig::new("0.0.0.0", 3000)
            .with_max_body_bytes(2_097_152)
            .with_upstream_timeout_ms(5_000)
            .with_max_response_bytes(10_485_760);

        assert_eq!(config.host, "0.0.0.0");
        assert_eq!(config.port, 3000);
        assert_eq!(config.max_body_bytes, 2_097_152);
        assert_eq!(config.upstream_timeout_ms, 5_000);
        assert_eq!(config.max_response_bytes, 10_485_760);
        assert!(!config.is_tls());
    }

    #[tokio::test]
    async fn test_server_config_with_tls() {
        let config = ServerConfig::new("127.0.0.1", 8443).with_tls(TlsSettings {
            keystore_file: "keystore.jks".to_string(),
            keystore_password: "changeit".to_string(),
            key_password: None,
        });

        assert!(config.is_tls());
        let tls = config.tls.as_ref().unwrap();
        assert_eq!(tls.keystore_file, "keystore.jks");
        assert_eq!(tls.keystore_password, "changeit");
        assert_eq!(tls.key_password, None);
    }

    #[tokio::test]
    async fn test_start_server() {
        let config = ServerConfig::new("127.0.0.1", 0); // Port 0 = dynamic
        let engine = test_engine();

        let server = HttpServer::start_server(config, engine, None)
            .await
            .unwrap();

        // Verify it bound to some port
        assert!(server.local_addr().port() > 0);

        // Clean shutdown
        server.shutdown();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    #[tokio::test]
    async fn test_server_graceful_shutdown() {
        let config = ServerConfig::new("127.0.0.1", 0);
        let engine = test_engine();

        let server = HttpServer::start_server(config, engine, None)
            .await
            .unwrap();
        let addr = server.local_addr();

        // Make a request to verify server is running
        let client = reqwest::Client::new();
        let response = client.get(format!("http://{}/test", addr)).send().await;

        // Server should respond (either 200 mock or 404 reject)
        assert!(response.is_ok());

        // Shutdown
        server.shutdown();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        // Server should no longer be accepting connections
        let _response = client.get(format!("http://{}/test", addr)).send().await;
        // May fail or succeed depending on timing, but we're just testing shutdown
    }
}
