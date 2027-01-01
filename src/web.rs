use crate::auth::{
    SESSION_COOKIE_NAME, authenticate_admin, authenticate_media, cookie_session_token,
    password_matches, session_response,
};
use crate::error::ApiError;
use crate::ptz::{PTZ_MAX_HOLD_MS, validate_duration, validate_speed};
use crate::state::{
    AccountCreateRequest, AccountUpdateRequest, AppState, CameraPatchRequest, relay_error_to_api,
    validate_ptz_direction,
};
use axum::Router;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use axum::{Json, extract::rejection::JsonRejection};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Duration;
use url::Url;

mod console {
    include!(concat!(env!("OUT_DIR"), "/console_assets.rs"));
}

const PLAYER_HTML: &str = include_str!("../static/player.html");
const PLAYER_JS: &[u8] = include_bytes!("../static/player.js");
const PLAYER_CSS: &[u8] = include_bytes!("../static/player.css");
const MPEGTS_JS: &[u8] = include_bytes!("../static/vendor/mpegts.min.js");

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(console_index))
        .route("/player", get(player_page))
        .route("/player.js", get(player_js))
        .route("/player.css", get(player_css))
        .route("/vendor/mpegts.min.js", get(mpegts_js))
        .route("/favicon.ico", get(favicon))
        .route("/healthz", get(healthz))
        .route("/api/auth/session", get(auth_session))
        .route("/api/auth/login", post(auth_login))
        .route("/api/auth/logout", post(auth_logout))
        .route("/api/status", get(api_status))
        .route("/api/accounts", get(accounts_list).post(accounts_create))
        .route(
            "/api/accounts/{account_id}",
            put(accounts_update).delete(accounts_delete),
        )
        .route("/api/accounts/{account_id}/refresh", post(accounts_refresh))
        .route("/api/refresh", post(refresh_all))
        .route("/api/cameras", get(cameras_list))
        .route("/api/cameras/{account_id}/{mac_id}", patch(cameras_patch))
        .route(
            "/api/cameras/{account_id}/{mac_id}/live/start",
            post(camera_live_start),
        )
        .route(
            "/api/cameras/{account_id}/{mac_id}/live/stop",
            post(camera_live_stop),
        )
        .route(
            "/api/cameras/{account_id}/{mac_id}/status",
            get(camera_status),
        )
        .route(
            "/api/cameras/{account_id}/{mac_id}/stream/share",
            post(camera_stream_share),
        )
        .route(
            "/api/cameras/{account_id}/{mac_id}/gateway/status",
            get(camera_gateway_status),
        )
        .route(
            "/api/cameras/{account_id}/{mac_id}/gateway/start",
            post(camera_gateway_start),
        )
        .route(
            "/api/cameras/{account_id}/{mac_id}/gateway/stop",
            post(camera_gateway_stop),
        )
        .route(
            "/api/cameras/{account_id}/{mac_id}/gateway/share",
            post(camera_gateway_share),
        )
        .route(
            "/api/cameras/{account_id}/{mac_id}/ptz/start",
            post(camera_ptz_start),
        )
        .route(
            "/api/cameras/{account_id}/{mac_id}/ptz/stop",
            post(camera_ptz_stop),
        )
        .route(
            "/api/cameras/{account_id}/{mac_id}/ptz/move",
            post(camera_ptz_move),
        )
        .route(
            "/stream/{account_id}/{file}",
            get(stream_handler).head(stream_head_handler),
        )
        .layer(DefaultBodyLimit::max(64 * 1024))
        .fallback(get(console_asset))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            guard_and_security_headers,
        ))
        .with_state(state)
}
async fn guard_and_security_headers(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    if state.is_shutting_down() && request.uri().path() != "/healthz" {
        return Err(ApiError::service_unavailable("服务正在关闭"));
    }
    let config = state.config().await;
    let bind = config
        .server
        .bind
        .parse::<std::net::SocketAddr>()
        .map_err(|_| ApiError::internal())?;
    let host_header = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(ToOwned::to_owned)
        .unwrap_or_default();
    if bind.ip().is_loopback() && !is_loopback_host_header(&host_header) {
        return Err(ApiError::forbidden("仅允许通过本机回环地址访问"));
    }

    let is_mutating = matches!(
        *request.method(),
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    );
    if is_mutating
        && request.uri().path().starts_with("/api/")
        && let Some(origin) = request
            .headers()
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok())
        && !origin_matches_host(origin, &host_header)
    {
        return Err(ApiError::forbidden("拒绝跨源请求"));
    }

    let path = request.uri().path().to_owned();
    let is_stream = path.starts_with("/stream/");
    let is_preflight = is_stream && *request.method() == Method::OPTIONS;

    let mut response = if is_preflight {
        Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(Body::empty())
            .map_err(|_| ApiError::internal())?
    } else {
        next.run(request).await
    };
    let headers = response.headers_mut();
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::HeaderName::from_static("permissions-policy"),
        HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
    );

    if is_stream {
        // The NSH WebView on the web target sandboxes pages without
        // `allow-same-origin` (opaque origin `null`). Streams authenticate with
        // the media token in the query string, so cross-origin reads without
        // credentials are safe and required for MSE playback inside the iframe.
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static("*"),
        );
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, HEAD, OPTIONS"),
        );
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("*"),
        );
        headers.insert(
            header::HeaderName::from_static("cross-origin-resource-policy"),
            HeaderValue::from_static("cross-origin"),
        );
        return Ok(response);
    }

    if path == "/player" {
        // Embedded by the console's WebView from loopback origins only.
        headers.remove(header::X_FRAME_OPTIONS);
        headers.insert(
            header::HeaderName::from_static("cross-origin-resource-policy"),
            HeaderValue::from_static("cross-origin"),
        );
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'self' http://127.0.0.1:* http://localhost:*; script-src 'self' http://127.0.0.1:* http://localhost:*; style-src 'self' http://127.0.0.1:* http://localhost:*; img-src 'self' data: blob:; media-src * blob:; connect-src 'self' http://127.0.0.1:* http://localhost:* blob:; worker-src blob:; object-src 'none'; base-uri 'none'; frame-ancestors 'self' http://127.0.0.1:* http://localhost:*",
            ),
        );
        return Ok(response);
    }

    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::HeaderName::from_static("cross-origin-resource-policy"),
        if matches!(
            path.as_str(),
            "/player.js" | "/player.css" | "/vendor/mpegts.min.js"
        ) {
            HeaderValue::from_static("cross-origin")
        } else {
            HeaderValue::from_static("same-origin")
        },
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; connect-src 'self' blob:; worker-src 'self' blob:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'",
        ),
    );
    Ok(response)
}

