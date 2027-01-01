use crate::secret::SecretString;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::RwLock;
use url::Url;

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(1);

pub const DEFAULT_BIND: &str = "127.0.0.1:18082";
pub const DEFAULT_WEB_BASE: &str = "https://video.komect.com";
pub const DEFAULT_REFERER: &str = "https://video.komect.com/";
pub const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36";
pub const DEFAULT_GATEWAY_BIND: &str = "127.0.0.1";
pub const DEFAULT_GATEWAY_ADVERTISE_HOST: &str = "127.0.0.1";
pub const DEFAULT_GATEWAY_FFMPEG: &str = "ffmpeg";

fn default_version() -> u32 {
    1
}

fn default_bind() -> String {
    DEFAULT_BIND.to_owned()
}

fn default_session_ttl_minutes() -> u64 {
    720
}

fn default_web_base() -> String {
    DEFAULT_WEB_BASE.to_owned()
}

fn default_referer() -> String {
    DEFAULT_REFERER.to_owned()
}

fn default_user_agent() -> String {
    DEFAULT_USER_AGENT.to_owned()
}

fn default_request_timeout_seconds() -> u64 {
    15
}

fn default_keepalive_interval_seconds() -> u64 {
    30
}

fn default_keyframe_timeout_seconds() -> u64 {
    9
}

fn default_idle_timeout_seconds() -> u64 {
    15
}

fn default_true() -> bool {
    true
}

fn default_gateway_bind() -> String {
    DEFAULT_GATEWAY_BIND.to_owned()
}

fn default_gateway_advertise_host() -> String {
    DEFAULT_GATEWAY_ADVERTISE_HOST.to_owned()
}

fn default_gateway_rtmp_port() -> u16 {
    1935
}

fn default_gateway_rtsp_port() -> u16 {
    8554
}

fn default_gateway_ffmpeg() -> String {
    DEFAULT_GATEWAY_FFMPEG.to_owned()
}

fn default_gateway_max_streams() -> usize {
    4
}

fn default_gateway_max_width() -> u32 {
    1920
}

fn default_gateway_fps() -> u32 {
    25
}

fn default_gateway_bitrate() -> u32 {
    2_500
}

