use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use axum::routing::{get, post};
use base64::Engine as _;
use bytes::Bytes;
use cmcamara::config::{
    AccountConfig, AuthConfig, Config, ConfigStore, GatewayConfig, ServerConfig, UpstreamConfig,
};
use cmcamara::ptz::PtzRegistry;
use cmcamara::relay::CameraKey;
use cmcamara::secret::SecretString;
use cmcamara::state::AppState;
use cmcamara::upstream::{AccountRuntime, PtzDirection, build_http_client};
use cmcamara::web;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::convert::Infallible;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tempfile::tempdir;
use tokio::net::TcpListener;
use tokio::sync::Mutex;

#[derive(Clone, Debug)]
struct PtzCall {
    subject: String,
    mac_id: String,
    action: String,
    direction: String,
    speed: String,
    ctrl_type: String,
}

#[derive(Default)]
struct MockCalls {
    list_tokens: Mutex<Vec<String>>,
    token_refreshes: Mutex<Vec<String>>,
    live_requests: Mutex<Vec<String>>,
    keepalives: AtomicUsize,
    ptz_start_delay_ms: AtomicUsize,
    ptz: Mutex<Vec<PtzCall>>,
    media: Mutex<Vec<String>>,
    real_media: Mutex<Option<Arc<Vec<u8>>>>,
}

#[derive(Clone)]
struct MockState {
    base: String,
    calls: Arc<MockCalls>,
}

#[derive(Clone)]
struct RedirectTargetState {
    hits: Arc<AtomicUsize>,
}

#[derive(Clone)]
struct RedirectSourceState {
    cross_target: String,
    hits: Arc<AtomicUsize>,
}

fn header_value(headers: &HeaderMap, name: &str) -> String {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned()
}

fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn b64url_json(value: &Value) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value.to_string())
}

fn mock_jwt(subject: &str) -> String {
    let header = b64url_json(&json!({"alg": "none", "typ": "JWT"}));
    let payload = b64url_json(&json!({
        "sub": subject,
        "exp": now_seconds() + 86_400
    }));
    format!("{header}.{payload}.signature")
}

fn decode_mock_jwt_subject(token: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .ok()?;
    let value: Value = serde_json::from_slice(&decoded).ok()?;
    value.get("sub")?.as_str().map(ToOwned::to_owned)
}

