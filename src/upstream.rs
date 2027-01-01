use crate::config::{
    AccountConfig, ConfigError, DeviceMeta, DeviceRecord, UpstreamConfig, is_loopback_host,
    validate_upstream_url,
};
use crate::error::UpstreamError;
use crate::secret::SecretString;
use base64::Engine as _;
use md5::{Digest as _, Md5};
use rand::Rng;
use reqwest::{Client, RequestBuilder, Response};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::RwLock as StdRwLock;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{Mutex, RwLock};
use url::Url;

pub const SIGN_SALT: &str = "r8rw4d1kjwqgqqto9dwsq3ew0ip2np1b";
const JWT_REFRESH_MARGIN_SECONDS: i64 = 120;
const LIVE_URL_REFRESH_MARGIN_SECONDS: i64 = 180;
const LIVE_KEEPALIVE_REFRESH_MARGIN_SECONDS: i64 = 600;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PtzDirection {
    Up = 1,
    Down = 2,
    Left = 3,
    Right = 4,
}

impl PtzDirection {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "up" | "1" | "上" => Some(Self::Up),
            "down" | "2" | "下" => Some(Self::Down),
            "left" | "3" | "左" => Some(Self::Left),
            "right" | "4" | "右" => Some(Self::Right),
            _ => None,
        }
    }

    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

pub fn now_unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

pub fn sign_request_with(
    path: &str,
    params: BTreeMap<String, String>,
    time_ms: u128,
    nonce: u32,
) -> BTreeMap<String, String> {
    let mut unsigned = params;
    unsigned.insert("time".to_owned(), time_ms.to_string());
    unsigned.insert("nonce".to_owned(), nonce.to_string());
    let mut raw = String::new();
    for (key, value) in &unsigned {
        raw.push_str(key);
        raw.push_str(value);
    }
    raw.push_str(path);
    raw.push_str(SIGN_SALT);
    let mut hasher = Md5::new();
    hasher.update(raw.as_bytes());
    let digest = hasher.finalize();
    let mut signature = String::with_capacity(32);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut signature, "{byte:02x}");
    }
    unsigned.insert("sign".to_owned(), signature);
    unsigned
}

pub fn sign_request(path: &str, params: BTreeMap<String, String>) -> BTreeMap<String, String> {
    let time_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let nonce = rand::thread_rng().gen_range(100_000_u32..1_000_000_u32);
    sign_request_with(path, params, time_ms, nonce)
}

pub fn decode_jwt_exp(token: &str) -> Option<i64> {
    let mut parts = token.split('.');
    let _header = parts.next()?;
    let payload = parts.next()?;
    let _signature = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload))
        .ok()?;
    let value: Value = serde_json::from_slice(&decoded).ok()?;
    value.get("exp")?.as_i64()
}

#[derive(Clone)]
struct JwtState {
    token: SecretString,
    expires_at: Option<i64>,
}

impl JwtState {
    fn valid(&self) -> bool {
        self.expires_at
            .map(|expires_at| expires_at > now_unix_seconds() + JWT_REFRESH_MARGIN_SECONDS)
            .unwrap_or(true)
    }
}

#[derive(Clone)]
struct LiveLease {
    url: SecretString,
    expires_at: i64,
}

pub struct CameraRuntime {
    pub account_id: String,
    meta: StdRwLock<DeviceMeta>,
    mac_id: String,
    base_url_host: String,
    base_url: String,
    device_id: SecretString,
    web_token: SecretString,
    cookie: SecretString,
    upstream: UpstreamConfig,
    http: Client,
    jwt: Mutex<Option<JwtState>>,
    live: Mutex<Option<LiveLease>>,
    jwt_expires_at: AtomicI64,
    live_expires_at: AtomicI64,
}

