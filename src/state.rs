use crate::config::{
    AccountConfig, CameraOverride, Config, ConfigStore, StoreError, UpstreamConfig,
    validate_header_secret, validate_identifier, validate_phone,
};
use crate::error::{ApiError, UpstreamError};
use crate::gateway::{Gateway, GatewayError, GatewayStatus};
use crate::ptz::{CameraPtz, PtzActionResult, PtzRegistry};
use crate::relay::{CameraKey, RelayError, RelayHub, RelayStatus};
use crate::secret::SecretString;
use crate::upstream::{
    AccountRuntime, CameraRuntime, PtzDirection, build_http_client, list_devices,
};
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock as StdRwLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::{Mutex, RwLock};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub struct AppState {
    inner: Arc<Inner>,
}

struct Inner {
    store: ConfigStore,
    http: reqwest::Client,
    accounts: RwLock<HashMap<String, Arc<AccountRuntime>>>,
    sessions: RwLock<HashMap<String, SessionRecord>>,
    hubs: Mutex<HashMap<CameraKey, Arc<RelayHub>>>,
    ptz: PtzRegistry,
    gateway: StdRwLock<GatewayRuntimeState>,
    config_write: Mutex<()>,
    shutting_down: AtomicBool,
}

struct GatewayRuntimeState {
    enabled: bool,
    instance: Option<Arc<Gateway>>,
    startup_error: Option<String>,
}

impl GatewayRuntimeState {
    fn snapshot(&self) -> (bool, Option<Arc<Gateway>>, Option<String>) {
        (
            self.enabled,
            self.instance.clone(),
            self.startup_error.clone(),
        )
    }
}