fn is_loopback_host_header(value: &str) -> bool {
    let host = value.trim().to_ascii_lowercase();
    let host = if host.starts_with('[') {
        host.split(']').next().unwrap_or("").to_owned() + "]"
    } else {
        host.split(':').next().unwrap_or("").to_owned()
    };
    matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]" | "::1")
}

fn origin_matches_host(origin: &str, host_header: &str) -> bool {
    let Ok(origin) = Url::parse(origin) else {
        return false;
    };
    let Some(origin_host) = origin.host_str() else {
        return false;
    };
    let host_url = Url::parse(&format!("http://{host_header}")).ok();
    let Some(host_url) = host_url else {
        return false;
    };
    let Some(host_name) = host_url.host_str() else {
        return false;
    };
    origin_host.eq_ignore_ascii_case(host_name)
        && origin.port_or_known_default() == host_url.port_or_known_default()
}

async fn console_index() -> Response {
    let asset = console::CONSOLE_ASSETS
        .iter()
        .find(|asset| asset.path == "index.html")
        .ok_or_else(|| {
            ApiError::service_unavailable(
                "网页控制台尚未打包：请在 frontend/ 运行 nsh package --target web 后将产物复制到 static/console/",
            )
        });
    match asset {
        Ok(asset) => Response::builder()
            .header(header::CONTENT_TYPE, asset.content_type)
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from(asset.bytes))
            .unwrap_or_else(|_| ApiError::internal().into_response()),
        Err(error) => error.into_response(),
    }
}

async fn console_asset(uri: axum::http::Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let Some(asset) = console::CONSOLE_ASSETS
        .iter()
        .find(|asset| asset.path == path)
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // Hashed bundle names are immutable; the manifest is small and current.
    let cache_control = if path.contains('.') && path != "manifest.webmanifest" {
        "public, max-age=31536000, immutable"
    } else {
        "no-store"
    };
    Response::builder()
        .header(header::CONTENT_TYPE, asset.content_type)
        .header(header::CACHE_CONTROL, cache_control)
        .body(Body::from(asset.bytes))
        .unwrap_or_else(|_| ApiError::internal().into_response())
}