fn default_gateway_preset() -> String {
    "veryfast".to_owned()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub server: ServerConfig,
    pub auth: AuthConfig,
    #[serde(default)]
    pub upstream: UpstreamConfig,
    #[serde(default)]
    pub gateway: GatewayConfig,
    #[serde(default)]
    pub accounts: Vec<AccountConfig>,
    #[serde(default)]
    pub cameras: Vec<CameraOverride>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    pub bind: String,
    pub allow_remote: bool,
    pub session_ttl_minutes: u64,
    pub secure_cookies: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: default_bind(),
            allow_remote: false,
            session_ttl_minutes: default_session_ttl_minutes(),
            secure_cookies: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuthConfig {
    pub password: SecretString,
    pub admin_token: SecretString,
    pub media_token: SecretString,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct UpstreamConfig {
    pub web_base: String,
    pub referer: String,
    pub user_agent: String,
    pub request_timeout_seconds: u64,
    pub keepalive_interval_seconds: u64,
    pub keyframe_timeout_seconds: u64,
    pub idle_timeout_seconds: u64,
}

impl Default for UpstreamConfig {
    fn default() -> Self {
        Self {
            web_base: default_web_base(),
            referer: default_referer(),
            user_agent: default_user_agent(),
            request_timeout_seconds: default_request_timeout_seconds(),
            keepalive_interval_seconds: default_keepalive_interval_seconds(),
            keyframe_timeout_seconds: default_keyframe_timeout_seconds(),
            idle_timeout_seconds: default_idle_timeout_seconds(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct GatewayConfig {
    pub enabled: bool,
    pub bind: String,
    pub advertise_host: String,
    pub rtmp_port: u16,
    pub rtsp_port: u16,
    pub ffmpeg: String,
    pub max_streams: usize,
    pub max_width: u32,
    pub fps: u32,
    pub video_bitrate_kbps: u32,
    pub preset: String,
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            bind: default_gateway_bind(),
            advertise_host: default_gateway_advertise_host(),
            rtmp_port: default_gateway_rtmp_port(),
            rtsp_port: default_gateway_rtsp_port(),
            ffmpeg: default_gateway_ffmpeg(),
            max_streams: default_gateway_max_streams(),
            max_width: default_gateway_max_width(),
            fps: default_gateway_fps(),
            video_bitrate_kbps: default_gateway_bitrate(),
            preset: default_gateway_preset(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AccountConfig {
    pub id: String,
    pub label: String,
    pub phone: SecretString,
    pub device_id: SecretString,
    pub token: SecretString,
    #[serde(default)]
    pub cookie: SecretString,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceMeta {
    pub mac_id: String,
    pub name: String,
    pub model: String,
    pub online: bool,
    pub ptz_support: bool,
    pub supported: bool,
    pub cloud_status: Option<serde_json::Value>,
    pub base_url_host: String,
    pub device_type: Option<i64>,
    pub access_type: Option<i64>,
}

pub struct DeviceRecord {
    pub meta: DeviceMeta,
    pub base_url: Option<String>,
    pub jwtoken: Option<SecretString>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CameraOverride {
    pub account_id: String,
    pub mac_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("无法读取配置文件：{0}")]
    Read(String),
    #[error("无法解析配置文件：{0}")]
    Parse(String),
    #[error("配置校验失败：{0}")]
    Validation(String),
    #[error("无法保护配置文件权限：{0}")]
    Permission(String),
    #[error("无法写入配置文件：{0}")]
    Write(String),
}

impl Config {
    pub fn validate(&self) -> Result<SocketAddr, ConfigError> {
        if self.version != 1 {
            return Err(ConfigError::Validation("version 必须为 1".to_owned()));
        }

        let bind: SocketAddr =
            self.server.bind.parse().map_err(|_| {
                ConfigError::Validation("server.bind 必须是有效的 IP:端口".to_owned())
            })?;
        if !bind.ip().is_loopback() && !self.server.allow_remote {
            return Err(ConfigError::Validation(
                "server.bind 不是回环地址；必须显式设置 server.allow_remote = true".to_owned(),
            ));
        }
        if !(1..=525_600).contains(&self.server.session_ttl_minutes) {
            return Err(ConfigError::Validation(
                "server.session_ttl_minutes 必须在 1..=525600 之间".to_owned(),
            ));
        }

        require_secret("auth.password", &self.auth.password)?;
        require_secret("auth.admin_token", &self.auth.admin_token)?;
        require_secret("auth.media_token", &self.auth.media_token)?;
        if self.auth.admin_token.expose() == self.auth.media_token.expose() {
            return Err(ConfigError::Validation(
                "auth.admin_token 与 auth.media_token 不能相同".to_owned(),
            ));
        }

        validate_upstream_url("upstream.web_base", &self.upstream.web_base)?;
        let referer = Url::parse(&self.upstream.referer)
            .map_err(|_| ConfigError::Validation("upstream.referer 不是有效 URL".to_owned()))?;
        if !matches!(referer.scheme(), "http" | "https") || referer.host_str().is_none() {
            return Err(ConfigError::Validation(
                "upstream.referer 必须是 http(s) URL".to_owned(),
            ));
        }
        if self.upstream.request_timeout_seconds == 0 {
            return Err(ConfigError::Validation(
                "upstream.request_timeout_seconds 必须大于 0".to_owned(),
            ));
        }
        if self.upstream.keepalive_interval_seconds == 0 {
            return Err(ConfigError::Validation(
                "upstream.keepalive_interval_seconds 必须大于 0".to_owned(),
            ));
        }
        if self.upstream.keyframe_timeout_seconds == 0 {
            return Err(ConfigError::Validation(
                "upstream.keyframe_timeout_seconds 必须大于 0".to_owned(),
            ));
        }
        if self.upstream.idle_timeout_seconds == 0 {
            return Err(ConfigError::Validation(
                "upstream.idle_timeout_seconds 必须大于 0".to_owned(),
            ));
        }

        self.validate_gateway(bind, &self.auth.media_token)?;

        let mut account_ids = HashSet::new();
        for account in &self.accounts {
            validate_identifier("accounts[].id", &account.id)?;
            if !account_ids.insert(account.id.as_str()) {
                return Err(ConfigError::Validation(format!(
                    "账号 id 重复：{}",
                    account.id
                )));
            }
            if account.label.trim().is_empty() || account.label.len() > 80 {
                return Err(ConfigError::Validation(format!(
                    "账号 {} 的 label 不能为空且不得超过 80 字符",
                    account.id
                )));
            }
            validate_phone(account.phone.expose())?;
            validate_header_secret("accounts[].device_id", &account.device_id, 256)?;
            validate_header_secret("accounts[].token", &account.token, 8_192)?;
            if account.cookie.expose().len() > 16_384
                || account.cookie.expose().contains(['\r', '\n'])
            {
                return Err(ConfigError::Validation(format!(
                    "账号 {} 的 cookie 过长或包含换行符",
                    account.id
                )));
            }
        }

        let mut cameras = HashSet::new();
        for camera in &self.cameras {
            if !account_ids.contains(camera.account_id.as_str()) {
                return Err(ConfigError::Validation(format!(
                    "cameras 引用了不存在的账号：{}",
                    camera.account_id
                )));
            }
            validate_identifier("cameras[].mac_id", &camera.mac_id)?;
            if let Some(name) = &camera.name
                && (name.trim().is_empty() || name.len() > 80)
            {
                return Err(ConfigError::Validation(
                    "摄像头名称不能为空且不得超过 80 字符".to_owned(),
                ));
            }
            if !cameras.insert((camera.account_id.as_str(), camera.mac_id.as_str())) {
                return Err(ConfigError::Validation(format!(
                    "摄像头覆盖项重复：{}/{}",
                    camera.account_id, camera.mac_id
                )));
            }
        }

        Ok(bind)
    }

    fn validate_gateway(
        &self,
        http_bind: SocketAddr,
        media_token: &SecretString,
    ) -> Result<(), ConfigError> {
        let configured = &self.gateway;
        if configured.bind != configured.bind.trim() {
            return Err(ConfigError::Validation(
                "gateway.bind 不能包含首尾空白".to_owned(),
            ));
        }
        let bind_ip: IpAddr = configured
            .bind
            .parse()
            .map_err(|_| ConfigError::Validation("gateway.bind 必须是有效的 IP 地址".to_owned()))?;
        if !bind_ip.is_loopback() && !self.server.allow_remote {
            return Err(ConfigError::Validation(
                "gateway.bind 不是回环地址；必须显式设置 server.allow_remote = true".to_owned(),
            ));
        }
        if configured.rtmp_port == 0 || configured.rtsp_port == 0 {
            return Err(ConfigError::Validation(
                "gateway.rtmp_port 和 gateway.rtsp_port 必须大于 0".to_owned(),
            ));
        }
        if configured.rtmp_port == configured.rtsp_port {
            return Err(ConfigError::Validation(
                "gateway.rtmp_port 与 gateway.rtsp_port 不能相同".to_owned(),
            ));
        }
        if configured.rtmp_port == http_bind.port() || configured.rtsp_port == http_bind.port() {
            return Err(ConfigError::Validation(
                "gateway RTMP/RTSP 端口不能与 server.bind 的 HTTP 端口相同".to_owned(),
            ));
        }
        let advertise = configured.advertise_host.trim();
        if advertise.is_empty()
            || advertise.len() > 255
            || advertise.chars().any(|character| {
                character.is_control()
                    || character.is_whitespace()
                    || matches!(character, '/' | '?' | '#' | '@')
            })
        {
            return Err(ConfigError::Validation(
                "gateway.advertise_host 不能为空且不得包含空白、控制字符或 URL 分隔符".to_owned(),
            ));
        }
        let valid_advertise_host = if let Some(bracketed) = advertise.strip_prefix('[') {
            let Some(inner) = bracketed.strip_suffix(']') else {
                return Err(ConfigError::Validation(
                    "gateway.advertise_host 的 IPv6 方括号格式无效".to_owned(),
                ));
            };
            inner
                .parse::<Ipv6Addr>()
                .is_ok_and(|ip| !ip.is_unspecified())
        } else if let Ok(ip) = advertise.parse::<Ipv6Addr>() {
            !ip.is_unspecified()
        } else if advertise.contains(['[', ']', ':']) {
            false
        } else if let Ok(ip) = advertise.parse::<Ipv4Addr>() {
            !ip.is_unspecified()
        } else {
            is_valid_advertise_hostname(advertise)
        };
        if !valid_advertise_host {
            return Err(ConfigError::Validation(
                "gateway.advertise_host 必须是有效的主机名、IPv4 或 IPv6 地址，且不能是未指定地址"
                    .to_owned(),
            ));
        }
        if configured.ffmpeg.trim().is_empty()
            || configured.ffmpeg != configured.ffmpeg.trim()
            || configured.ffmpeg.len() > 1_024
            || configured.ffmpeg.chars().any(char::is_control)
        {
            return Err(ConfigError::Validation(
                "gateway.ffmpeg 必须是非空的可执行文件名或路径，且不得超过 1024 字符".to_owned(),
            ));
        }
        if !(1..=32).contains(&configured.max_streams) {
            return Err(ConfigError::Validation(
                "gateway.max_streams 必须在 1..=32 之间".to_owned(),
            ));
        }
        if !(160..=3_840).contains(&configured.max_width) {
            return Err(ConfigError::Validation(
                "gateway.max_width 必须在 160..=3840 之间".to_owned(),
            ));
        }
        if !(1..=60).contains(&configured.fps) {
            return Err(ConfigError::Validation(
                "gateway.fps 必须在 1..=60 之间".to_owned(),
            ));
        }
        if !(100..=20_000).contains(&configured.video_bitrate_kbps) {
            return Err(ConfigError::Validation(
                "gateway.video_bitrate_kbps 必须在 100..=20000 之间".to_owned(),
            ));
        }
        if !matches!(
            configured.preset.as_str(),
            "ultrafast"
                | "superfast"
                | "veryfast"
                | "faster"
                | "fast"
                | "medium"
                | "slow"
                | "slower"
                | "veryslow"
                | "placebo"
        ) {
            return Err(ConfigError::Validation(
                "gateway.preset 不是有效的 x264 预设".to_owned(),
            ));
        }
        if configured.enabled
            && (media_token.expose().len() > 4_096
                || !media_token.expose().bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~')
                }))
        {
            return Err(ConfigError::Validation(
                "启用 gateway 时 auth.media_token 只能包含 URL 安全的 ASCII 字符（字母、数字及 - _ . ~）".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn account(&self, id: &str) -> Option<&AccountConfig> {
        self.accounts.iter().find(|account| account.id == id)
    }

    pub fn camera_override(&self, account_id: &str, mac_id: &str) -> Option<&CameraOverride> {
        self.cameras
            .iter()
            .find(|camera| camera.account_id == account_id && camera.mac_id == mac_id)
    }

    pub fn set_camera_override(&mut self, account_id: &str, mac_id: &str, value: CameraOverride) {
        self.cameras
            .retain(|camera| !(camera.account_id == account_id && camera.mac_id == mac_id));
        if value.name.is_some() || !value.enabled {
            self.cameras.push(value);
        }
    }

    pub fn remove_camera_override(&mut self, account_id: &str, mac_id: &str) {
        self.cameras
            .retain(|camera| !(camera.account_id == account_id && camera.mac_id == mac_id));
    }
}

pub fn validate_upstream_url(field: &str, value: &str) -> Result<(), ConfigError> {
    let parsed =
        Url::parse(value).map_err(|_| ConfigError::Validation(format!("{field} 不是有效 URL")))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| ConfigError::Validation(format!("{field} 缺少主机名")))?;
    match parsed.scheme() {
        "https" => Ok(()),
        "http" if is_loopback_host(host) => Ok(()),
        "http" => Err(ConfigError::Validation(format!(
            "{field} 必须使用 https；仅回环测试地址允许 http"
        ))),
        _ => Err(ConfigError::Validation(format!(
            "{field} 只允许 http(s) URL"
        ))),
    }
}

pub fn is_loopback_host(host: &str) -> bool {
    let normalized = host
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase();
    normalized == "localhost"
        || normalized == "::1"
        || normalized
            .parse::<IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false)
}

fn is_valid_advertise_hostname(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 || host.starts_with('.') || host.ends_with('.') {
        return false;
    }
    host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    })
}

pub fn validate_identifier(field: &str, value: &str) -> Result<(), ConfigError> {
    if value.is_empty()
        || value.len() > 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
        || value == "."
        || value == ".."
    {
        return Err(ConfigError::Validation(format!(
            "{field} 只能包含字母、数字、下划线、连字符和点，长度为 1..=64"
        )));
    }
    Ok(())
}

pub fn validate_phone(value: &str) -> Result<(), ConfigError> {
    if !(3..=64).contains(&value.len())
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'+' | b'-' | b'_'))
    {
        return Err(ConfigError::Validation(
            "账号 phone 格式不正确（长度 3..=64，仅数字及 + - _）".to_owned(),
        ));
    }
    Ok(())
}

pub fn validate_header_secret(
    field: &str,
    value: &SecretString,
    max_len: usize,
) -> Result<(), ConfigError> {
    let exposed = value.expose();
    if exposed.is_empty()
        || exposed.len() > max_len
        || exposed
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(ConfigError::Validation(format!(
            "{field} 不能为空、不能包含空白/控制字符且长度不得超过 {max_len}"
        )));
    }
    Ok(())
}

fn require_secret(field: &str, value: &SecretString) -> Result<(), ConfigError> {
    if value.is_empty() || value.expose().len() > 16_384 || value.expose().contains(['\r', '\n']) {
        return Err(ConfigError::Validation(format!(
            "{field} 不能为空、不能包含换行且长度不得超过 16384"
        )));
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("配置内容无效：{0}")]
    InvalidConfig(String),
    #[error("配置写入失败：{0}")]
    Io(String),
    #[error("配置目标无效")]
    InvalidTarget,
}

pub struct ConfigStore {
    path: PathBuf,
    current: RwLock<Config>,
}

impl fmt::Debug for ConfigStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ConfigStore")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl ConfigStore {
    pub async fn load(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let path = path.as_ref().to_path_buf();
        let text = tokio::fs::read_to_string(&path)
            .await
            .map_err(|error| ConfigError::Read(error.to_string()))?;
        let permission_path = path.clone();
        tokio::task::spawn_blocking(move || restrict_config_permissions(&permission_path))
            .await
            .map_err(|error| ConfigError::Permission(error.to_string()))?
            .map_err(ConfigError::Permission)?;
        let config: Config = toml::from_str(&text).map_err(|error| {
            let message = error.to_string();
            if message.contains("missing field") {
                ConfigError::Parse(message)
            } else {
                ConfigError::Parse("TOML 语法或字段类型不正确".to_owned())
            }
        })?;
        config.validate()?;
        Ok(Self {
            path,
            current: RwLock::new(config),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub async fn snapshot(&self) -> Config {
        self.current.read().await.clone()
    }

    pub async fn replace(&self, candidate: Config) -> Result<Config, StoreError> {
        candidate
            .validate()
            .map_err(|error| StoreError::InvalidConfig(error.to_string()))?;
        let serialized = toml::to_string_pretty(&candidate)
            .map_err(|error| StoreError::InvalidConfig(format!("无法序列化配置：{error}")))?;
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || replace_config_file(&path, &serialized))
            .await
            .map_err(|error| StoreError::Io(error.to_string()))??;
        *self.current.write().await = candidate.clone();
        Ok(candidate)
    }
}

pub fn create_config_file(path: &Path, serialized: &str) -> Result<(), StoreError> {
    let parent = path.parent().filter(|value| !value.as_os_str().is_empty());
    if let Some(parent) = parent {
        std::fs::create_dir_all(parent).map_err(|error| StoreError::Io(error.to_string()))?;
    }
    write_private_new_file(path, serialized)
}

pub fn replace_config_file(path: &Path, serialized: &str) -> Result<(), StoreError> {
    let parent = path.parent().filter(|value| !value.as_os_str().is_empty());
    if let Some(parent) = parent {
        std::fs::create_dir_all(parent).map_err(|error| StoreError::Io(error.to_string()))?;
    }
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(StoreError::InvalidTarget)?;
    let temporary = path.with_file_name(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    write_private_new_file(&temporary, serialized)?;
    std::fs::rename(&temporary, path).map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        StoreError::Io(error.to_string())
    })?;
    Ok(())
}

fn write_private_new_file(path: &Path, serialized: &str) -> Result<(), StoreError> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|error| StoreError::Io(error.to_string()))?;
    if let Err(error) = restrict_config_permissions(path) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(StoreError::Io(error));
    }
    if let Err(error) = file
        .write_all(serialized.as_bytes())
        .and_then(|_| file.sync_all())
    {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(StoreError::Io(error.to_string()));
    }
    Ok(())
}

pub fn restrict_config_permissions(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|error| error.to_string())
    }
    #[cfg(windows)]
    {
        let domain =
            std::env::var("USERDOMAIN").map_err(|_| "无法确定当前 Windows 用户域".to_owned())?;
        let username =
            std::env::var("USERNAME").map_err(|_| "无法确定当前 Windows 用户名".to_owned())?;
        let user_grant = format!("{domain}\\{username}:(F)");
        let output = std::process::Command::new("icacls.exe")
            .arg(path)
            .arg("/inheritance:r")
            .arg("/grant:r")
            .arg(user_grant)
            .arg("*S-1-5-18:(F)")
            .arg("*S-1-5-32-544:(F)")
            .output()
            .map_err(|error| format!("无法调用 icacls 设置配置权限：{error}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(format!(
                "无法限制配置权限（icacls exit {}）",
                output.status.code().unwrap_or(-1)
            ))
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Ok(())
    }
}