impl CameraRuntime {
    fn new(
        account: &AccountConfig,
        record: &DeviceRecord,
        upstream: UpstreamConfig,
        http: Client,
    ) -> Option<Self> {
        let base_url = record.base_url.clone()?;
        if validate_upstream_url("设备 baseUrl", &base_url).is_err() {
            return None;
        }
        let expires_at = record
            .jwtoken
            .as_ref()
            .and_then(|token| decode_jwt_exp(token.expose()))
            .unwrap_or(0);
        Some(Self {
            account_id: account.id.clone(),
            meta: StdRwLock::new(record.meta.clone()),
            mac_id: record.meta.mac_id.clone(),
            base_url_host: record.meta.base_url_host.clone(),
            base_url: base_url.trim_end_matches('/').to_owned(),
            device_id: account.device_id.clone(),
            web_token: account.token.clone(),
            cookie: account.cookie.clone(),
            upstream,
            http,
            jwt: Mutex::new(record.jwtoken.clone().map(|token| JwtState {
                token,
                expires_at: (expires_at > 0).then_some(expires_at),
            })),
            live: Mutex::new(None),
            jwt_expires_at: AtomicI64::new(expires_at),
            live_expires_at: AtomicI64::new(0),
        })
    }

    fn matches_base_url(&self, base_url: &str) -> bool {
        self.base_url == base_url.trim_end_matches('/')
    }

    pub fn mac_id(&self) -> &str {
        &self.mac_id
    }

    pub fn base_url_host(&self) -> &str {
        &self.base_url_host
    }

    pub fn meta_snapshot(&self) -> DeviceMeta {
        self.meta
            .read()
            .expect("camera metadata lock poisoned")
            .clone()
    }

    fn update_meta(&self, meta: &DeviceMeta) {
        *self.meta.write().expect("camera metadata lock poisoned") = meta.clone();
    }

    pub fn jwt_expires_at(&self) -> i64 {
        self.jwt_expires_at.load(Ordering::Relaxed)
    }

    pub fn live_expires_at(&self) -> i64 {
        self.live_expires_at.load(Ordering::Relaxed)
    }

    pub fn http_client(&self) -> &Client {
        &self.http
    }

    pub fn upstream_config(&self) -> &UpstreamConfig {
        &self.upstream
    }

    async fn adopt_discovered_jwt(&self, token: Option<&SecretString>) {
        let Some(token) = token else {
            return;
        };
        let expires_at = decode_jwt_exp(token.expose());
        let mut guard = self.jwt.lock().await;
        let should_replace = guard
            .as_ref()
            .map(|current| current.token.expose() != token.expose() || !current.valid())
            .unwrap_or(true);
        if should_replace {
            *guard = Some(JwtState {
                token: token.clone(),
                expires_at,
            });
            self.jwt_expires_at
                .store(expires_at.unwrap_or(0), Ordering::Relaxed);
        }
    }

    fn upstream_headers(&self, builder: RequestBuilder, jwtoken: &SecretString) -> RequestBuilder {
        let mut builder = builder
            .header("AuthorizationJwtoken", jwtoken.expose())
            .header("Accept", "application/json")
            .header("Referer", &self.upstream.referer)
            .header("User-Agent", &self.upstream.user_agent);
        if !self.cookie.is_empty() {
            builder = builder.header("Cookie", self.cookie.expose());
        }
        builder
    }

    async fn ensure_jwt(&self, force: bool) -> Result<SecretString, UpstreamError> {
        let mut guard = self.jwt.lock().await;
        if !force
            && let Some(current) = guard.as_ref()
            && current.valid()
        {
            return Ok(current.token.clone());
        }
        let response = signed_api_get(
            &self.web_account(),
            &self.http,
            &self.upstream,
            "/camera/auth/getToken",
            BTreeMap::from([("macId".to_owned(), self.mac_id.clone())]),
        )
        .await?;
        let fresh = response
            .get("jwtoken")
            .and_then(Value::as_str)
            .or_else(|| response.pointer("/data/jwtoken").and_then(Value::as_str))
            .filter(|value| !value.is_empty())
            .ok_or(UpstreamError::InvalidResponse)?;
        let token = SecretString::new(fresh);
        let expires_at = decode_jwt_exp(fresh);
        *guard = Some(JwtState {
            token: token.clone(),
            expires_at,
        });
        self.jwt_expires_at
            .store(expires_at.unwrap_or(0), Ordering::Relaxed);
        Ok(token)
    }