async fn mock_list(
    State(state): State<MockState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Json<Value> {
    let token = header_value(&headers, "AuthorizationToken");
    state.calls.list_tokens.lock().await.push(token.clone());
    assert!(query.contains_key("sign"));
    assert!(query.contains_key("time"));
    assert!(query.contains_key("nonce"));
    assert_eq!(query.get("page").map(String::as_str), Some("0"));
    assert_eq!(query.get("number").map(String::as_str), Some("200"));
    let device = |mac_id: &str, name: &str, device_type: i64, ptz: bool| {
        json!({
            "mac_id": mac_id,
            "mac_name": name,
            "mac_model": "MOCK-CAM",
            "deviceType": device_type,
            "accessType": 0,
            "mac_status": 1,
            "ptz_support": ptz,
            "cloud_status": 1,
            "baseUrl": state.base,
        })
    };
    match token.as_str() {
        "token-home" => Json(json!({
            "code": 0,
            "data": [device("1001", "前门", 0, true)]
        })),
        "token-office" => Json(json!({
            "code": 0,
            "data": [
                device("1001", "办公室入口", 0, true),
                device("2002", "旧设备", 1, false)
            ]
        })),
        "token-guest" => Json(json!({ "code": 0, "data": [] })),
        _ => Json(json!({ "code": 1011, "msg": "token invalid" })),
    }
}

async fn mock_get_token(
    State(state): State<MockState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Json<Value> {
    let token = header_value(&headers, "AuthorizationToken");
    let mac_id = query.get("macId").cloned().unwrap_or_default();
    state.calls.token_refreshes.lock().await.push(token.clone());
    let account = match token.as_str() {
        "token-home" => "home",
        "token-office" => "office",
        _ => return Json(json!({ "code": 1011, "msg": "invalid token" })),
    };
    Json(json!({
        "code": 0,
        "macId": mac_id,
        "jwtoken": mock_jwt(&format!("{account}:{mac_id}"))
    }))
}

async fn mock_live(
    State(state): State<MockState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Json<Value> {
    let subject = decode_mock_jwt_subject(&header_value(&headers, "AuthorizationJwtoken"))
        .unwrap_or_default();
    state.calls.live_requests.lock().await.push(subject.clone());
    let mac_id = query.get("macId").cloned().unwrap_or_default();
    if subject.is_empty() || !subject.ends_with(&format!(":{mac_id}")) {
        return Json(json!({ "code": 1011, "msg": "invalid jwt" }));
    }
    Json(json!({
        "code": 0,
        "data": {
            "liveFlv": format!("{}/media/stream.ts?src={subject}", state.base),
            "liveFlvExpire": now_seconds() + 3600,
            "timeout": 60
        }
    }))
}

async fn mock_keepalive(State(state): State<MockState>, headers: HeaderMap) -> Json<Value> {
    if decode_mock_jwt_subject(&header_value(&headers, "AuthorizationJwtoken")).is_some() {
        state.calls.keepalives.fetch_add(1, Ordering::SeqCst);
        Json(json!({ "msg": "success", "code": 0 }))
    } else {
        Json(json!({ "code": 1011, "msg": "invalid jwt" }))
    }
}

async fn mock_ptz(
    State(state): State<MockState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Json<Value> {
    let subject = decode_mock_jwt_subject(&header_value(&headers, "AuthorizationJwtoken"))
        .unwrap_or_default();
    let action = query.get("action").cloned().unwrap_or_default();
    state.calls.ptz.lock().await.push(PtzCall {
        subject,
        mac_id: query.get("macId").cloned().unwrap_or_default(),
        action: action.clone(),
        direction: query.get("direction").cloned().unwrap_or_default(),
        speed: query.get("speed").cloned().unwrap_or_default(),
        ctrl_type: query.get("ctrlType").cloned().unwrap_or_default(),
    });
    let delay = state.calls.ptz_start_delay_ms.load(Ordering::SeqCst);
    if action == "start" && delay > 0 {
        tokio::time::sleep(Duration::from_millis(delay as u64)).await;
    }
    Json(json!({ "code": "0", "message": "SUCCESS" }))
}

async fn mock_redirect_target(
    State(state): State<RedirectTargetState>,
    headers: HeaderMap,
) -> Json<Value> {
    state.hits.fetch_add(1, Ordering::SeqCst);
    Json(json!({
        "authorizationToken": header_value(&headers, "AuthorizationToken")
    }))
}

async fn mock_redirect_cross(State(state): State<RedirectSourceState>) -> Response {
    Response::builder()
        .status(StatusCode::FOUND)
        .header(header::LOCATION, state.cross_target)
        .body(Body::empty())
        .unwrap()
}

async fn mock_redirect_same() -> Response {
    Response::builder()
        .status(StatusCode::FOUND)
        .header(header::LOCATION, "/target")
        .body(Body::empty())
        .unwrap()
}

async fn mock_redirect_source_target(
    State(state): State<RedirectSourceState>,
    headers: HeaderMap,
) -> Json<Value> {
    state.hits.fetch_add(1, Ordering::SeqCst);
    Json(json!({
        "authorizationToken": header_value(&headers, "AuthorizationToken")
    }))
}

fn ts_packet(pid: u16, payload_unit_start: bool, payload: &[u8]) -> Bytes {
    let mut packet = [0xff_u8; 188];
    packet[0] = 0x47;
    packet[1] = ((pid >> 8) as u8 & 0x1f) | if payload_unit_start { 0x40 } else { 0 };
    packet[2] = pid as u8;
    packet[3] = 0x10;
    packet[4..4 + payload.len()].copy_from_slice(payload);
    Bytes::copy_from_slice(&packet)
}

fn pat_packet() -> Bytes {
    let mut section = vec![0_u8; 16];
    section[0] = 0x00;
    let section_length = 13_u16;
    section[1] = 0xb0 | ((section_length >> 8) as u8 & 0x0f);
    section[2] = section_length as u8;
    section[3] = 0x00;
    section[4] = 0x01;
    section[5] = 0xc1;
    section[8] = 0x00;
    section[9] = 0x01;
    section[10] = 0xe0 | ((4097_u16 >> 8) as u8 & 0x1f);
    section[11] = 4097_u16 as u8;
    let mut payload = vec![0_u8];
    payload.extend_from_slice(&section);
    ts_packet(0, true, &payload)
}

fn pmt_packet() -> Bytes {
    let mut section = vec![0_u8; 21];
    section[0] = 0x02;
    let section_length = 18_u16;
    section[1] = 0xb0 | ((section_length >> 8) as u8 & 0x0f);
    section[2] = section_length as u8;
    section[3] = 0x00;
    section[4] = 0x01;
    section[5] = 0xc1;
    section[10] = 0xf0;
    section[12] = 0x24;
    section[13] = 0xe0 | ((256_u16 >> 8) as u8 & 0x1f);
    section[14] = 256_u16 as u8;
    section[15] = 0xf0;
    let mut payload = vec![0_u8];
    payload.extend_from_slice(&section);
    ts_packet(4097, true, &payload)
}

fn video_packet(keyframe: bool) -> Bytes {
    let nal_type = if keyframe { 19_u8 } else { 1_u8 };
    let mut payload = vec![
        0,
        0,
        1,
        0xe0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        1,
        nal_type << 1,
        0x01,
    ];
    payload.resize(184, 0xaa);
    ts_packet(256, true, &payload)
}

async fn mock_media(
    State(state): State<MockState>,
    Path(file): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    assert_eq!(file, "stream.ts");
    let source = query.get("src").cloned().unwrap_or_default();
    state.calls.media.lock().await.push(source);
    if let Some(bytes) = state.calls.real_media.lock().await.clone() {
        let total_packets = bytes.len() / 188;
        assert!(total_packets > 0, "synthetic MPEG-TS is empty");
        let ticks = total_packets.min(600);
        let packets_per_tick = total_packets.div_ceil(ticks).max(1);
        let mut interval = tokio::time::interval(Duration::from_millis(20));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let stream = futures_util::stream::unfold(
            (bytes, 0_usize, interval, packets_per_tick),
            move |(bytes, index, mut interval, packets_per_tick)| async move {
                if index >= total_packets {
                    return None;
                }
                interval.tick().await;
                let end = (index + packets_per_tick).min(total_packets);
                let chunk = bytes[index * 188..end * 188].to_vec();
                Some((
                    Ok::<Bytes, Infallible>(Bytes::from(chunk)),
                    (bytes, end, interval, packets_per_tick),
                ))
            },
        );
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "video/MP2T")
            .body(Body::from_stream(stream))
            .unwrap();
    }
    let pat = pat_packet();
    let pmt = pmt_packet();
    let key = video_packet(true);
    let normal = video_packet(false);
    let stream = futures_util::stream::unfold(0_usize, move |index| {
        let pat = pat.clone();
        let pmt = pmt.clone();
        let key = key.clone();
        let normal = normal.clone();
        async move {
            if index > 400 {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
            let mut bytes = Vec::with_capacity(188 * 4);
            if index == 0 {
                bytes.extend_from_slice(&pat);
                bytes.extend_from_slice(&pmt);
                bytes.extend_from_slice(&key);
                bytes.extend_from_slice(&normal);
            } else {
                bytes.extend_from_slice(&normal);
            }
            Some((Ok::<Bytes, Infallible>(Bytes::from(bytes)), index + 1))
        }
    });
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "video/MP2T")
        .body(Body::from_stream(stream))
        .unwrap()
}

fn mock_router(state: MockState) -> Router {
    Router::new()
        .route("/camera/core/api/bind/queryList", get(mock_list))
        .route("/camera/auth/getToken", get(mock_get_token))
        .route("/dcs/device/getLiveAddress", get(mock_live))
        .route("/dcs/device/keepOpenLiveAddress", post(mock_keepalive))
        .route("/dcs/device/ptzControl", get(mock_ptz))
        .route("/media/{file}", get(mock_media))
        .with_state(state)
}

fn test_config(mock_base: &str) -> Config {
    Config {
        version: 1,
        server: ServerConfig {
            bind: "127.0.0.1:9092".to_owned(),
            allow_remote: false,
            session_ttl_minutes: 60,
            secure_cookies: false,
        },
        auth: AuthConfig {
            password: SecretString::new("web-password-123"),
            admin_token: SecretString::new("admin-token-123"),
            media_token: SecretString::new("media-token-123"),
        },
        upstream: UpstreamConfig {
            web_base: mock_base.to_owned(),
            referer: "https://video.komect.com/".to_owned(),
            user_agent: "CMCamara-test".to_owned(),
            request_timeout_seconds: 3,
            keepalive_interval_seconds: 1,
            keyframe_timeout_seconds: 2,
            idle_timeout_seconds: 1,
        },
        gateway: GatewayConfig {
            enabled: false,
            ..Default::default()
        },
        accounts: vec![
            AccountConfig {
                id: "home".to_owned(),
                label: "家里".to_owned(),
                phone: SecretString::new("13800138000"),
                device_id: SecretString::new("device-home"),
                token: SecretString::new("token-home"),
                cookie: SecretString::default(),
                enabled: true,
            },
            AccountConfig {
                id: "office".to_owned(),
                label: "办公室".to_owned(),
                phone: SecretString::new("13900139000"),
                device_id: SecretString::new("device-office"),
                token: SecretString::new("token-office"),
                cookie: SecretString::default(),
                enabled: true,
            },
        ],
        cameras: Vec::new(),
    }
}

async fn spawn_mock() -> (String, Arc<MockCalls>, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let calls = Arc::new(MockCalls::default());
    let state = MockState {
        base: format!("http://{address}"),
        calls: Arc::clone(&calls),
    };
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_router(state)).await;
    });
    (format!("http://{address}"), calls, task)
}