pub fn generate_secret(bytes: usize) -> SecretString {
    use rand::RngCore;
    let mut buffer = vec![0_u8; bytes];
    rand::thread_rng().fill_bytes(&mut buffer);
    let mut encoded = String::with_capacity(bytes * 2);
    for byte in buffer {
        use std::fmt::Write as _;
        let _ = write!(&mut encoded, "{byte:02x}");
    }
    SecretString::new(encoded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn sample_config() -> Config {
        Config {
            version: 1,
            server: ServerConfig::default(),
            auth: AuthConfig {
                password: SecretString::new("test-password"),
                admin_token: SecretString::new("admin-token"),
                media_token: SecretString::new("media-token"),
            },
            upstream: UpstreamConfig::default(),
            gateway: GatewayConfig::default(),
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
            cameras: vec![CameraOverride {
                account_id: "home".to_owned(),
                mac_id: "1001".to_owned(),
                name: Some("前门".to_owned()),
                enabled: true,
            }],
        }
    }

    #[test]
    fn validates_multiple_accounts_and_overrides() {
        let config = sample_config();
        let bind = config.validate().unwrap();
        assert_eq!(bind.port(), 18082);
        assert_eq!(config.accounts.len(), 2);
        assert_eq!(config.cameras.len(), 1);
    }

    #[test]
    fn minimal_config_applies_server_and_upstream_defaults() {
        let minimal = r#"
[auth]
password = "test-password"
admin_token = "admin-token"
media_token = "media-token"

[[accounts]]
id = "home"
label = "家里"
phone = "13800138000"
device_id = "device-home"
token = "token-home"
"#;
        let config: Config = toml::from_str(minimal).unwrap();
        config.validate().unwrap();

        assert_eq!(config.version, 1);
        assert_eq!(config.server.bind, DEFAULT_BIND);
        assert!(!config.server.allow_remote);
        assert_eq!(config.server.session_ttl_minutes, 720);
        assert!(!config.server.secure_cookies);
        assert_eq!(config.upstream.web_base, DEFAULT_WEB_BASE);
        assert_eq!(config.upstream.referer, DEFAULT_REFERER);
        assert_eq!(config.upstream.user_agent, DEFAULT_USER_AGENT);
        assert_eq!(config.upstream.request_timeout_seconds, 15);
        assert_eq!(config.upstream.keepalive_interval_seconds, 30);
        assert_eq!(config.upstream.keyframe_timeout_seconds, 9);
        assert_eq!(config.upstream.idle_timeout_seconds, 15);
        assert!(config.gateway.enabled);
        assert_eq!(config.gateway.bind, "127.0.0.1");
        assert_eq!(config.gateway.advertise_host, "127.0.0.1");
        assert_eq!(config.gateway.rtmp_port, 1935);
        assert_eq!(config.gateway.rtsp_port, 8554);
        assert_eq!(config.gateway.ffmpeg, "ffmpeg");
        assert_eq!(config.gateway.max_streams, 4);
        assert_eq!(config.gateway.max_width, 1920);
        assert_eq!(config.gateway.fps, 25);
        assert_eq!(config.gateway.video_bitrate_kbps, 2_500);
        assert_eq!(config.gateway.preset, "veryfast");
        assert!(config.accounts[0].enabled);
        assert!(config.accounts[0].cookie.is_empty());
        assert!(config.cameras.is_empty());

        let rendered = toml::to_string_pretty(&config).unwrap();
        assert!(rendered.contains("[server]"));
        assert!(rendered.contains("[upstream]"));
        assert!(rendered.contains("[gateway]"));
    }

    #[test]
    fn validates_gateway_bind_ports_limits_and_media_token() {
        let mut config = sample_config();
        config.gateway.bind = "0.0.0.0".to_owned();
        assert!(config.validate().is_err());
        config.server.allow_remote = true;
        assert!(config.validate().is_ok());

        config.server.allow_remote = false;
        config.gateway.bind = "127.0.0.1".to_owned();
        config.gateway.rtsp_port = config.gateway.rtmp_port;
        assert!(config.validate().is_err());
        config.gateway.rtsp_port = 8554;
        config.gateway.rtmp_port = 18082;
        assert!(config.validate().is_err());
        config.gateway.rtmp_port = 1935;

        config.gateway.max_streams = 0;
        assert!(config.validate().is_err());
        config.gateway.max_streams = 4;
        config.gateway.max_width = 80;
        assert!(config.validate().is_err());
        config.gateway.max_width = 1920;
        config.gateway.fps = 61;
        assert!(config.validate().is_err());
        config.gateway.fps = 25;
        config.gateway.video_bitrate_kbps = 50;
        assert!(config.validate().is_err());
        config.gateway.video_bitrate_kbps = 2_500;
        config.gateway.preset = "invalid".to_owned();
        assert!(config.validate().is_err());
        config.gateway.preset = "veryfast".to_owned();
        config.gateway.advertise_host = "0.0.0.0".to_owned();
        assert!(config.validate().is_err());
        config.gateway.advertise_host = "127.0.0.1".to_owned();

        for invalid in [
            "example.com:1935",
            "foo]bar",
            "[::1",
            "::1]",
            "[127.0.0.1]",
            "bad..host",
            "-bad.example",
            "bad-.example",
            "bad_host.example",
        ] {
            config.gateway.advertise_host = invalid.to_owned();
            assert!(
                config.validate().is_err(),
                "advertise_host {invalid:?} should be rejected"
            );
        }
        for valid in [
            "127.0.0.1",
            "[::1]",
            "::1",
            "camera.example",
            "my-host.local",
        ] {
            config.gateway.advertise_host = valid.to_owned();
            assert!(
                config.validate().is_ok(),
                "advertise_host {valid:?} should be accepted"
            );
        }
        config.gateway.advertise_host = "127.0.0.1".to_owned();

        config.auth.media_token = SecretString::new("unsafe token/?");
        assert!(config.validate().is_err());
        config.gateway.enabled = false;
        assert!(config.validate().is_ok());
        config.gateway.enabled = true;
        config.auth.media_token = SecretString::new("media-token");
        assert!(config.validate().is_ok());
    }

    #[test]
    fn rejects_duplicate_account_ids() {
        let mut config = sample_config();
        config.accounts[1].id = "home".to_owned();
        let error = config.validate().unwrap_err().to_string();
        assert!(error.contains("重复"));
    }

    #[test]
    fn rejects_exposed_non_loopback_bind() {
        let mut config = sample_config();
        config.server.bind = "0.0.0.0:18082".to_owned();
        assert!(config.validate().is_err());
        config.server.allow_remote = true;
        assert!(config.validate().is_ok());
    }

    #[test]
    fn http_upstream_is_only_allowed_for_loopback() {
        let mut config = sample_config();
        config.upstream.web_base = "http://127.0.0.1:9000".to_owned();
        assert!(config.validate().is_ok());
        config.upstream.web_base = "http://example.com".to_owned();
        assert!(config.validate().is_err());
    }

    #[tokio::test]
    async fn store_round_trip_keeps_all_accounts() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let config = sample_config();
        tokio::fs::write(&path, toml::to_string_pretty(&config).unwrap())
            .await
            .unwrap();
        let store = ConfigStore::load(&path).await.unwrap();
        assert_eq!(store.snapshot().await.accounts.len(), 2);
        let mut changed = store.snapshot().await;
        changed.accounts[0].label = "新名称".to_owned();
        store.replace(changed).await.unwrap();
        let reloaded = ConfigStore::load(&path).await.unwrap();
        assert_eq!(reloaded.snapshot().await.accounts[0].label, "新名称");
        assert_eq!(reloaded.snapshot().await.accounts[1].id, "office");
    }

    #[test]
    fn serialize_does_not_redact_secrets_on_disk() {
        let rendered = toml::to_string_pretty(&sample_config()).unwrap();
        assert!(rendered.contains("token-home"));
        assert!(rendered.contains("test-password"));
    }

    #[test]
    fn config_files_are_created_privately_and_replaced_atomically() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let first = toml::to_string_pretty(&sample_config()).unwrap();
        create_config_file(&path, &first).unwrap();
        assert!(create_config_file(&path, &first).is_err());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        let mut changed = sample_config();
        changed.accounts[0].label = "替换后".to_owned();
        replace_config_file(&path, &toml::to_string_pretty(&changed).unwrap()).unwrap();
        let loaded: Config = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(loaded.accounts[0].label, "替换后");
        let leftovers = std::fs::read_dir(directory.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(leftovers, 0);
    }
}