#[derive(Clone, Copy)]
struct SessionRecord {
    expires_at: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    pub id: String,
    pub label: String,
    pub phone_masked: String,
    pub enabled: bool,
    pub has_token: bool,
    pub has_cookie: bool,
    pub loaded_once: bool,
    pub refreshing: bool,
    pub last_refresh_at: Option<String>,
    pub last_error: Option<String>,
    pub device_count: usize,
    pub online_count: usize,
    pub supported_count: usize,
    pub active_streams: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraView {
    pub account_id: String,
    pub account_label: String,
    pub account_enabled: bool,
    pub mac_id: String,
    pub name: String,
    pub upstream_name: String,
    pub custom_name: bool,
    pub model: String,
    pub online: bool,
    pub ptz_support: bool,
    pub supported: bool,
    pub enabled: bool,
    pub cloud_status: Option<serde_json::Value>,
    pub base_url_host: String,
    pub device_type: Option<i64>,
    pub access_type: Option<i64>,
    pub jwt_expires_at: Option<String>,
    pub live_expires_at: Option<i64>,
    pub stream_path: Option<String>,
    pub relay: Option<RelayStatus>,
    pub ptz_moving: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStatus {
    pub version: &'static str,
    pub accounts: usize,
    pub enabled_accounts: usize,
    pub devices: usize,
    pub cameras: usize,
    pub online_cameras: usize,
    pub active_streams: usize,
    pub ptz_moving: usize,
    pub bind: String,
    pub allow_remote: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountCreateRequest {
    pub id: Option<String>,
    pub label: String,
    pub phone: String,
    pub device_id: String,
    pub token: String,
    #[serde(default)]
    pub cookie: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountUpdateRequest {
    pub label: Option<String>,
    pub phone: Option<String>,
    pub device_id: Option<String>,
    pub token: Option<String>,
    pub cookie: Option<String>,
    #[serde(default)]
    pub clear_cookie: bool,
    pub enabled: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraPatchRequest {
    pub name: Option<String>,
    pub enabled: Option<bool>,
    #[serde(default)]
    pub reset: bool,
}

fn default_enabled() -> bool {
    true
}

impl AppState {
    pub async fn new(store: ConfigStore) -> Result<Self, ConfigErrorWrapper> {
        let config = store.snapshot().await;
        let http = build_http_client(&config.upstream)
            .map_err(|error| ConfigErrorWrapper::new(error.to_string()))?;
        let mut accounts = HashMap::new();
        for account in config.accounts.iter().cloned() {
            let runtime = Arc::new(AccountRuntime::new(
                account.clone(),
                config.upstream.clone(),
                http.clone(),
            ));
            accounts.insert(account.id, runtime);
        }
        let gateway = if config.gateway.enabled {
            match Gateway::start(config.gateway.clone(), config.auth.media_token.clone()).await {
                Ok(gateway) => GatewayRuntimeState {
                    enabled: true,
                    instance: Some(gateway),
                    startup_error: None,
                },
                Err(error) => {
                    tracing::error!(error = %error, "RTMP/RTSP gateway failed to start");
                    GatewayRuntimeState {
                        enabled: true,
                        instance: None,
                        startup_error: Some(error.to_string()),
                    }
                }
            }
        } else {
            GatewayRuntimeState {
                enabled: false,
                instance: None,
                startup_error: None,
            }
        };
        let state = Self {
            inner: Arc::new(Inner {
                store,
                http,
                accounts: RwLock::new(accounts),
                sessions: RwLock::new(HashMap::new()),
                hubs: Mutex::new(HashMap::new()),
                ptz: PtzRegistry::new(),
                gateway: StdRwLock::new(gateway),
                config_write: Mutex::new(()),
                shutting_down: AtomicBool::new(false),
            }),
        };
        Ok(state)
    }

    pub async fn config(&self) -> Config {
        self.inner.store.snapshot().await
    }

    pub async fn upstream_config(&self) -> UpstreamConfig {
        self.inner.store.snapshot().await.upstream
    }

    pub async fn spawn_initial_refreshes(&self) {
        let config = self.config().await;
        let mut tasks = Vec::new();
        for account in config
            .accounts
            .into_iter()
            .filter(|account| account.enabled)
        {
            let state = self.clone();
            tasks.push(tokio::spawn(async move {
                if let Err(error) = state.refresh_account_internal(&account.id).await {
                    tracing::warn!(
                        account = %account.id,
                        message = %error.message,
                        "Initial account refresh failed"
                    );
                }
            }));
        }
        for task in tasks {
            let _ = task.await;
        }
    }

    pub async fn create_session(&self, ttl_minutes: u64) -> String {
        let token = crate::config::generate_secret(32).expose().to_owned();
        let expires_at = now_unix_seconds() + (ttl_minutes as i64 * 60);
        let mut sessions = self.inner.sessions.write().await;
        prune_sessions(&mut sessions);
        sessions.insert(token.clone(), SessionRecord { expires_at });
        token
    }

    pub async fn session_valid(&self, token: &str) -> Option<i64> {
        let mut sessions = self.inner.sessions.write().await;
        let now = now_unix_seconds();
        match sessions.get(token).copied() {
            Some(record) if record.expires_at > now => Some(record.expires_at),
            Some(_) => {
                sessions.remove(token);
                None
            }
            None => None,
        }
    }

    pub async fn remove_session(&self, token: &str) {
        self.inner.sessions.write().await.remove(token);
    }

    pub async fn clear_sessions(&self) {
        self.inner.sessions.write().await.clear();
    }

    pub fn begin_shutdown(&self) {
        self.inner.shutting_down.store(true, Ordering::SeqCst);
        self.inner.ptz.begin_shutdown();
        if let Some(gateway) = self.gateway_instance() {
            gateway.begin_shutdown();
        }
    }

    pub fn is_shutting_down(&self) -> bool {
        self.inner.shutting_down.load(Ordering::SeqCst)
    }

    fn gateway_runtime(&self) -> (bool, Option<Arc<Gateway>>, Option<String>) {
        self.inner
            .gateway
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .snapshot()
    }

    fn gateway_instance(&self) -> Option<Arc<Gateway>> {
        self.gateway_runtime().1
    }

    fn gateway_without_instance_status(
        enabled: bool,
        startup_error: Option<String>,
    ) -> GatewayStatus {
        if enabled {
            GatewayStatus {
                available: false,
                enabled: true,
                running: false,
                phase: "failed".to_owned(),
                rtmp_ready: false,
                rtsp_ready: false,
                clients: 0,
                last_error: startup_error
                    .or_else(|| Some("转码网关启动失败，请检查 FFmpeg 与端口配置".to_owned())),
            }
        } else {
            GatewayStatus {
                available: true,
                enabled: false,
                running: false,
                phase: "stopped".to_owned(),
                rtmp_ready: false,
                rtsp_ready: false,
                clients: 0,
                last_error: None,
            }
        }
    }

    async fn gateway_status_for_key(&self, key: &CameraKey) -> GatewayStatus {
        let (enabled, instance, startup_error) = self.gateway_runtime();
        match instance {
            Some(gateway) => gateway.status(key).await,
            None => Self::gateway_without_instance_status(enabled, startup_error),
        }
    }

    pub async fn status(&self) -> AppStatus {
        let config = self.config().await;
        let runtimes = self.inner.accounts.read().await.clone();
        let mut devices = 0_usize;
        let mut cameras = 0_usize;
        let mut online_cameras = 0_usize;
        for runtime in runtimes.values() {
            let snapshot = runtime.snapshot().await;
            devices += snapshot.devices.len();
            for device in snapshot.devices {
                if device.supported {
                    cameras += 1;
                    if device.online {
                        online_cameras += 1;
                    }
                }
            }
        }
        let hubs = self.inner.hubs.lock().await;
        let active_streams = hubs
            .values()
            .filter(|hub| {
                let status = hub.status();
                status.clients > 0 || status.upstream_connected
            })
            .count();
        drop(hubs);
        AppStatus {
            version: env!("CARGO_PKG_VERSION"),
            accounts: config.accounts.len(),
            enabled_accounts: config
                .accounts
                .iter()
                .filter(|account| account.enabled)
                .count(),
            devices,
            cameras,
            online_cameras,
            active_streams,
            ptz_moving: self.inner.ptz.active_count().await,
            bind: config.server.bind,
            allow_remote: config.server.allow_remote,
        }
    }

    pub async fn accounts(&self) -> Vec<AccountView> {
        let config = self.config().await;
        let runtimes = self.inner.accounts.read().await.clone();
        let hubs = self.inner.hubs.lock().await;
        let mut result = Vec::new();
        for account in &config.accounts {
            let Some(runtime) = runtimes.get(&account.id) else {
                continue;
            };
            let snapshot = runtime.snapshot().await;
            let supported_count = snapshot
                .devices
                .iter()
                .filter(|device| device.supported)
                .count();
            let online_count = snapshot
                .devices
                .iter()
                .filter(|device| device.online)
                .count();
            let active_streams = hubs
                .iter()
                .filter(|(key, hub)| {
                    key.account_id == account.id
                        && (hub.status().clients > 0 || hub.status().upstream_connected)
                })
                .count();
            result.push(AccountView {
                id: account.id.clone(),
                label: account.label.clone(),
                phone_masked: mask_phone(account.phone.expose()),
                enabled: account.enabled,
                has_token: !account.token.is_empty(),
                has_cookie: !account.cookie.is_empty(),
                loaded_once: snapshot.loaded_once,
                refreshing: snapshot.refreshing,
                last_refresh_at: snapshot.last_refresh_at,
                last_error: snapshot.last_error,
                device_count: snapshot.devices.len(),
                online_count,
                supported_count,
                active_streams,
            });
        }
        result
    }

    pub async fn cameras(&self, filter_account: Option<&str>) -> Vec<CameraView> {
        let config = self.config().await;
        let runtimes = self.inner.accounts.read().await.clone();
        let hubs = self.inner.hubs.lock().await;
        let mut result = Vec::new();
        for account in &config.accounts {
            if filter_account.is_some_and(|filter| filter != account.id) {
                continue;
            }
            let Some(runtime) = runtimes.get(&account.id) else {
                continue;
            };
            let snapshot = runtime.snapshot().await;
            for device in snapshot.devices {
                let camera = runtime.camera(&device.mac_id).await;
                let override_config = config.camera_override(&account.id, &device.mac_id);
                let enabled = override_config.map(|value| value.enabled).unwrap_or(true);
                let custom_name = override_config.and_then(|value| value.name.clone());
                let key = CameraKey::new(account.id.clone(), device.mac_id.clone());
                let relay = hubs.get(&key).map(|hub| hub.status());
                let ptz_moving = self.inner.ptz.for_camera(&key).await.is_moving().await;
                let (jwt_expires_at, live_expires_at) = match &camera {
                    Some(camera) => (
                        timestamp_iso(camera.jwt_expires_at()),
                        (camera.live_expires_at() > 0).then_some(camera.live_expires_at()),
                    ),
                    None => (None, None),
                };
                result.push(CameraView {
                    account_id: account.id.clone(),
                    account_label: account.label.clone(),
                    account_enabled: account.enabled,
                    mac_id: device.mac_id.clone(),
                    name: custom_name.clone().unwrap_or_else(|| device.name.clone()),
                    upstream_name: device.name.clone(),
                    custom_name: custom_name.is_some(),
                    model: device.model.clone(),
                    online: device.online,
                    ptz_support: device.ptz_support,
                    supported: device.supported,
                    enabled,
                    cloud_status: device.cloud_status.clone(),
                    base_url_host: device.base_url_host.clone(),
                    device_type: device.device_type,
                    access_type: device.access_type,
                    jwt_expires_at,
                    live_expires_at,
                    stream_path: (device.supported && camera.is_some())
                        .then(|| format!("/stream/{}/{}.ts", account.id, device.mac_id)),
                    relay,
                    ptz_moving,
                });
            }
        }
        result
    }

    pub async fn add_account(
        &self,
        request: AccountCreateRequest,
    ) -> Result<AccountView, ApiError> {
        let _write = self.inner.config_write.lock().await;
        let id = request
            .id
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(generate_account_id);
        validate_identifier("账户 id", &id)
            .map_err(|error| ApiError::bad_request(error.to_string()))?;
        let label = normalize_label(&request.label)?;
        validate_phone(&request.phone).map_err(|error| ApiError::bad_request(error.to_string()))?;
        let device_id = normalize_header_secret("deviceId", &request.device_id, 256)?;
        let token = normalize_header_secret("token", &request.token, 8_192)?;
        validate_cookie(&request.cookie)?;
        let mut config = self.config().await;
        if config.account(&id).is_some() {
            return Err(ApiError::conflict("账号 id 已存在"));
        }
        let account = AccountConfig {
            id: id.clone(),
            label,
            phone: SecretString::new(request.phone.trim()),
            device_id: SecretString::new(device_id),
            token: SecretString::new(token),
            cookie: SecretString::new(request.cookie.trim()),
            enabled: request.enabled,
        };
        config.accounts.push(account.clone());
        self.inner
            .store
            .replace(config)
            .await
            .map_err(store_error_to_api)?;
        let runtime = Arc::new(AccountRuntime::new(
            account,
            self.upstream_config().await,
            self.inner.http.clone(),
        ));
        self.inner
            .accounts
            .write()
            .await
            .insert(id.clone(), runtime);
        if request.enabled {
            self.spawn_refresh(&id);
        }
        self.account_view(&id).await.ok_or(ApiError::internal())
    }

    pub async fn update_account(
        &self,
        account_id: &str,
        request: AccountUpdateRequest,
    ) -> Result<AccountView, ApiError> {
        let _write = self.inner.config_write.lock().await;
        let mut config = self.config().await;
        let existing = config
            .account(account_id)
            .cloned()
            .ok_or_else(|| ApiError::not_found("账号不存在"))?;
        let label = request
            .label
            .map(|value| normalize_label(&value))
            .transpose()?
            .unwrap_or(existing.label);
        let phone = match request.phone.filter(|value| !value.trim().is_empty()) {
            Some(value) => {
                validate_phone(value.trim())
                    .map_err(|error| ApiError::bad_request(error.to_string()))?;
                SecretString::new(value.trim())
            }
            None => existing.phone,
        };
        let device_id = match request.device_id.filter(|value| !value.trim().is_empty()) {
            Some(value) => SecretString::new(normalize_header_secret("deviceId", &value, 256)?),
            None => existing.device_id,
        };
        let token = match request.token.filter(|value| !value.trim().is_empty()) {
            Some(value) => SecretString::new(normalize_header_secret("token", &value, 8_192)?),
            None => existing.token,
        };
        let cookie = if request.clear_cookie {
            SecretString::default()
        } else if let Some(value) = request.cookie.filter(|value| !value.trim().is_empty()) {
            validate_cookie(&value)?;
            SecretString::new(value.trim())
        } else {
            existing.cookie
        };
        let updated = AccountConfig {
            id: account_id.to_owned(),
            label,
            phone,
            device_id,
            token,
            cookie,
            enabled: request.enabled.unwrap_or(existing.enabled),
        };
        let Some(index) = config
            .accounts
            .iter()
            .position(|account| account.id == account_id)
        else {
            return Err(ApiError::not_found("账号不存在"));
        };
        config.accounts[index] = updated.clone();
        self.inner
            .store
            .replace(config)
            .await
            .map_err(store_error_to_api)?;

        let runtime = Arc::new(AccountRuntime::new(
            updated.clone(),
            self.upstream_config().await,
            self.inner.http.clone(),
        ));
        self.inner
            .accounts
            .write()
            .await
            .insert(account_id.to_owned(), runtime);
        self.stop_account_resources(account_id).await;
        if updated.enabled {
            self.spawn_refresh(account_id);
        }
        self.account_view(account_id)
            .await
            .ok_or(ApiError::internal())
    }

    pub async fn delete_account(&self, account_id: &str) -> Result<(), ApiError> {
        let _write = self.inner.config_write.lock().await;
        let mut config = self.config().await;
        let before = config.accounts.len();
        config.accounts.retain(|account| account.id != account_id);
        if config.accounts.len() == before {
            return Err(ApiError::not_found("账号不存在"));
        }
        config
            .cameras
            .retain(|camera| camera.account_id != account_id);
        self.inner
            .store
            .replace(config)
            .await
            .map_err(store_error_to_api)?;
        self.stop_account_resources(account_id).await;
        self.inner.accounts.write().await.remove(account_id);
        Ok(())
    }

    pub async fn refresh_account(&self, account_id: &str) -> Result<Vec<CameraView>, ApiError> {
        self.refresh_account_internal(account_id).await?;
        Ok(self.cameras(Some(account_id)).await)
    }

    async fn refresh_account_internal(&self, account_id: &str) -> Result<(), ApiError> {
        let runtime = self
            .inner
            .accounts
            .read()
            .await
            .get(account_id)
            .cloned()
            .ok_or_else(|| ApiError::not_found("账号不存在"))?;
        runtime.refresh().await.map_err(ApiError::bad_gateway)?;
        Ok(())
    }

    pub async fn refresh_all(&self) -> Vec<(String, Result<(), String>)> {
        let accounts = self.inner.accounts.read().await.clone();
        let tasks = accounts.into_keys().map(|id| {
            let state = self.clone();
            async move {
                let result = state
                    .refresh_account_internal(&id)
                    .await
                    .map_err(|error| error.message);
                (id, result)
            }
        });
        join_all(tasks).await
    }

    pub async fn patch_camera(
        &self,
        account_id: &str,
        mac_id: &str,
        request: CameraPatchRequest,
    ) -> Result<CameraView, ApiError> {
        validate_identifier("账号 id", account_id)
            .map_err(|error| ApiError::bad_request(error.to_string()))?;
        validate_identifier("摄像头 id", mac_id)
            .map_err(|error| ApiError::bad_request(error.to_string()))?;
        let _write = self.inner.config_write.lock().await;
        let mut config = self.config().await;
        let runtime = self
            .inner
            .accounts
            .read()
            .await
            .get(account_id)
            .cloned()
            .ok_or_else(|| ApiError::not_found("账号不存在"))?;
        let _device = runtime
            .snapshot()
            .await
            .devices
            .into_iter()
            .find(|device| device.mac_id == mac_id)
            .ok_or_else(|| ApiError::not_found("摄像头不存在，请先刷新账号"))?;
        if request.reset {
            config.remove_camera_override(account_id, mac_id);
        } else {
            let current = config
                .camera_override(account_id, mac_id)
                .cloned()
                .unwrap_or(CameraOverride {
                    account_id: account_id.to_owned(),
                    mac_id: mac_id.to_owned(),
                    name: None,
                    enabled: true,
                });
            let name = match request.name {
                Some(value) if !value.trim().is_empty() => {
                    if value.trim().chars().count() > 80 {
                        return Err(ApiError::bad_request("摄像头名称不得超过 80 字符"));
                    }
                    Some(value.trim().to_owned())
                }
                Some(_) => return Err(ApiError::bad_request("摄像头名称不能为空")),
                None => current.name,
            };
            let enabled = request.enabled.unwrap_or(current.enabled);
            config.set_camera_override(
                account_id,
                mac_id,
                CameraOverride {
                    account_id: account_id.to_owned(),
                    mac_id: mac_id.to_owned(),
                    name,
                    enabled,
                },
            );
        }
        self.inner
            .store
            .replace(config)
            .await
            .map_err(store_error_to_api)?;
        if request.enabled == Some(false) {
            self.stop_camera_resources(&CameraKey::new(account_id, mac_id))
                .await;
        }
        self.cameras(Some(account_id))
            .await
            .into_iter()
            .find(|camera| camera.mac_id == mac_id)
            .ok_or(ApiError::internal())
    }

    pub async fn hub_for_camera(
        &self,
        account_id: &str,
        mac_id: &str,
    ) -> Result<Arc<RelayHub>, ApiError> {
        if self.is_shutting_down() {
            return Err(ApiError::service_unavailable("服务正在关闭"));
        }
        let camera = self
            .resolve_operable_camera(account_id, mac_id, false)
            .await?;
        let key = CameraKey::new(account_id, mac_id);
        let upstream = self.upstream_config().await;
        let mut hubs = self.inner.hubs.lock().await;
        if self.is_shutting_down() {
            return Err(ApiError::service_unavailable("服务正在关闭"));
        }
        if let Some(existing) = hubs.get(&key) {
            if existing.uses_camera(&camera) {
                return Ok(Arc::clone(existing));
            }
            existing.stop().await;
        }
        let hub = Arc::new(RelayHub::new(camera, upstream));
        hubs.insert(key, Arc::clone(&hub));
        Ok(hub)
    }

    pub async fn start_live(&self, account_id: &str, mac_id: &str) -> Result<CameraView, ApiError> {
        let hub = self.hub_for_camera(account_id, mac_id).await?;
        hub.prewarm().await;
        self.cameras(Some(account_id))
            .await
            .into_iter()
            .find(|camera| camera.mac_id == mac_id)
            .ok_or_else(|| ApiError::not_found("摄像头不存在"))
    }

    pub async fn stop_live(&self, account_id: &str, mac_id: &str) -> Result<bool, ApiError> {
        self.resolve_camera_exists(account_id, mac_id).await?;
        let key = CameraKey::new(account_id, mac_id);
        let gateway_stopped = if let Some(gateway) = self.gateway_instance() {
            gateway
                .stop_camera(&key)
                .await
                .map_err(gateway_error_to_api)?
                .0
        } else {
            false
        };
        let hub = self.inner.hubs.lock().await.remove(&key);
        let hub_stopped = if let Some(hub) = hub {
            hub.stop().await;
            true
        } else {
            false
        };
        Ok(gateway_stopped || hub_stopped)
    }

    pub async fn stream_share_path(
        &self,
        account_id: &str,
        mac_id: &str,
    ) -> Result<String, ApiError> {
        validate_identifier("账号 id", account_id)
            .map_err(|error| ApiError::bad_request(error.to_string()))?;
        validate_identifier("摄像头 id", mac_id)
            .map_err(|error| ApiError::bad_request(error.to_string()))?;
        self.resolve_camera_exists(account_id, mac_id).await?;
        let config = self.config().await;
        Ok(format!(
            "/stream/{}/{}.ts?token={}",
            account_id,
            mac_id,
            config.auth.media_token.expose()
        ))
    }

    pub async fn gateway_status(
        &self,
        account_id: &str,
        mac_id: &str,
    ) -> Result<GatewayStatus, ApiError> {
        self.resolve_camera_exists(account_id, mac_id).await?;
        let key = CameraKey::new(account_id, mac_id);
        Ok(self.gateway_status_for_key(&key).await)
    }

    pub async fn gateway_start(
        &self,
        account_id: &str,
        mac_id: &str,
    ) -> Result<GatewayStatus, ApiError> {
        if self.is_shutting_down() {
            return Err(ApiError::service_unavailable("服务正在关闭"));
        }
        let (enabled, instance, startup_error) = self.gateway_runtime();
        let Some(gateway) = instance else {
            if enabled {
                return Err(ApiError::service_unavailable(startup_error.unwrap_or_else(
                    || "转码网关未启动，请检查 FFmpeg 与端口配置".to_owned(),
                )));
            }
            return Err(ApiError::conflict("转码网关未在配置中启用"));
        };
        let hub = self.hub_for_camera(account_id, mac_id).await?;
        let key = CameraKey::new(account_id, mac_id);
        gateway
            .start_camera(key, hub)
            .await
            .map_err(gateway_error_to_api)
    }

    pub async fn gateway_stop(
        &self,
        account_id: &str,
        mac_id: &str,
    ) -> Result<(bool, GatewayStatus), ApiError> {
        self.resolve_camera_exists(account_id, mac_id).await?;
        let key = CameraKey::new(account_id, mac_id);
        let (enabled, instance, startup_error) = self.gateway_runtime();
        match instance {
            Some(gateway) => gateway
                .stop_camera(&key)
                .await
                .map_err(gateway_error_to_api),
            None => Ok((
                false,
                Self::gateway_without_instance_status(enabled, startup_error),
            )),
        }
    }

    pub async fn gateway_share(
        &self,
        account_id: &str,
        mac_id: &str,
    ) -> Result<(String, String, GatewayStatus), ApiError> {
        if self.is_shutting_down() {
            return Err(ApiError::service_unavailable("服务正在关闭"));
        }
        let (enabled, instance, startup_error) = self.gateway_runtime();
        let Some(gateway) = instance else {
            if enabled {
                return Err(ApiError::service_unavailable(startup_error.unwrap_or_else(
                    || "转码网关未启动，请检查 FFmpeg 与端口配置".to_owned(),
                )));
            }
            return Err(ApiError::conflict("转码网关未在配置中启用"));
        };
        self.resolve_camera_exists(account_id, mac_id).await?;
        let key = CameraKey::new(account_id, mac_id);
        let status = gateway.status(&key).await;
        let (rtmp_url, rtsp_url) = gateway.share_urls(&key);
        Ok((rtmp_url, rtsp_url, status))
    }

    pub async fn relay_status(
        &self,
        account_id: &str,
        mac_id: &str,
    ) -> Result<Option<RelayStatus>, ApiError> {
        self.resolve_camera_exists(account_id, mac_id).await?;
        let key = CameraKey::new(account_id, mac_id);
        Ok(self
            .inner
            .hubs
            .lock()
            .await
            .get(&key)
            .map(|hub| hub.status()))
    }

    pub async fn ptz_controller(
        &self,
        account_id: &str,
        mac_id: &str,
        require_online: bool,
    ) -> Result<(Arc<CameraRuntime>, Arc<CameraPtz>), ApiError> {
        let camera = self
            .resolve_operable_camera(account_id, mac_id, require_online)
            .await?;
        let key = CameraKey::new(account_id, mac_id);
        let controller = self.inner.ptz.for_camera(&key).await;
        Ok((camera, controller))
    }

    pub async fn ptz_start(
        &self,
        account_id: &str,
        mac_id: &str,
        direction: PtzDirection,
        speed: u8,
        duration_ms: u64,
    ) -> Result<PtzActionResult, ApiError> {
        if self.is_shutting_down() {
            return Err(ApiError::service_unavailable("服务正在关闭"));
        }
        let (camera, controller) = self.ptz_controller(account_id, mac_id, true).await?;
        controller
            .start(camera, direction, speed, duration_ms)
            .await
            .map_err(ApiError::bad_gateway)
    }

    pub async fn ptz_stop(
        &self,
        account_id: &str,
        mac_id: &str,
        fallback_direction: Option<PtzDirection>,
        fallback_speed: u8,
    ) -> Result<Option<PtzActionResult>, ApiError> {
        let camera = self
            .resolve_operable_camera(account_id, mac_id, true)
            .await?;
        let key = CameraKey::new(account_id, mac_id);
        let controller = self.inner.ptz.for_camera(&key).await;
        controller
            .stop(Some(camera), fallback_direction, fallback_speed)
            .await
            .map_err(ApiError::bad_gateway)
    }

    pub async fn shutdown(&self) {
        self.begin_shutdown();
        if let Some(gateway) = self.gateway_instance() {
            gateway.shutdown().await;
        }
        self.inner.ptz.shutdown_all().await;
        let hubs = {
            let mut map = self.inner.hubs.lock().await;
            map.drain().map(|(_, hub)| hub).collect::<Vec<_>>()
        };
        join_all(hubs.iter().map(|hub| hub.stop())).await;
        self.clear_sessions().await;
    }

    async fn stop_account_resources(&self, account_id: &str) {
        if let Some(gateway) = self.gateway_instance()
            && let Err(error) = gateway.stop_account(account_id).await
        {
            tracing::warn!(error = %error, "Failed to stop gateway streams for account");
        }
        self.inner.ptz.stop_account(account_id).await;
        let hubs = {
            let mut map = self.inner.hubs.lock().await;
            let keys = map
                .keys()
                .filter(|key| key.account_id == account_id)
                .cloned()
                .collect::<Vec<_>>();
            keys.into_iter()
                .filter_map(|key| map.remove(&key))
                .collect::<Vec<_>>()
        };
        join_all(hubs.iter().map(|hub| hub.stop())).await;
    }

    async fn stop_camera_resources(&self, key: &CameraKey) {
        if let Some(gateway) = self.gateway_instance()
            && let Err(error) = gateway.stop_camera(key).await
        {
            tracing::warn!(error = %error, "Failed to stop gateway stream for camera");
        }
        let hub = self.inner.hubs.lock().await.remove(key);
        if let Some(hub) = hub {
            hub.stop().await;
        }
        let controller = self.inner.ptz.for_camera(key).await;
        controller.shutdown().await;
    }

    async fn resolve_camera_exists(
        &self,
        account_id: &str,
        mac_id: &str,
    ) -> Result<Arc<CameraRuntime>, ApiError> {
        let config = self.config().await;
        if config.account(account_id).is_none() {
            return Err(ApiError::not_found("账号不存在"));
        }
        let runtime = self
            .inner
            .accounts
            .read()
            .await
            .get(account_id)
            .cloned()
            .ok_or_else(|| ApiError::not_found("账号不存在"))?;
        runtime
            .camera(mac_id)
            .await
            .ok_or_else(|| ApiError::bad_request("摄像头不可播放或尚未刷新"))
    }

    async fn resolve_operable_camera(
        &self,
        account_id: &str,
        mac_id: &str,
        require_ptz: bool,
    ) -> Result<Arc<CameraRuntime>, ApiError> {
        validate_identifier("账号 id", account_id)
            .map_err(|error| ApiError::bad_request(error.to_string()))?;
        validate_identifier("摄像头 id", mac_id)
            .map_err(|error| ApiError::bad_request(error.to_string()))?;
        let config = self.config().await;
        let account = config
            .account(account_id)
            .ok_or_else(|| ApiError::not_found("账号不存在"))?;
        if !account.enabled {
            return Err(ApiError::forbidden("账号已停用"));
        }
        if config
            .camera_override(account_id, mac_id)
            .is_some_and(|camera| !camera.enabled)
        {
            return Err(ApiError::forbidden("摄像头已停用"));
        }
        let camera = self.resolve_camera_exists(account_id, mac_id).await?;
        let meta = camera.meta_snapshot();
        if !meta.supported {
            return Err(ApiError::bad_request("当前设备不支持 V2 取流"));
        }
        if !meta.online {
            return Err(ApiError::bad_request("摄像头当前不在线"));
        }
        if require_ptz && !meta.ptz_support {
            return Err(ApiError::bad_request("该摄像头不支持云台控制"));
        }
        Ok(camera)
    }

    async fn account_view(&self, account_id: &str) -> Option<AccountView> {
        self.accounts()
            .await
            .into_iter()
            .find(|account| account.id == account_id)
    }

    fn spawn_refresh(&self, account_id: &str) {
        let state = self.clone();
        let account = account_id.to_owned();
        tokio::spawn(async move {
            if let Err(error) = state.refresh_account_internal(&account).await {
                tracing::warn!(
                    account = %account,
                    message = %error.message,
                    "Background account refresh failed"
                );
            }
        });
    }
}

pub struct ConfigErrorWrapper(String);

impl ConfigErrorWrapper {
    fn new(message: String) -> Self {
        Self(message)
    }
}

impl std::fmt::Debug for ConfigErrorWrapper {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Configuration error")
    }
}

impl std::fmt::Display for ConfigErrorWrapper {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for ConfigErrorWrapper {}

pub async fn check_account_auth_direct(
    account: &AccountConfig,
    upstream: &UpstreamConfig,
    http: &reqwest::Client,
) -> Result<usize, UpstreamError> {
    list_devices(account, http, upstream)
        .await
        .map(|devices| devices.len())
}

fn prune_sessions(sessions: &mut HashMap<String, SessionRecord>) {
    let now = now_unix_seconds();
    sessions.retain(|_, record| record.expires_at > now);
}

fn now_unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn generate_account_id() -> String {
    let sequence = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let random = crate::config::generate_secret(3).expose().to_owned();
    format!("acct_{sequence}_{random}")
}

fn normalize_label(value: &str) -> Result<String, ApiError> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 80 {
        return Err(ApiError::bad_request("账号名称不能为空且不得超过 80 字符"));
    }
    Ok(trimmed.to_owned())
}

fn normalize_header_secret(field: &str, value: &str, max_len: usize) -> Result<String, ApiError> {
    let secret = SecretString::new(value.trim());
    validate_header_secret(field, &secret, max_len)
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    Ok(secret.expose().to_owned())
}

fn validate_cookie(value: &str) -> Result<(), ApiError> {
    if value.trim().len() > 16_384 || value.contains(['\r', '\n']) {
        return Err(ApiError::bad_request("Cookie 过长或包含换行符"));
    }
    Ok(())
}

fn store_error_to_api(error: StoreError) -> ApiError {
    tracing::error!(error = %error, "Failed to persist configuration");
    ApiError::internal()
}

fn gateway_error_to_api(error: GatewayError) -> ApiError {
    match error {
        GatewayError::Conflict(message) => ApiError::conflict(message),
        GatewayError::Unavailable(message) => ApiError::service_unavailable(message),
        GatewayError::Internal(message) => {
            tracing::error!(error = %message, "Gateway operation failed");
            ApiError::internal()
        }
    }
}

fn mask_phone(phone: &str) -> String {
    let characters = phone.chars().collect::<Vec<_>>();
    if characters.len() <= 7 {
        return if characters.is_empty() {
            String::new()
        } else {
            format!("{}***", characters[0])
        };
    }
    format!(
        "{}****{}",
        characters[..3].iter().collect::<String>(),
        characters[characters.len() - 4..]
            .iter()
            .collect::<String>()
    )
}

fn timestamp_iso(seconds: i64) -> Option<String> {
    (seconds > 0)
        .then(|| chrono::DateTime::from_timestamp(seconds, 0))
        .flatten()
        .map(|value| value.to_rfc3339())
}

pub fn relay_error_to_api(error: RelayError) -> ApiError {
    match error {
        RelayError::Timeout => ApiError::bad_gateway(UpstreamError::Timeout),
        RelayError::Failed(message) => ApiError::new(
            axum::http::StatusCode::BAD_GATEWAY,
            "upstream_error",
            message,
        ),
        RelayError::Stopped => ApiError::new(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "relay_stopped",
            "中继已停止，请重新打开直播",
        ),
    }
}

pub fn validate_ptz_direction(value: &str) -> Result<PtzDirection, ApiError> {
    PtzDirection::parse(value)
        .ok_or_else(|| ApiError::bad_request("direction 必须是 up/down/left/right 或 1/2/3/4"))
}