    fn web_account(&self) -> AccountView<'_> {
        AccountView {
            device_id: &self.device_id,
            token: &self.web_token,
            cookie: &self.cookie,
        }
    }

    pub async fn fetch_live(&self, force: bool) -> Result<LiveLeasePublic, UpstreamError> {
        self.fetch_live_with_margin(force, LIVE_URL_REFRESH_MARGIN_SECONDS)
            .await
    }

    async fn fetch_live_with_margin(
        &self,
        force: bool,
        refresh_margin_seconds: i64,
    ) -> Result<LiveLeasePublic, UpstreamError> {
        let mut guard = self.live.lock().await;
        let now = now_unix_seconds();
        if !force
            && let Some(current) = guard.as_ref()
            && current.expires_at - refresh_margin_seconds > now
        {
            return Ok(LiveLeasePublic {
                expires_at: current.expires_at,
            });
        }

        let mut last_error = UpstreamError::InvalidResponse;
        for attempt in 0..2 {
            let jwtoken = match self.ensure_jwt(attempt > 0).await {
                Ok(token) => token,
                Err(error) => {
                    last_error = error;
                    if attempt == 0 {
                        continue;
                    }
                    return Err(last_error);
                }
            };
            let mut url = Url::parse(&format!("{}/dcs/device/getLiveAddress", self.base_url))
                .map_err(|_| UpstreamError::InvalidResponse)?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("macId", &self.mac_id);
            }
            let request = self.http.get(url).timeout(self.request_timeout());
            let response = match self.upstream_headers(request, &jwtoken).send().await {
                Ok(response) => response,
                Err(error) => {
                    last_error = classify_reqwest_error(error);
                    if attempt == 0 {
                        continue;
                    }
                    return Err(last_error);
                }
            };
            let payload = match read_json_response(response).await {
                Ok(payload) => payload,
                Err(error) => {
                    last_error = error;
                    if attempt == 0 {
                        continue;
                    }
                    return Err(last_error);
                }
            };
            match check_business_success(&payload) {
                Ok(()) => {}
                Err(error) => {
                    last_error = error;
                    if attempt == 0 {
                        continue;
                    }
                    return Err(last_error);
                }
            }
            let data = payload.get("data").ok_or(UpstreamError::InvalidResponse)?;
            let stream_url = data
                .get("liveFlv")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .or_else(|| data.get("flv").and_then(Value::as_str))
                .filter(|value| !value.is_empty())
                .ok_or(UpstreamError::InvalidResponse)?;
            validate_stream_url(stream_url)?;
            let expires_at = data
                .get("liveFlvExpire")
                .and_then(value_as_i64)
                .unwrap_or(0);
            let lease = LiveLease {
                url: SecretString::new(stream_url),
                expires_at,
            };
            self.live_expires_at.store(expires_at, Ordering::Relaxed);
            *guard = Some(lease);
            return Ok(LiveLeasePublic { expires_at });
        }
        Err(last_error)
    }

    pub async fn stream_url_secret(&self, force: bool) -> Result<SecretString, UpstreamError> {
        self.fetch_live(force).await?;
        let guard = self.live.lock().await;
        guard
            .as_ref()
            .map(|lease| lease.url.clone())
            .ok_or(UpstreamError::InvalidResponse)
    }

    pub async fn keep_alive(&self) -> Result<(), UpstreamError> {
        self.fetch_live_with_margin(false, LIVE_KEEPALIVE_REFRESH_MARGIN_SECONDS)
            .await?;
        let jwtoken = self.ensure_jwt(false).await?;
        let url = Url::parse(&format!("{}/dcs/device/keepOpenLiveAddress", self.base_url))
            .map_err(|_| UpstreamError::InvalidResponse)?;
        let form = reqwest::multipart::Form::new().text("macId", self.mac_id.clone());
        let request = self
            .http
            .post(url)
            .timeout(self.request_timeout())
            .multipart(form);
        let response = self
            .upstream_headers(request, &jwtoken)
            .send()
            .await
            .map_err(classify_reqwest_error)?;
        let payload = read_json_response(response).await?;
        check_business_success(&payload)
    }

    pub async fn ptz_control(
        &self,
        action: &str,
        direction: PtzDirection,
        speed: u8,
        ctrl_type: u8,
    ) -> Result<(), UpstreamError> {
        if !matches!(action, "start" | "stop") {
            return Err(UpstreamError::Business);
        }
        if !(1..=10).contains(&speed) {
            return Err(UpstreamError::Business);
        }
        let mut last_error = UpstreamError::Business;
        for attempt in 0..2 {
            let jwtoken = match self.ensure_jwt(attempt > 0).await {
                Ok(token) => token,
                Err(error) => {
                    last_error = error;
                    if attempt == 0 {
                        continue;
                    }
                    return Err(last_error);
                }
            };
            let mut url = Url::parse(&format!("{}/dcs/device/ptzControl", self.base_url))
                .map_err(|_| UpstreamError::InvalidResponse)?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("macId", &self.mac_id);
                pairs.append_pair("action", action);
                pairs.append_pair("direction", &direction.code().to_string());
                pairs.append_pair("ctrlType", &ctrl_type.to_string());
                pairs.append_pair("speed", &speed.to_string());
            }
            let request = self.http.get(url).timeout(self.request_timeout());
            let response = match self.upstream_headers(request, &jwtoken).send().await {
                Ok(response) => response,
                Err(error) => return Err(classify_reqwest_error(error)),
            };
            let payload = match read_json_response(response).await {
                Ok(payload) => payload,
                Err(error) => {
                    last_error = error;
                    if attempt == 0 {
                        continue;
                    }
                    return Err(last_error);
                }
            };
            match check_business_success(&payload) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    last_error = error;
                    if attempt == 0 {
                        continue;
                    }
                    return Err(last_error);
                }
            }
        }
        Err(last_error)
    }

    pub async fn media_request_headers(&self) -> Result<reqwest::header::HeaderMap, UpstreamError> {
        use reqwest::header::{ACCEPT, HeaderMap, HeaderValue, REFERER, USER_AGENT};
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
        headers.insert(
            REFERER,
            HeaderValue::from_str(&self.upstream.referer).map_err(|_| UpstreamError::Network)?,
        );
        headers.insert(
            USER_AGENT,
            HeaderValue::from_str(&self.upstream.user_agent).map_err(|_| UpstreamError::Network)?,
        );
        Ok(headers)
    }

    fn request_timeout(&self) -> Duration {
        Duration::from_secs(self.upstream.request_timeout_seconds)
    }
}