async fn player_page() -> Response {
    asset_response("text/html; charset=utf-8", PLAYER_HTML.as_bytes())
}

async fn player_js() -> Response {
    asset_response("text/javascript; charset=utf-8", PLAYER_JS)
}

async fn player_css() -> Response {
    asset_response("text/css; charset=utf-8", PLAYER_CSS)
}

async fn mpegts_js() -> Response {
    asset_response("text/javascript; charset=utf-8", MPEGTS_JS)
}

async fn favicon() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

fn asset_response(content_type: &'static str, bytes: &'static [u8]) -> Response {
    (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(content_type)),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        bytes,
    )
        .into_response()
}

async fn healthz() -> Json<serde_json::Value> {
    Json(json!({ "status": "ok" }))
}

async fn auth_session(State(state): State<AppState>, headers: HeaderMap) -> Json<impl Serialize> {
    Json(session_response(&state, &headers).await)
}

#[derive(Deserialize)]
struct LoginRequest {
    password: String,
}

async fn auth_login(
    State(state): State<AppState>,
    Json(request): Json<LoginRequest>,
) -> Result<Response, ApiError> {
    if request.password.len() > 16_384 {
        return Err(ApiError::bad_request("密码长度无效"));
    }
    if !password_matches(&state, &request.password).await {
        tokio::time::sleep(Duration::from_millis(250)).await;
        return Err(ApiError::unauthorized());
    }
    let config = state.config().await;
    let token = state
        .create_session(config.server.session_ttl_minutes)
        .await;
    let expires_at = state.session_valid(&token).await;
    let max_age = config.server.session_ttl_minutes * 60;
    let mut cookie = format!(
        "{SESSION_COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}"
    );
    if config.server.secure_cookies {
        cookie.push_str("; Secure");
    }
    let mut response = Json(json!({
        "authenticated": true,
        "authType": "session",
        "expiresAt": expires_at.and_then(|value| chrono::DateTime::from_timestamp(value, 0)).map(|value| value.to_rfc3339()),
    }))
    .into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&cookie).map_err(|_| ApiError::internal())?,
    );
    Ok(response)
}

async fn auth_logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if let Some(token) = cookie_session_token(&headers) {
        state.remove_session(token).await;
    }
    let secure = state.config().await.server.secure_cookies;
    let mut cookie =
        format!("{SESSION_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0");
    if secure {
        cookie.push_str("; Secure");
    }
    let mut response = Json(json!({ "authenticated": false })).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&cookie).map_err(|_| ApiError::internal())?,
    );
    Ok(response)
}

fn parse_json<T>(payload: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    payload
        .map(|Json(value)| value)
        .map_err(|_| ApiError::bad_request("请求正文必须是有效的 JSON"))
}

async fn api_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let principal = authenticate_admin(&state, &headers).await?;
    let status = state.status().await;
    Ok(Json(json!({
        "data": status,
        "authType": principal.kind(),
        "sessionExpiresAt": principal.expires_at().and_then(|value| chrono::DateTime::from_timestamp(value, 0)).map(|value| value.to_rfc3339()),
    })))
}

async fn accounts_list(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate_admin(&state, &headers).await?;
    Ok(Json(json!({ "accounts": state.accounts().await })))
}

async fn accounts_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<AccountCreateRequest>, JsonRejection>,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate_admin(&state, &headers).await?;
    let request = parse_json(payload)?;
    Ok(Json(
        json!({ "account": state.add_account(request).await? }),
    ))
}

async fn accounts_update(
    State(state): State<AppState>,
    Path(account_id): Path<String>,
    headers: HeaderMap,
    payload: Result<Json<AccountUpdateRequest>, JsonRejection>,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate_admin(&state, &headers).await?;
    let request = parse_json(payload)?;
    Ok(Json(json!({
        "account": state.update_account(&account_id, request).await?
    })))
}