async fn response_json(response: reqwest::Response) -> (StatusCode, HeaderMap, Value) {
    let status = response.status();
    let headers = response.headers().clone();
    let text = response.text().await.unwrap();
    let value =
        serde_json::from_str(&text).unwrap_or_else(|_| panic!("response was not JSON: {text}"));
    (status, headers, value)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn authenticated_multi_account_proxy_and_ptz_end_to_end() {
    let (mock_base, calls, mock_task) = spawn_mock().await;
    let directory = tempdir().unwrap();
    let config_path = directory.path().join("config.toml");
    tokio::fs::write(
        &config_path,
        toml::to_string_pretty(&test_config(&mock_base)).unwrap(),
    )
    .await
    .unwrap();
    let store = ConfigStore::load(&config_path).await.unwrap();
    let state = AppState::new(store).await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app_address = listener.local_addr().unwrap();
    let app_base = format!("http://{app_address}");
    let app_task = {
        let router = web::router(state.clone());
        tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        })
    };
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();

    assert_eq!(
        client
            .get(format!("{app_base}/healthz"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        client
            .get(format!("{app_base}/api/status"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        client
            .get(format!("{app_base}/api/status"))
            .header(header::HOST, "attacker.example")
            .bearer_auth("admin-token-123")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    let (status, _, status_json) = response_json(
        client
            .get(format!("{app_base}/api/status"))
            .bearer_auth("admin-token-123")
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(status_json["data"]["accounts"], 2);

    assert_eq!(
        client
            .get(format!("{app_base}/api/status"))
            .bearer_auth("media-token-123")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    let (status, _, accounts_json) = response_json(
        client
            .get(format!("{app_base}/api/accounts"))
            .bearer_auth("admin-token-123")
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let serialized_accounts = accounts_json.to_string();
    for secret in [
        "token-home",
        "token-office",
        "device-home",
        "device-office",
        "13800138000",
        "13900139000",
    ] {
        assert!(!serialized_accounts.contains(secret));
    }
    assert_eq!(accounts_json["accounts"][0]["phoneMasked"], "138****8000");

    assert_eq!(
        client
            .post(format!("{app_base}/api/auth/login"))
            .json(&json!({"password": "wrong"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let login_response = client
        .post(format!("{app_base}/api/auth/login"))
        .json(&json!({"password": "web-password-123"}))
        .send()
        .await
        .unwrap();
    assert_eq!(login_response.status(), StatusCode::OK);
    let set_cookie = login_response
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Strict"));
    let session_cookie = set_cookie.split(';').next().unwrap().to_owned();

    let cross_origin = client
        .post(format!("{app_base}/api/refresh"))
        .header(header::COOKIE, &session_cookie)
        .header(header::ORIGIN, "http://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(cross_origin.status(), StatusCode::FORBIDDEN);

    let (status, _, refresh_json) = response_json(
        client
            .post(format!("{app_base}/api/refresh"))
            .header(header::COOKIE, &session_cookie)
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(refresh_json["results"].as_array().unwrap().len(), 2);
    assert!(
        refresh_json["results"]
            .as_array()
            .unwrap()
            .iter()
            .all(|result| result["ok"] == true)
    );
    assert!(
        calls
            .list_tokens
            .lock()
            .await
            .contains(&"token-home".to_owned())
    );
    assert!(
        calls
            .list_tokens
            .lock()
            .await
            .contains(&"token-office".to_owned())
    );

    let (status, _, cameras_json) = response_json(
        client
            .get(format!("{app_base}/api/cameras"))
            .header(header::COOKIE, &session_cookie)
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cameras = cameras_json["cameras"].as_array().unwrap();
    assert_eq!(cameras.len(), 3);
    assert_eq!(
        cameras
            .iter()
            .filter(|camera| camera["macId"] == "1001")
            .count(),
        2
    );
    assert_eq!(
        cameras
            .iter()
            .filter(|camera| camera["supported"] == false)
            .count(),
        1
    );

    let (status, _, updated_account) = response_json(
        client
            .put(format!("{app_base}/api/accounts/home"))
            .bearer_auth("admin-token-123")
            .json(&json!({"label": "家里已更新", "token": "", "enabled": true}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated_account["account"]["label"], "家里已更新");
    assert!(!updated_account.to_string().contains("token-home"));
    let saved: Config =
        toml::from_str(&tokio::fs::read_to_string(&config_path).await.unwrap()).unwrap();
    assert_eq!(saved.account("home").unwrap().token.expose(), "token-home");
    for _ in 0..60 {
        let cameras: Value = client
            .get(format!("{app_base}/api/cameras"))
            .bearer_auth("admin-token-123")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if cameras["cameras"]
            .as_array()
            .unwrap()
            .iter()
            .any(|camera| camera["accountId"] == "home" && camera["macId"] == "1001")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let (status, _, created_account) = response_json(
        client
            .post(format!("{app_base}/api/accounts"))
            .bearer_auth("admin-token-123")
            .json(&json!({
                "id": "guest",
                "label": "访客",
                "phone": "13700137000",
                "deviceId": "device-guest",
                "token": "token-guest",
                "cookie": "session=guest",
                "enabled": false
            }))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(created_account["account"]["id"], "guest");
    assert!(!created_account.to_string().contains("token-guest"));
    assert_eq!(
        client
            .delete(format!("{app_base}/api/accounts/guest"))
            .bearer_auth("admin-token-123")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let (status, _, patched) = response_json(
        client
            .patch(format!("{app_base}/api/cameras/home/1001"))
            .bearer_auth("admin-token-123")
            .json(&json!({"name": "大门", "enabled": false}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(patched["camera"]["name"], "大门");
    assert_eq!(patched["camera"]["enabled"], false);
    assert_eq!(
        client
            .get(format!(
                "{app_base}/stream/home/1001.ts?token=media-token-123"
            ))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let (status, _, reset_camera) = response_json(
        client
            .patch(format!("{app_base}/api/cameras/home/1001"))
            .bearer_auth("admin-token-123")
            .json(&json!({"reset": true}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(reset_camera["camera"]["name"], "前门");
    assert_eq!(reset_camera["camera"]["enabled"], true);

    assert_eq!(
        client
            .post(format!("{app_base}/api/cameras/home/1001/ptz/start"))
            .bearer_auth("media-token-123")
            .json(&json!({"direction": "up"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        client
            .post(format!("{app_base}/api/cameras/home/1001/ptz/move"))
            .bearer_auth("admin-token-123")
            .json(&json!({"direction": "diagonal"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );

    let (status, _, move_json) = response_json(
        client
            .post(format!("{app_base}/api/cameras/home/1001/ptz/move"))
            .bearer_auth("admin-token-123")
            .json(&json!({"direction": "up", "speed": 4, "durationMs": 80}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(move_json["move"]["direction"], "up");
    let mut stopped = false;
    for _ in 0..40 {
        let recorded = calls.ptz.lock().await.clone();
        if recorded
            .iter()
            .any(|call| call.subject == "home:1001" && call.action == "stop")
        {
            stopped = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(stopped, "PTZ watchdog did not issue an automatic stop");
    let recorded = calls.ptz.lock().await.clone();
    assert!(recorded.iter().any(|call| {
        call.subject == "home:1001"
            && call.mac_id == "1001"
            && call.action == "start"
            && call.direction == "1"
            && call.speed == "4"
            && call.ctrl_type == "0"
    }));

    let (status, _, start_live_json) = response_json(
        client
            .post(format!("{app_base}/api/cameras/home/1001/live/start"))
            .bearer_auth("admin-token-123")
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        start_live_json["camera"]["streamPath"],
        "/stream/home/1001.ts"
    );
    let live_body = start_live_json.to_string();
    assert!(!live_body.contains("media/stream.ts"));
    assert!(!live_body.contains("liveFlv"));

    let unauthenticated_stream = client
        .get(format!("{app_base}/stream/home/1001.ts"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauthenticated_stream.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        unauthenticated_stream
            .headers()
            .get(header::WWW_AUTHENTICATE)
            .and_then(|value| value.to_str().ok()),
        Some("Basic realm=\"CMCamara\"")
    );
    assert_eq!(
        client
            .get(format!(
                "{app_base}/stream/home/1001.ts?token=admin-token-123"
            ))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    let mut home_stream = client
        .get(format!("{app_base}/stream/home/1001.ts"))
        .header(header::COOKIE, &session_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(home_stream.status(), StatusCode::OK);
    assert_eq!(
        home_stream
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap(),
        "video/mp2t"
    );
    let home_first = tokio::time::timeout(Duration::from_secs(5), home_stream.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(home_first[0], 0x47);

    let mut office_stream = client
        .get(format!(
            "{app_base}/stream/office/1001.ts?token=media-token-123"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(office_stream.status(), StatusCode::OK);
    let office_first = tokio::time::timeout(Duration::from_secs(5), office_stream.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(office_first[0], 0x47);

    tokio::time::sleep(Duration::from_millis(1_200)).await;
    assert!(calls.keepalives.load(Ordering::SeqCst) >= 1);
    let media_sources = calls.media.lock().await.clone();
    assert!(media_sources.contains(&"home:1001".to_owned()));
    assert!(media_sources.contains(&"office:1001".to_owned()));

    drop(home_stream);
    drop(office_stream);

    tokio::time::sleep(Duration::from_millis(2_000)).await;
    let (status, _, idle_cameras) = response_json(
        client
            .get(format!("{app_base}/api/cameras"))
            .bearer_auth("admin-token-123")
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let idle_home = idle_cameras["cameras"]
        .as_array()
        .unwrap()
        .iter()
        .find(|camera| camera["accountId"] == "home" && camera["macId"] == "1001")
        .unwrap();
    assert_eq!(idle_home["relay"]["phase"], "idle");
    assert_eq!(idle_home["relay"]["clients"], 0);
    assert_eq!(idle_home["relay"]["upstreamConnected"], false);

    let mut restarted_stream = client
        .get(format!("{app_base}/stream/home/1001.ts"))
        .header(header::COOKIE, &session_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(restarted_stream.status(), StatusCode::OK);
    let restarted_first = tokio::time::timeout(Duration::from_secs(5), restarted_stream.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(restarted_first[0], 0x47);
    drop(restarted_stream);

    assert_eq!(
        client
            .post(format!("{app_base}/api/auth/logout"))
            .header(header::COOKIE, &session_cookie)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        client
            .get(format!("{app_base}/api/status"))
            .header(header::COOKIE, &session_cookie)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    state.begin_shutdown();
    let shutting_down = client
        .get(format!("{app_base}/api/status"))
        .bearer_auth("admin-token-123")
        .send()
        .await
        .unwrap();
    assert_eq!(shutting_down.status(), StatusCode::SERVICE_UNAVAILABLE);
    state.shutdown().await;
    app_task.abort();
    mock_task.abort();
    let _ = app_task.await;
    let _ = mock_task.await;
}

#[tokio::test]
async fn cancelled_ptz_start_is_stopped_by_the_watchdog() {
    let (mock_base, calls, mock_task) = spawn_mock().await;
    let config = test_config(&mock_base);
    let http = build_http_client(&config.upstream).unwrap();
    let runtime = AccountRuntime::new(config.accounts[0].clone(), config.upstream.clone(), http);
    runtime.refresh().await.unwrap();
    let camera = runtime.camera("1001").await.unwrap();

    calls.ptz_start_delay_ms.store(2_000, Ordering::SeqCst);
    let registry = PtzRegistry::new();
    let controller = registry.for_camera(&CameraKey::new("home", "1001")).await;
    let task_controller = Arc::clone(&controller);
    let start_task = tokio::spawn(async move {
        task_controller
            .start(camera, PtzDirection::Up, 5, 300)
            .await
    });

    let mut start_seen = false;
    for _ in 0..100 {
        if calls
            .ptz
            .lock()
            .await
            .iter()
            .any(|call| call.action == "start")
        {
            start_seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        start_seen,
        "mock upstream never received the PTZ start request"
    );

    start_task.abort();
    let _ = start_task.await;

    let mut stop_seen = false;
    for _ in 0..200 {
        if calls
            .ptz
            .lock()
            .await
            .iter()
            .any(|call| call.action == "stop")
        {
            stop_seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        stop_seen,
        "cancelling a PTZ start must still send a protective stop"
    );
    assert!(!controller.is_moving().await);

    registry.shutdown_all().await;
    mock_task.abort();
    let _ = mock_task.await;
}

#[tokio::test]
async fn slow_ptz_start_response_is_cut_off_at_the_hold_deadline() {
    let (mock_base, calls, mock_task) = spawn_mock().await;
    let config = test_config(&mock_base);
    let http = build_http_client(&config.upstream).unwrap();
    let runtime = AccountRuntime::new(config.accounts[0].clone(), config.upstream.clone(), http);
    runtime.refresh().await.unwrap();
    let camera = runtime.camera("1001").await.unwrap();

    calls.ptz_start_delay_ms.store(2_000, Ordering::SeqCst);
    let registry = PtzRegistry::new();
    let controller = registry.for_camera(&CameraKey::new("home", "1001")).await;
    let started_at = std::time::Instant::now();
    let result = controller.start(camera, PtzDirection::Left, 5, 250).await;
    let elapsed = started_at.elapsed();

    assert!(result.is_err());
    assert!(
        elapsed < Duration::from_millis(1_500),
        "start must not wait for the slow upstream response: {elapsed:?}"
    );
    let recorded = calls.ptz.lock().await.clone();
    assert!(recorded.iter().any(|call| call.action == "start"));
    assert!(
        recorded.iter().any(|call| call.action == "stop"),
        "deadline expiry must send a protective stop"
    );
    assert!(!controller.is_moving().await);

    registry.shutdown_all().await;
    mock_task.abort();
    let _ = mock_task.await;
}

#[tokio::test]
async fn http_client_never_forwards_credentials_across_origins() {
    let target_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_address = target_listener.local_addr().unwrap();
    let target_hits = Arc::new(AtomicUsize::new(0));
    let target_router = Router::new()
        .route("/target", get(mock_redirect_target))
        .with_state(RedirectTargetState {
            hits: Arc::clone(&target_hits),
        });
    let target_task = tokio::spawn(async move {
        let _ = axum::serve(target_listener, target_router).await;
    });

    let source_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let source_address = source_listener.local_addr().unwrap();
    let source_hits = Arc::new(AtomicUsize::new(0));
    let source_router = Router::new()
        .route("/cross", get(mock_redirect_cross))
        .route("/same", get(mock_redirect_same))
        .route("/target", get(mock_redirect_source_target))
        .with_state(RedirectSourceState {
            cross_target: format!("http://{target_address}/target"),
            hits: Arc::clone(&source_hits),
        });
    let source_task = tokio::spawn(async move {
        let _ = axum::serve(source_listener, source_router).await;
    });

    let source_base = format!("http://{source_address}");
    let client = build_http_client(&test_config(&source_base).upstream).unwrap();
    let cross_origin = client
        .get(format!("{source_base}/cross"))
        .header("AuthorizationToken", "cross-origin-secret")
        .send()
        .await
        .unwrap();
    assert_eq!(cross_origin.status(), StatusCode::FOUND);
    assert_eq!(
        target_hits.load(Ordering::SeqCst),
        0,
        "cross-origin redirect target must never be contacted"
    );

    let same_origin = client
        .get(format!("{source_base}/same"))
        .header("AuthorizationToken", "same-origin-secret")
        .send()
        .await
        .unwrap();
    assert_eq!(same_origin.status(), StatusCode::OK);
    assert_eq!(source_hits.load(Ordering::SeqCst), 1);
    let body: Value = same_origin.json().await.unwrap();
    assert_eq!(body["authorizationToken"], "same-origin-secret");

    source_task.abort();
    target_task.abort();
    let _ = source_task.await;
    let _ = target_task.await;
}

async fn free_tcp_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().port()
}

async fn decode_with_ffmpeg(url: &str, rtsp: bool) -> std::io::Result<std::process::Output> {
    let mut command = tokio::process::Command::new("ffmpeg");
    command.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    if rtsp {
        command.args(["-rtsp_transport", "tcp"]);
    }
    command.args([
        "-i",
        url,
        "-frames:v",
        "6",
        "-progress",
        "pipe:1",
        "-nostats",
        "-f",
        "null",
        "-",
    ]);
    command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output()
        .await
}

async fn decode_audio_with_ffmpeg(url: &str, rtsp: bool) -> std::io::Result<std::process::Output> {
    let mut command = tokio::process::Command::new("ffmpeg");
    command.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    if rtsp {
        command.args(["-rtsp_transport", "tcp"]);
    }
    command.args([
        "-i", url, "-map", "0:a:0", "-t", "2", "-ac", "1", "-ar", "16000", "-f", "s16le", "pipe:1",
    ]);
    command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output()
        .await
}

async fn assert_ffmpeg_decodes(url: &str, rtsp: bool) {
    let output = tokio::time::timeout(Duration::from_secs(15), decode_with_ffmpeg(url, rtsp))
        .await
        .expect("ffmpeg decode timed out")
        .expect("failed to launch ffmpeg");
    assert!(
        output.status.success(),
        "ffmpeg decode failed with exit code {:?}; stderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr).replace("media-token-123", "<redacted>")
    );
    let progress = String::from_utf8_lossy(&output.stdout);
    assert!(
        progress
            .lines()
            .any(|line| line.trim().starts_with("frame=") && line.trim() != "frame=0"),
        "ffmpeg reported no decoded video frames"
    );

    let audio = tokio::time::timeout(Duration::from_secs(15), decode_audio_with_ffmpeg(url, rtsp))
        .await
        .expect("ffmpeg audio decode timed out")
        .expect("failed to launch ffmpeg for audio decode");
    assert!(
        audio.status.success(),
        "ffmpeg audio decode failed with exit code {:?}; stderr: {}",
        audio.status.code(),
        String::from_utf8_lossy(&audio.stderr).replace("media-token-123", "<redacted>")
    );
    assert!(
        audio.stdout.len() >= 8_000,
        "ffmpeg decoded too little audio: {} bytes",
        audio.stdout.len()
    );
    assert!(
        audio.stdout.iter().any(|byte| *byte != 0),
        "ffmpeg decoded only silent audio"
    );
}

async fn assert_ffmpeg_rejects(url: &str, rtsp: bool) {
    let output = tokio::time::timeout(Duration::from_secs(8), decode_with_ffmpeg(url, rtsp))
        .await
        .expect("invalid token request was not rejected promptly")
        .expect("failed to launch ffmpeg");
    assert!(
        !output.status.success(),
        "ffmpeg unexpectedly accepted an invalid token"
    );
}

async fn wait_for_gateway_ready(
    client: &reqwest::Client,
    app_base: &str,
    account_id: &str,
    mac_id: &str,
) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    loop {
        let response = client
            .get(format!(
                "{app_base}/api/cameras/{account_id}/{mac_id}/gateway/status"
            ))
            .bearer_auth("admin-token-123")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let value: Value = response.json().await.unwrap();
        let gateway = &value["gateway"];
        if gateway["running"] == true
            && gateway["rtmpReady"] == true
            && gateway["rtspReady"] == true
        {
            return value;
        }
        assert_ne!(
            gateway["phase"], "failed",
            "gateway entered failed state: {}",
            gateway["lastError"]
        );
        assert!(
            tokio::time::Instant::now() < deadline,
            "gateway did not become ready in time (phase {})",
            gateway["phase"]
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn gateway_serves_authenticated_rtmp_and_rtsp_from_real_ffmpeg() {
    if std::process::Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| !status.success())
        .unwrap_or(true)
    {
        eprintln!("skipping gateway end-to-end test because ffmpeg is unavailable");
        return;
    }

    let (mock_base, calls, mock_task) = spawn_mock().await;
    let directory = tempdir().unwrap();
    let synthetic_path = directory.path().join("synthetic.ts");
    let generated = tokio::process::Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x120:rate=10",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=1000:sample_rate=48000:duration=20",
            "-t",
            "20",
            "-map",
            "0:v:0",
            "-map",
            "1:a:0",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-g",
            "10",
            "-keyint_min",
            "10",
            "-sc_threshold",
            "0",
            "-c:a",
            "aac",
            "-b:a",
            "64k",
            "-ar",
            "48000",
            "-ac",
            "2",
            "-f",
            "mpegts",
        ])
        .arg(&synthetic_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .unwrap();
    assert!(generated.success(), "failed to generate synthetic MPEG-TS");
    let synthetic = tokio::fs::read(&synthetic_path).await.unwrap();
    assert_eq!(synthetic.len() % 188, 0);
    *calls.real_media.lock().await = Some(Arc::new(synthetic));

    let rtmp_port = free_tcp_port().await;
    let rtsp_port = loop {
        let candidate = free_tcp_port().await;
        if candidate != rtmp_port {
            break candidate;
        }
    };
    let mut config = test_config(&mock_base);
    config.gateway = GatewayConfig {
        enabled: true,
        bind: "127.0.0.1".to_owned(),
        advertise_host: "127.0.0.1".to_owned(),
        rtmp_port,
        rtsp_port,
        ffmpeg: "ffmpeg".to_owned(),
        max_streams: 1,
    };
    let config_path = directory.path().join("config.toml");
    tokio::fs::write(&config_path, toml::to_string_pretty(&config).unwrap())
        .await
        .unwrap();
    let store = ConfigStore::load(&config_path).await.unwrap();
    let state = AppState::new(store).await.unwrap();
    state.refresh_account("home").await.unwrap();
    state.refresh_account("office").await.unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app_address = listener.local_addr().unwrap();
    let app_base = format!("http://{app_address}");
    let app_task = {
        let router = web::router(state.clone());
        tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        })
    };
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let gateway_base = format!("{app_base}/api/cameras/home/1001/gateway");

    assert_eq!(
        client
            .get(format!("{gateway_base}/status"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        client
            .get(format!("{gateway_base}/status"))
            .bearer_auth("media-token-123")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        client
            .post(format!("{gateway_base}/start"))
            .bearer_auth("media-token-123")
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    let (status, _, status_json) = response_json(
        client
            .get(format!("{gateway_base}/status"))
            .bearer_auth("admin-token-123")
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(status_json["gateway"]["available"], true);
    assert_eq!(status_json["gateway"]["enabled"], true);
    assert_eq!(status_json["gateway"]["running"], false);
    let status_text = status_json.to_string();
    assert!(!status_text.contains("media-token-123"));
    assert!(!status_text.contains("rtmp://"));
    assert!(!status_text.contains("rtsp://"));

    let start_response = client
        .post(format!("{gateway_base}/start"))
        .bearer_auth("admin-token-123")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(start_response.status(), StatusCode::OK);
    let start_json: Value = start_response.json().await.unwrap();
    let start_text = start_json.to_string();
    assert!(!start_text.contains("media-token-123"));
    assert!(!start_text.contains("rtmp://"));
    wait_for_gateway_ready(&client, &app_base, "home", "1001").await;

    let conflict = client
        .post(format!("{app_base}/api/cameras/office/1001/gateway/start"))
        .bearer_auth("admin-token-123")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(conflict.status(), StatusCode::CONFLICT);

    assert_eq!(
        client
            .post(format!("{gateway_base}/share"))
            .bearer_auth("media-token-123")
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let (status, _, share_json) = response_json(
        client
            .post(format!("{gateway_base}/share"))
            .bearer_auth("admin-token-123")
            .json(&json!({}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(share_json["running"], true);
    let rtmp_url = share_json["rtmpUrl"].as_str().unwrap().to_owned();
    let rtsp_url = share_json["rtspUrl"].as_str().unwrap().to_owned();
    assert_eq!(
        rtmp_url,
        format!("rtmp://127.0.0.1:{rtmp_port}/cmcamara/4_home_1001?token=media-token-123")
    );
    assert_eq!(
        rtsp_url,
        format!("rtsp://127.0.0.1:{rtsp_port}/cmcamara/4_home_1001?token=media-token-123")
    );

    let (status, _, cameras_json) = response_json(
        client
            .get(format!("{app_base}/api/cameras"))
            .bearer_auth("admin-token-123")
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cameras_text = cameras_json.to_string();
    assert!(!cameras_text.contains("media-token-123"));
    assert!(!cameras_text.contains("rtmp://"));
    assert!(!cameras_text.contains("rtsp://"));

    let (status, _, stream_share_json) = response_json(
        client
            .post(format!("{app_base}/api/cameras/home/1001/stream/share"))
            .bearer_auth("admin-token-123")
            .json(&json!({}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        stream_share_json["tsUrl"],
        "/stream/home/1001.ts?token=media-token-123"
    );
    let unauthorized_share = client
        .post(format!("{app_base}/api/cameras/home/1001/stream/share"))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(unauthorized_share.status(), StatusCode::UNAUTHORIZED);

    assert_ffmpeg_decodes(&rtmp_url, false).await;
    assert_ffmpeg_decodes(&rtsp_url, true).await;
    assert_ffmpeg_rejects(&rtmp_url.replace("media-token-123", "wrong-token"), false).await;
    assert_ffmpeg_rejects(&rtsp_url.replace("media-token-123", "wrong-token"), true).await;

    let stop_response = client
        .post(format!("{gateway_base}/stop"))
        .bearer_auth("admin-token-123")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(stop_response.status(), StatusCode::OK);
    let stop_json: Value = stop_response.json().await.unwrap();
    assert_eq!(stop_json["stopped"], true);
    assert_eq!(stop_json["gateway"]["running"], false);
    let (_, _, stopped_status) = response_json(
        client
            .get(format!("{gateway_base}/status"))
            .bearer_auth("admin-token-123")
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(stopped_status["gateway"]["phase"], "stopped");

    assert_eq!(
        client
            .post(format!("{gateway_base}/start"))
            .bearer_auth("admin-token-123")
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    wait_for_gateway_ready(&client, &app_base, "home", "1001").await;
    let (status, _, live_stop_json) = response_json(
        client
            .post(format!("{app_base}/api/cameras/home/1001/live/stop"))
            .bearer_auth("admin-token-123")
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(live_stop_json["stopped"], true);
    let (_, _, after_live_stop) = response_json(
        client
            .get(format!("{gateway_base}/status"))
            .bearer_auth("admin-token-123")
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(after_live_stop["gateway"]["running"], false);
    assert_eq!(after_live_stop["gateway"]["phase"], "stopped");

    state.shutdown().await;
    for (protocol, port) in [("RTMP", rtmp_port), ("RTSP", rtsp_port)] {
        let result = tokio::time::timeout(
            Duration::from_secs(6),
            tokio::net::TcpStream::connect(("127.0.0.1", port)),
        )
        .await;
        assert!(
            matches!(result, Ok(Err(_))),
            "{protocol} gateway port {port} still accepts connections"
        );
    }

    app_task.abort();
    mock_task.abort();
    let _ = app_task.await;
    let _ = mock_task.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn console_and_player_pages_are_served() {
    let (mock_base, _calls, mock_task) = spawn_mock().await;
    let directory = tempdir().unwrap();
    let config_path = directory.path().join("config.toml");
    tokio::fs::write(
        &config_path,
        toml::to_string_pretty(&test_config(&mock_base)).unwrap(),
    )
    .await
    .unwrap();
    let store = ConfigStore::load(&config_path).await.unwrap();
    let state = AppState::new(store).await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app_base = format!("http://{}", listener.local_addr().unwrap());
    let app_task = {
        let router = web::router(state.clone());
        tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        })
    };
    let client = reqwest::Client::new();

    let index = client.get(format!("{app_base}/")).send().await.unwrap();
    assert_eq!(index.status(), StatusCode::OK);
    let index_headers = index.headers().clone();
    let index_text = index.text().await.unwrap();
    assert!(
        index_text.contains("nsh-app"),
        "index should be the NSH console shell"
    );
    assert!(
        index_headers["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/html")
    );

    // The wasm bundle and hashed chunks are served from the embedded package.
    let wasm_path = index_text
        .split("\"wasm\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_default()
        .to_owned();
    assert!(
        wasm_path.ends_with(".wasm"),
        "index should name the wasm engine"
    );
    let wasm = client
        .get(format!("{app_base}/{wasm_path}"))
        .send()
        .await
        .unwrap();
    assert_eq!(wasm.status(), StatusCode::OK);
    assert_eq!(
        wasm.headers()["content-type"],
        header::HeaderValue::from_static("application/wasm")
    );

    // Nested package chunks (browser.<hash>/runtime.js, facades/*.js) are
    // embedded as well: the browser runtime imports them dynamically.
    let console_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("static/console");
    let mut nested_chunk = None;
    if let Ok(entries) = std::fs::read_dir(&console_dir) {
        for entry in entries.flatten().filter(|entry| entry.path().is_dir()) {
            let chunk = entry.path().join("runtime.js");
            if chunk.is_file() {
                let relative = chunk
                    .strip_prefix(&console_dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                nested_chunk = Some(relative);
                break;
            }
        }
    }
    if let Some(chunk) = nested_chunk {
        let runtime = client
            .get(format!("{app_base}/{chunk}"))
            .send()
            .await
            .unwrap();
        assert_eq!(
            runtime.status(),
            StatusCode::OK,
            "nested chunk {chunk} should be served"
        );
    }

    let player = client
        .get(format!("{app_base}/player"))
        .send()
        .await
        .unwrap();
    assert_eq!(player.status(), StatusCode::OK);
    assert_ne!(
        player
            .headers()
            .get(header::X_FRAME_OPTIONS)
            .map(|value| value.to_str().unwrap()),
        Some("DENY")
    );
    let player_csp = player.headers()[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap();
    assert!(player_csp.contains("frame-ancestors 'self' http://127.0.0.1:*"));
    assert!(player_csp.contains("connect-src 'self' http://127.0.0.1:*"));
    assert!(!player_csp.contains("frame-ancestors 'none'"));
    let player_text = player.text().await.unwrap();
    assert!(player_text.contains("/vendor/mpegts.min.js"));
    assert!(player_text.contains("/player.js"));

    let preflight = client
        .request(
            reqwest::Method::OPTIONS,
            format!("{app_base}/stream/home/1001.ts"),
        )
        .header(header::ORIGIN, "null")
        .send()
        .await
        .unwrap();
    assert_eq!(preflight.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        preflight.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        header::HeaderValue::from_static("*")
    );
    assert_eq!(
        preflight.headers()["cross-origin-resource-policy"],
        header::HeaderValue::from_static("cross-origin")
    );

    let player_js = client
        .get(format!("{app_base}/player.js"))
        .send()
        .await
        .unwrap();
    assert_eq!(player_js.status(), StatusCode::OK);
    assert!(
        player_js
            .text()
            .await
            .unwrap()
            .contains("window.parent.postMessage")
    );

    let missing = client
        .get(format!("{app_base}/no-such-asset.js"))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);

    state.shutdown().await;
    app_task.abort();
    let _ = app_task.await;
    mock_task.abort();
    let _ = mock_task.await;
}