pub struct LiveLeasePublic {
    pub expires_at: i64,
}

struct AccountView<'a> {
    device_id: &'a SecretString,
    token: &'a SecretString,
    cookie: &'a SecretString,
}

pub struct AccountRuntime {
    pub account: AccountConfig,
    upstream: UpstreamConfig,
    http: Client,
    state: RwLock<AccountRuntimeState>,
    cameras: RwLock<HashMap<String, Arc<CameraRuntime>>>,
    refresh_lock: Mutex<()>,
}

#[derive(Clone, Debug, Default)]
pub struct AccountRuntimeState {
    pub devices: Vec<DeviceMeta>,
    pub loaded_once: bool,
    pub refreshing: bool,
    pub last_refresh_at: Option<String>,
    pub last_error: Option<String>,
}

impl AccountRuntime {
    pub fn new(account: AccountConfig, upstream: UpstreamConfig, http: Client) -> Self {
        Self {
            account,
            upstream,
            http,
            state: RwLock::new(AccountRuntimeState::default()),
            cameras: RwLock::new(HashMap::new()),
            refresh_lock: Mutex::new(()),
        }
    }

    pub fn id(&self) -> &str {
        &self.account.id
    }

    pub fn upstream(&self) -> &UpstreamConfig {
        &self.upstream
    }

    pub async fn snapshot(&self) -> AccountRuntimeState {
        self.state.read().await.clone()
    }

    pub async fn camera(&self, mac_id: &str) -> Option<Arc<CameraRuntime>> {
        self.cameras.read().await.get(mac_id).cloned()
    }