async fn accounts_delete(
    State(state): State<AppState>,
    Path(account_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate_admin(&state, &headers).await?;
    state.delete_account(&account_id).await?;
    Ok(Json(json!({ "deleted": true })))
}

async fn accounts_refresh(
    State(state): State<AppState>,
    Path(account_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate_admin(&state, &headers).await?;
    Ok(Json(json!({
        "cameras": state.refresh_account(&account_id).await?
    })))
}

async fn refresh_all(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate_admin(&state, &headers).await?;
    let results = state
        .refresh_all()
        .await
        .into_iter()
        .map(|(account_id, result)| match result {
            Ok(()) => json!({ "accountId": account_id, "ok": true }),
            Err(message) => json!({
                "accountId": account_id,
                "ok": false,
                "message": message
            }),
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({ "results": results })))
}

#[derive(Deserialize)]
struct CameraQuery {
    account: Option<String>,
}

async fn cameras_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<CameraQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate_admin(&state, &headers).await?;
    Ok(Json(json!({
        "cameras": state.cameras(query.account.as_deref()).await
    })))
}

async fn cameras_patch(
    State(state): State<AppState>,
    Path((account_id, mac_id)): Path<(String, String)>,
    headers: HeaderMap,
    payload: Result<Json<CameraPatchRequest>, JsonRejection>,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate_admin(&state, &headers).await?;
    let request = parse_json(payload)?;
    Ok(Json(json!({
        "camera": state.patch_camera(&account_id, &mac_id, request).await?
    })))
}

async fn camera_live_start(
    State(state): State<AppState>,
    Path((account_id, mac_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate_admin(&state, &headers).await?;
    Ok(Json(json!({
        "camera": state.start_live(&account_id, &mac_id).await?
    })))
}

async fn camera_live_stop(
    State(state): State<AppState>,
    Path((account_id, mac_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate_admin(&state, &headers).await?;
    Ok(Json(json!({
        "stopped": state.stop_live(&account_id, &mac_id).await?
    })))
}

async fn camera_status(
    State(state): State<AppState>,
    Path((account_id, mac_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate_admin(&state, &headers).await?;
    let camera = state
        .cameras(Some(&account_id))
        .await
        .into_iter()
        .find(|camera| camera.mac_id == mac_id)
        .ok_or_else(|| ApiError::not_found("摄像头不存在"))?;
    Ok(Json(json!({
        "relay": camera.relay,
        "ptzMoving": camera.ptz_moving,
    })))
}

async fn camera_stream_share(
    State(state): State<AppState>,
    Path((account_id, mac_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate_admin(&state, &headers).await?;
    let ts_url = state.stream_share_path(&account_id, &mac_id).await?;
    Ok(Json(json!({ "tsUrl": ts_url })))
}

async fn camera_gateway_status(
    State(state): State<AppState>,
    Path((account_id, mac_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate_admin(&state, &headers).await?;
    Ok(Json(json!({
        "gateway": state.gateway_status(&account_id, &mac_id).await?
    })))
}

async fn camera_gateway_start(
    State(state): State<AppState>,
    Path((account_id, mac_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate_admin(&state, &headers).await?;
    Ok(Json(json!({
        "gateway": state.gateway_start(&account_id, &mac_id).await?
    })))
}

async fn camera_gateway_stop(
    State(state): State<AppState>,
    Path((account_id, mac_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate_admin(&state, &headers).await?;
    let (stopped, gateway) = state.gateway_stop(&account_id, &mac_id).await?;
    Ok(Json(json!({ "stopped": stopped, "gateway": gateway })))
}

async fn camera_gateway_share(
    State(state): State<AppState>,
    Path((account_id, mac_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate_admin(&state, &headers).await?;
    let (rtmp_url, rtsp_url, gateway) = state.gateway_share(&account_id, &mac_id).await?;
    let running = gateway.running;
    Ok(Json(json!({
        "rtmpUrl": rtmp_url,
        "rtspUrl": rtsp_url,
        "running": running,
        "gateway": gateway,
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PtzStartRequest {
    direction: String,
    speed: Option<u8>,
    duration_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PtzStopRequest {
    direction: Option<String>,
    speed: Option<u8>,
}

async fn camera_ptz_start(
    State(state): State<AppState>,
    Path((account_id, mac_id)): Path<(String, String)>,
    headers: HeaderMap,
    payload: Result<Json<PtzStartRequest>, JsonRejection>,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate_admin(&state, &headers).await?;
    let request = parse_json(payload)?;
    let direction = validate_ptz_direction(&request.direction)?;
    let speed = validate_speed(request.speed).map_err(ApiError::bad_request)?;
    let duration_ms =
        validate_duration(request.duration_ms, PTZ_MAX_HOLD_MS).map_err(ApiError::bad_request)?;
    let result = state
        .ptz_start(&account_id, &mac_id, direction, speed, duration_ms)
        .await?;
    Ok(Json(json!({ "move": result })))
}

async fn camera_ptz_move(
    State(state): State<AppState>,
    Path((account_id, mac_id)): Path<(String, String)>,
    headers: HeaderMap,
    payload: Result<Json<PtzStartRequest>, JsonRejection>,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate_admin(&state, &headers).await?;
    let request = parse_json(payload)?;
    let direction = validate_ptz_direction(&request.direction)?;
    let speed = validate_speed(request.speed).map_err(ApiError::bad_request)?;
    let duration_ms = validate_duration(request.duration_ms, 500).map_err(ApiError::bad_request)?;
    let result = state
        .ptz_start(&account_id, &mac_id, direction, speed, duration_ms)
        .await?;
    Ok(Json(json!({ "move": result })))
}

async fn camera_ptz_stop(
    State(state): State<AppState>,
    Path((account_id, mac_id)): Path<(String, String)>,
    headers: HeaderMap,
    payload: Result<Json<PtzStopRequest>, JsonRejection>,
) -> Result<Json<serde_json::Value>, ApiError> {
    authenticate_admin(&state, &headers).await?;
    let request = parse_json(payload)?;
    let direction = request
        .direction
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .map(validate_ptz_direction)
        .transpose()?;
    let speed = validate_speed(request.speed).map_err(ApiError::bad_request)?;
    let result = state
        .ptz_stop(&account_id, &mac_id, direction, speed)
        .await?;
    Ok(Json(json!({ "move": result })))
}

#[derive(Deserialize)]
struct StreamQuery {
    token: Option<String>,
}

async fn stream_handler(
    State(state): State<AppState>,
    Path((account_id, file)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<StreamQuery>,
) -> Result<Response, ApiError> {
    match authenticate_media(&state, &headers, query.token.as_deref()).await {
        Ok(_) => {}
        Err(error) if error.status == StatusCode::UNAUTHORIZED => {
            return Ok(unauthorized_with_basic(error));
        }
        Err(error) => return Err(error),
    }
    let mac_id = stream_mac_id(&file)?;
    let hub = state.hub_for_camera(&account_id, &mac_id).await?;
    let stream = hub.subscribe().await.map_err(relay_error_to_api)?;
    let response = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "video/mp2t")
        .header(header::CACHE_CONTROL, "no-cache, no-store, must-revalidate")
        .header(header::PRAGMA, "no-cache")
        .header(header::EXPIRES, "0")
        .header("x-accel-buffering", "no")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from_stream(stream))
        .map_err(|_| ApiError::internal())?;
    Ok(response)
}

async fn stream_head_handler(
    State(state): State<AppState>,
    Path((account_id, file)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<StreamQuery>,
) -> Result<Response, ApiError> {
    match authenticate_media(&state, &headers, query.token.as_deref()).await {
        Ok(_) => {}
        Err(error) if error.status == StatusCode::UNAUTHORIZED => {
            return Ok(unauthorized_with_basic(error));
        }
        Err(error) => return Err(error),
    }
    let mac_id = stream_mac_id(&file)?;
    let _ = state.relay_status(&account_id, &mac_id).await?;
    let response = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "video/mp2t")
        .header(header::CACHE_CONTROL, "no-cache, no-store, must-revalidate")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::empty())
        .map_err(|_| ApiError::internal())?;
    Ok(response)
}

fn stream_mac_id(file: &str) -> Result<String, ApiError> {
    let mac_id = file
        .strip_suffix(".ts")
        .ok_or_else(|| ApiError::not_found("直播地址必须以 .ts 结尾"))?;
    crate::config::validate_identifier("摄像头 id", mac_id)
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    Ok(mac_id.to_owned())
}

pub fn unauthorized_with_basic<E>(error: E) -> Response
where
    E: IntoResponse,
{
    let mut response = error.into_response();
    response.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static("Basic realm=\"CMCamara\""),
    );
    response
}