    pub async fn refresh(&self) -> Result<Vec<DeviceMeta>, UpstreamError> {
        let _refresh_guard = self.refresh_lock.lock().await;
        {
            self.state.write().await.refreshing = true;
        }
        let result = list_devices(&self.account, &self.http, &self.upstream).await;
        let (devices, cameras) = match result {
            Ok(records) => {
                let existing = self.cameras.read().await.clone();
                let mut cameras = HashMap::new();
                let mut devices = Vec::with_capacity(records.len());
                for record in records {
                    devices.push(record.meta.clone());
                    if !record.meta.supported {
                        continue;
                    }
                    if let Some(base_url) = &record.base_url {
                        let camera = existing
                            .get(&record.meta.mac_id)
                            .filter(|camera| camera.matches_base_url(base_url))
                            .cloned()
                            .or_else(|| {
                                CameraRuntime::new(
                                    &self.account,
                                    &record,
                                    self.upstream.clone(),
                                    self.http.clone(),
                                )
                                .map(Arc::new)
                            });
                        if let Some(camera) = camera {
                            camera.update_meta(&record.meta);
                            camera.adopt_discovered_jwt(record.jwtoken.as_ref()).await;
                            cameras.insert(record.meta.mac_id.clone(), camera);
                        }
                    }
                }
                (devices, cameras)
            }
            Err(error) => {
                let mut state = self.state.write().await;
                state.refreshing = false;
                state.last_error = Some(error.public_message());
                return Err(error);
            }
        };
        *self.cameras.write().await = cameras;
        let mut state = self.state.write().await;
        state.devices = devices.clone();
        state.loaded_once = true;
        state.refreshing = false;
        state.last_refresh_at = Some(chrono::Utc::now().to_rfc3339());
        state.last_error = None;
        Ok(devices)
    }
}

pub async fn list_devices(
    account: &AccountConfig,
    http: &Client,
    upstream: &UpstreamConfig,
) -> Result<Vec<DeviceRecord>, UpstreamError> {
    let payload = signed_api_get(
        &AccountView {
            device_id: &account.device_id,
            token: &account.token,
            cookie: &account.cookie,
        },
        http,
        upstream,
        "/camera/core/api/bind/queryList",
        BTreeMap::from([
            ("user_id".to_owned(), account.phone.expose().to_owned()),
            ("page".to_owned(), "0".to_owned()),
            ("number".to_owned(), "200".to_owned()),
        ]),
    )
    .await?;
    let data = payload
        .get("data")
        .and_then(Value::as_array)
        .ok_or(UpstreamError::InvalidResponse)?;
    Ok(data.iter().filter_map(parse_device).collect())
}

async fn signed_api_get(
    account: &AccountView<'_>,
    http: &Client,
    upstream: &UpstreamConfig,
    path: &str,
    params: BTreeMap<String, String>,
) -> Result<Value, UpstreamError> {
    let signed = sign_request(path, params);
    let base = Url::parse(&upstream.web_base).map_err(|_| UpstreamError::InvalidResponse)?;
    let mut url = base
        .join(path)
        .map_err(|_| UpstreamError::InvalidResponse)?;
    {
        let mut pairs = url.query_pairs_mut();
        for (key, value) in signed {
            pairs.append_pair(&key, &value);
        }
    }
    let mut request = http
        .get(url)
        .timeout(Duration::from_secs(upstream.request_timeout_seconds))
        .header("AppName", "ydkj")
        .header("Version", "1.8.0")
        .header("AppVersion", "8.0.0")
        .header("AuthorizationToken", account.token.expose())
        .header("DeviceId", account.device_id.expose())
        .header("DeviceType", "WEB")
        .header("Content-Type", "application/json")
        .header("cache-control", "no-cache")
        .header("pragma", "no-cache")
        .header("expires", "-1")
        .header("Accept", "application/json, text/plain, */*")
        .header("Referer", &upstream.referer)
        .header("User-Agent", &upstream.user_agent);
    if !account.cookie.is_empty() {
        request = request.header("Cookie", account.cookie.expose());
    }
    let response = request.send().await.map_err(classify_reqwest_error)?;
    let payload = read_json_response(response).await?;
    check_business_success(&payload)?;
    Ok(payload)
}

fn parse_device(value: &Value) -> Option<DeviceRecord> {
    let object = value.as_object()?;
    let mac_id = value_to_string(object.get("mac_id")?)?;
    if mac_id.is_empty() {
        return None;
    }
    let device_type = object.get("deviceType").and_then(value_as_i64);
    let access_type = object.get("accessType").and_then(value_as_i64);
    let is_v2 = device_type == Some(0) && access_type == Some(0);
    let base_url = object
        .get("baseUrl")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);
    let valid_base_url = base_url
        .as_deref()
        .map(|url| validate_upstream_url("设备 baseUrl", url).is_ok())
        .unwrap_or(false);
    let supported = is_v2 && valid_base_url;
    let name = object
        .get("mac_name")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            object
                .get("devicename")
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or(&mac_id)
        .to_owned();
    let model = object
        .get("mac_model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let base_url_host = base_url
        .as_deref()
        .and_then(|value| Url::parse(value).ok())
        .and_then(|url| url.host_str().map(ToOwned::to_owned))
        .unwrap_or_default();
    let jwtoken = object
        .get("jwtoken")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(SecretString::new);
    Some(DeviceRecord {
        meta: DeviceMeta {
            mac_id,
            name,
            model,
            online: object.get("mac_status").map(flag_enabled).unwrap_or(false),
            ptz_support: object.get("ptz_support").map(flag_enabled).unwrap_or(false),
            supported,
            cloud_status: object.get("cloud_status").cloned(),
            base_url_host,
            device_type,
            access_type,
        },
        base_url: supported.then_some(base_url).flatten(),
        jwtoken,
    })
}

fn value_to_string(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        _ => None,
    }
}

fn value_as_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|number| number as i64)),
        Value::String(value) => value.parse().ok(),
        Value::Bool(value) => Some(i64::from(*value)),
        _ => None,
    }
}

fn flag_enabled(value: &Value) -> bool {
    match value {
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_i64() == Some(1),
        Value::String(value) => matches!(
            value.as_str(),
            "1" | "true" | "TRUE" | "True" | "yes" | "YES" | "Yes"
        ),
        _ => false,
    }
}

fn validate_stream_url(value: &str) -> Result<(), UpstreamError> {
    let parsed = Url::parse(value).map_err(|_| UpstreamError::InvalidStreamUrl)?;
    let host = parsed.host_str().ok_or(UpstreamError::InvalidStreamUrl)?;
    match parsed.scheme() {
        "https" => Ok(()),
        "http" if is_loopback_host(host) => Ok(()),
        _ => Err(UpstreamError::InvalidStreamUrl),
    }
}

async fn read_json_response(response: Response) -> Result<Value, UpstreamError> {
    let status = response.status();
    if !status.is_success() {
        return Err(if matches!(status.as_u16(), 401 | 403) {
            UpstreamError::Authentication
        } else {
            UpstreamError::Http(status.as_u16())
        });
    }
    let text = response.text().await.map_err(classify_reqwest_error)?;
    serde_json::from_str(&text).map_err(|_| UpstreamError::InvalidResponse)
}

fn check_business_success(payload: &Value) -> Result<(), UpstreamError> {
    let code = payload.get("code").unwrap_or(&Value::Null);
    let success = match code {
        Value::Number(number) => {
            matches!(number.as_i64(), Some(0 | 200 | 1_000_000))
        }
        Value::String(value) => matches!(value.as_str(), "0" | "200" | "1000000"),
        _ => false,
    };
    if success {
        return Ok(());
    }
    let numeric = value_as_i64(code).unwrap_or(-1);
    if matches!(numeric, 5_200_003 | 1009 | 1011 | 1014) {
        Err(UpstreamError::Authentication)
    } else {
        Err(UpstreamError::Business)
    }
}

fn classify_reqwest_error(error: reqwest::Error) -> UpstreamError {
    if error.is_timeout() {
        UpstreamError::Timeout
    } else {
        UpstreamError::Network
    }
}

fn same_origin_urls(left: &Url, right: &Url) -> bool {
    left.scheme() == right.scheme()
        && left
            .host_str()
            .zip(right.host_str())
            .is_some_and(|(left, right)| left.eq_ignore_ascii_case(right))
        && left.port_or_known_default() == right.port_or_known_default()
}

fn same_origin_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("too many redirects");
        }
        let Some(previous) = attempt.previous().last() else {
            return attempt.stop();
        };
        if same_origin_urls(previous, attempt.url()) {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

pub fn build_http_client(upstream: &UpstreamConfig) -> Result<Client, ConfigError> {
    Client::builder()
        .connect_timeout(Duration::from_secs(
            upstream.request_timeout_seconds.clamp(1, 15),
        ))
        .redirect(same_origin_redirect_policy())
        .build()
        .map_err(|error| ConfigError::Validation(format!("无法创建 HTTP 客户端：{error}")))
}

pub fn camera_public_relay_info(camera: &CameraRuntime) -> (Option<String>, Option<i64>) {
    let jwt = camera.jwt_expires_at();
    let live = camera.live_expires_at();
    (
        (jwt > 0)
            .then(|| chrono::DateTime::from_timestamp(jwt, 0))
            .flatten()
            .map(|value| value.to_rfc3339()),
        (live > 0).then_some(live),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signing_matches_a_fixed_vector() {
        let signed = sign_request_with(
            "/camera/core/api/bind/queryList",
            BTreeMap::from([
                ("user_id".to_owned(), "13800138000".to_owned()),
                ("page".to_owned(), "0".to_owned()),
                ("number".to_owned(), "200".to_owned()),
            ]),
            1_798_744_776_108,
            770_345,
        );
        assert_eq!(
            signed.get("sign").map(String::as_str),
            Some("eb37a2f018c043545a21f87b1f9ac5ff")
        );
    }

    #[test]
    fn parses_direction_aliases() {
        assert_eq!(PtzDirection::parse("up"), Some(PtzDirection::Up));
        assert_eq!(PtzDirection::parse("4"), Some(PtzDirection::Right));
        assert_eq!(PtzDirection::parse("左"), Some(PtzDirection::Left));
        assert_eq!(PtzDirection::parse("nope"), None);
    }

    #[test]
    fn parses_v2_device_with_string_and_numeric_fields() {
        let raw = serde_json::json!({
            "mac_id": 1001,
            "mac_name": "前门",
            "mac_model": "TEST",
            "deviceType": 0,
            "accessType": "0",
            "mac_status": "1",
            "ptz_support": true,
            "cloud_status": 1,
            "baseUrl": "https://camera.example.test:2443",
            "jwtoken": "a.b.c"
        });
        let record = parse_device(&raw).unwrap();
        assert_eq!(record.meta.mac_id, "1001");
        assert!(record.meta.online);
        assert!(record.meta.ptz_support);
        assert!(record.meta.supported);
        assert_eq!(record.meta.base_url_host, "camera.example.test");
    }

    #[test]
    fn redirects_are_limited_to_the_same_origin() {
        let base = Url::parse("https://video.komect.com:443/a").unwrap();
        assert!(same_origin_urls(
            &base,
            &Url::parse("https://VIDEO.KOMECT.COM:443/b").unwrap()
        ));
        assert!(!same_origin_urls(
            &base,
            &Url::parse("http://video.komect.com/a").unwrap()
        ));
        assert!(!same_origin_urls(
            &base,
            &Url::parse("https://video.komect.com:8443/a").unwrap()
        ));
        assert!(!same_origin_urls(
            &base,
            &Url::parse("https://evil.example/a").unwrap()
        ));
    }

    #[test]
    fn camera_metadata_updates_are_visible_to_permission_checks() {
        let upstream = UpstreamConfig::default();
        let http = build_http_client(&upstream).unwrap();
        let account = AccountConfig {
            id: "home".to_owned(),
            label: "家里".to_owned(),
            phone: SecretString::new("13800138000"),
            device_id: SecretString::new("device-home"),
            token: SecretString::new("token-home"),
            cookie: SecretString::default(),
            enabled: true,
        };
        let initial = DeviceMeta {
            mac_id: "1001".to_owned(),
            name: "前门".to_owned(),
            model: "TEST".to_owned(),
            online: false,
            ptz_support: false,
            supported: true,
            cloud_status: None,
            base_url_host: "camera.example.test".to_owned(),
            device_type: Some(0),
            access_type: Some(0),
        };
        let record = DeviceRecord {
            meta: initial.clone(),
            base_url: Some("https://camera.example.test:2443".to_owned()),
            jwtoken: None,
        };
        let camera = CameraRuntime::new(&account, &record, upstream, http).unwrap();
        assert!(!camera.meta_snapshot().online);

        let mut refreshed = initial;
        refreshed.online = true;
        refreshed.ptz_support = true;
        camera.update_meta(&refreshed);
        let snapshot = camera.meta_snapshot();
        assert!(snapshot.online);
        assert!(snapshot.ptz_support);
        assert!(snapshot.supported);
    }
}
