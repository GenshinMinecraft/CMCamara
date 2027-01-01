use crate::auth::constant_time_equal;
use crate::config::GatewayConfig;
use crate::relay::{CameraKey, RelayHub};
use crate::secret::SecretString;
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use rtflow::auth::{AccessRole, AuthDecision, AuthRequest, Authenticator};
use rtflow::rtmp::RtmpServer;
use rtflow::rtmp::session::{PublishAuthenticator, RtmpSessionConfig};
use rtflow::rtsp::Method;
use rtflow::{MediaDescription, MountConfig, MountRegistry, RtspServer, ServerConfig};
use serde::Serialize;
use std::collections::HashMap;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufWriter};
use tokio::process::{ChildStdin, Command};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

const RTMP_APP: &str = "cmcamara";
const STDERR_LIMIT: usize = 8 * 1024;
const AUDIO_TRACK_ID: u8 = 1;
const AUDIO_SAMPLE_RATE: u32 = 48_000;
const AUDIO_CHANNELS: u8 = 2;
const AUDIO_BITRATE: &str = "64k";

#[derive(Debug, Clone, thiserror::Error)]
pub enum GatewayError {
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    Internal(String),
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayStatus {
    pub available: bool,
    pub enabled: bool,
    pub running: bool,
    pub phase: String,
    pub rtmp_ready: bool,
    pub rtsp_ready: bool,
    pub clients: usize,
    pub last_error: Option<String>,
}

impl GatewayStatus {
    pub fn unavailable(enabled: bool) -> Self {
        Self {
            available: false,
            enabled,
            running: false,
            phase: "stopped".to_owned(),
            rtmp_ready: false,
            rtsp_ready: false,
            clients: 0,
            last_error: None,
        }
    }
}

#[derive(Clone)]
struct StreamState {
    phase: StreamPhase,
    last_error: Option<String>,
}

#[derive(Clone)]
enum StreamPhase {
    Starting,
    Running,
    Stopped,
    Failed(String),
}

impl StreamPhase {
    fn is_active(&self) -> bool {
        matches!(self, Self::Starting | Self::Running)
    }
}

struct StreamEntry {
    slug: String,
    path: String,
    state: Arc<StdMutex<StreamState>>,
    control: Mutex<StreamControl>,
}

#[derive(Default)]
struct StreamControl {
    cancel: Option<CancellationToken>,
    task: Option<JoinHandle<()>>,
}

type ActivePublishes = Arc<StdMutex<HashMap<String, u64>>>;

pub struct Gateway {
    config: GatewayConfig,
    media_token: SecretString,
    mounts: Arc<MountRegistry>,
    active_publishes: ActivePublishes,
    next_publish_id: AtomicU64,
    entries: Mutex<HashMap<CameraKey, Arc<StreamEntry>>>,
    internal_rtmp_addr: SocketAddr,
    rtmp_cancels: Vec<CancellationToken>,
    rtmp_tasks: Mutex<Vec<JoinHandle<()>>>,
    rtsp: Mutex<Option<RtspServer>>,
    server_error: StdMutex<Option<String>>,
    shutdown_token: CancellationToken,
    shutting_down: AtomicBool,
}

struct PlaybackRtmpAuthenticator {
    media_token: SecretString,
}

impl fmt::Debug for PlaybackRtmpAuthenticator {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PlaybackRtmpAuthenticator")
            .field("media_token", &"<redacted>")
            .finish()
    }
}

impl PublishAuthenticator for PlaybackRtmpAuthenticator {
    fn authorize_publish(&self, _app: &str, _stream_name: &str) -> bool {
        false
    }

    fn authorize_play(&self, app: &str, stream_name: &str) -> bool {
        if app != RTMP_APP {
            return false;
        }
        let Some((slug, query)) = stream_name.split_once("?") else {
            return false;
        };
        if slug.is_empty() || slug.contains('/') {
            return false;
        }
        query_token(query, "token")
            .is_some_and(|candidate| constant_time_equal(candidate, self.media_token.expose()))
    }
}

struct PublishRtmpAuthenticator {
    active_publishes: ActivePublishes,
}

impl fmt::Debug for PublishRtmpAuthenticator {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PublishRtmpAuthenticator")
            .field("active_publishes", &"<redacted>")
            .finish()
    }
}

impl PublishAuthenticator for PublishRtmpAuthenticator {
    fn authorize_publish(&self, _app: &str, _stream_name: &str) -> bool {
        false
    }

    fn authorize_publish_peer(
        &self,
        app: &str,
        stream_name: &str,
        peer: Option<SocketAddr>,
    ) -> bool {
        let Some(peer) = peer else {
            return false;
        };
        if app != RTMP_APP
            || !peer.ip().is_loopback()
            || stream_name.is_empty()
            || stream_name.contains(['/', '?'])
        {
            return false;
        }
        self.active_publishes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(stream_name)
    }

    fn authorize_play(&self, _app: &str, _stream_name: &str) -> bool {
        false
    }

    fn authorize_play_peer(
        &self,
        _app: &str,
        _stream_name: &str,
        _peer: Option<SocketAddr>,
    ) -> bool {
        false
    }
}

struct RtspAuthenticator {
    media_token: SecretString,
}

impl Authenticator for RtspAuthenticator {
    fn authorize<'a>(&'a self, request: AuthRequest<'a>) -> BoxFuture<'a, AuthDecision> {
        Box::pin(async move {
            let (path_only, query) = request.path.split_once('?').unwrap_or((request.path, ""));
            if !matches!(request.role, AccessRole::Read)
                || !path_only.starts_with("/cmcamara/")
                || path_only.len() <= "/cmcamara/".len()
            {
                return AuthDecision::Deny;
            }
            if matches!(request.method, Method::Options) {
                return AuthDecision::Allow;
            }
            let candidate = query_token(query, "token")
                .or_else(|| bearer_token(request.authorization))
                .or(request.token);
            if candidate.is_some_and(|value| constant_time_equal(value, self.media_token.expose()))
            {
                AuthDecision::Allow
            } else {
                AuthDecision::Challenge {
                    realm: "CMCamara".to_owned(),
                }
            }
        })
    }
}

impl Gateway {
    pub async fn start(
        config: GatewayConfig,
        media_token: SecretString,
    ) -> Result<Arc<Self>, GatewayError> {
        ensure_ffmpeg(&config.ffmpeg).await?;
        let bind_ip: IpAddr = config
            .bind
            .parse()
            .map_err(|_| GatewayError::Internal("gateway.bind 必须是有效的 IP 地址".to_owned()))?;
        let rtmp_addr = SocketAddr::new(bind_ip, config.rtmp_port);
        let rtsp_addr = SocketAddr::new(bind_ip, config.rtsp_port);
        let mounts = Arc::new(MountRegistry::new((config.max_streams * 2).max(16)));
        let active_publishes: ActivePublishes = Arc::new(StdMutex::new(HashMap::new()));

        let mut rtsp_config = ServerConfig::new(rtsp_addr);
        rtsp_config.authenticator = Arc::new(RtspAuthenticator {
            media_token: media_token.clone(),
        });
        rtsp_config.dynamic_publishers = false;
        let rtsp = RtspServer::bind_with(rtsp_config, mounts.clone())
            .await
            .map_err(|error| GatewayError::Unavailable(format!("无法启动 RTSP 服务：{error}")))?;

        let mut rtmp_config = rtflow::rtmp::RtmpConfig {
            bind_addr: rtmp_addr,
            ..Default::default()
        };
        rtmp_config.session = RtmpSessionConfig {
            authenticator: Some(Arc::new(PlaybackRtmpAuthenticator {
                media_token: media_token.clone(),
            })),
            ..Default::default()
        };
        let rtmp = RtmpServer::with_config(rtmp_config, mounts.clone())
            .await
            .map_err(|error| GatewayError::Unavailable(format!("无法启动 RTMP 服务：{error}")))?;

        let mut internal_rtmp_config = rtflow::rtmp::RtmpConfig {
            bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            ..Default::default()
        };
        internal_rtmp_config.session = RtmpSessionConfig {
            authenticator: Some(Arc::new(PublishRtmpAuthenticator {
                active_publishes: active_publishes.clone(),
            })),
            ..Default::default()
        };
        let internal_rtmp = RtmpServer::with_config(internal_rtmp_config, mounts.clone())
            .await
            .map_err(|error| {
                GatewayError::Unavailable(format!("无法启动内部 RTMP 发布服务：{error}"))
            })?;
        let internal_rtmp_addr = internal_rtmp.local_addr().map_err(|error| {
            GatewayError::Unavailable(format!("无法获取内部 RTMP 发布地址：{error}"))
        })?;
        let rtmp_cancels = vec![
            rtmp.cancellation_token(),
            internal_rtmp.cancellation_token(),
        ];
        let gateway = Arc::new(Self {
            config,
            media_token,
            mounts,
            active_publishes,
            next_publish_id: AtomicU64::new(1),
            entries: Mutex::new(HashMap::new()),
            internal_rtmp_addr,
            rtmp_cancels,
            rtmp_tasks: Mutex::new(Vec::new()),
            rtsp: Mutex::new(Some(rtsp)),
            server_error: StdMutex::new(None),
            shutdown_token: CancellationToken::new(),
            shutting_down: AtomicBool::new(false),
        });
        let mut rtmp_tasks = Vec::new();
        for (label, server) in [("外部", rtmp), ("内部", internal_rtmp)] {
            let task_gateway = Arc::downgrade(&gateway);
            rtmp_tasks.push(tokio::spawn(async move {
                if let Err(error) = server.run().await {
                    warn!(server = label, error = %error, "RTMP server stopped unexpectedly");
                    if let Some(gateway) = task_gateway.upgrade() {
                        gateway
                            .handle_server_failure(format!("{label} RTMP 服务异常退出"))
                            .await;
                    }
                }
            }));
        }
        *gateway.rtmp_tasks.lock().await = rtmp_tasks;
        info!(
            rtmp = %rtmp_addr,
            rtmp_internal = %internal_rtmp_addr,
            rtsp = %rtsp_addr,
            "RTMP/RTSP gateway listening"
        );
        Ok(gateway)
    }

    pub fn begin_shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        self.shutdown_token.cancel();
        for cancel in &self.rtmp_cancels {
            cancel.cancel();
        }
    }

    async fn handle_server_failure(&self, message: String) {
        if self.shutting_down.load(Ordering::SeqCst) {
            return;
        }
        {
            let mut error = self
                .server_error
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if error.is_none() {
                *error = Some(message);
            }
        }
        self.begin_shutdown();
        let entries = {
            let mut map = self.entries.lock().await;
            map.drain().map(|(_, entry)| entry).collect::<Vec<_>>()
        };
        for entry in entries {
            stop_entry(&entry).await;
        }
        if let Some(rtsp) = self.rtsp.lock().await.take()
            && let Err(error) = rtsp.shutdown().await
        {
            warn!(error = %error, "RTSP server shutdown error after RTMP failure");
        }
    }

    pub async fn shutdown(&self) {
        self.begin_shutdown();
        let entries = {
            let mut map = self.entries.lock().await;
            map.drain().map(|(_, entry)| entry).collect::<Vec<_>>()
        };
        for entry in entries {
            stop_entry(&entry).await;
        }
        let rtmp_tasks = {
            let mut tasks = self.rtmp_tasks.lock().await;
            std::mem::take(&mut *tasks)
        };
        for task in rtmp_tasks {
            let _ = task.await;
        }
        if let Some(rtsp) = self.rtsp.lock().await.take()
            && let Err(error) = rtsp.shutdown().await
        {
            warn!(error = %error, "RTSP server shutdown error");
        }
    }

    pub async fn start_camera(
        self: &Arc<Self>,
        key: CameraKey,
        hub: Arc<RelayHub>,
    ) -> Result<GatewayStatus, GatewayError> {
        self.ensure_operational()?;
        let mut entries = self.entries.lock().await;
        self.ensure_operational()?;
        if let Some(entry) = entries.get(&key)
            && entry
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .phase
                .is_active()
        {
            return Ok(self.status_entry(Some(entry)));
        }

        let active_count = entries
            .values()
            .filter(|entry| {
                entry
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .phase
                    .is_active()
            })
            .count();
        if active_count >= self.config.max_streams {
            return Err(GatewayError::Conflict(format!(
                "同时转码的摄像头数量已达到上限 {}",
                self.config.max_streams
            )));
        }

        let slug = camera_slug(&key);
        let path = format!("/cmcamara/{slug}");
        let entry = if let Some(existing) = entries.get(&key).cloned() {
            existing
        } else {
            let entry = Arc::new(StreamEntry {
                slug: slug.clone(),
                path: path.clone(),
                state: Arc::new(StdMutex::new(StreamState {
                    phase: StreamPhase::Stopped,
                    last_error: None,
                })),
                control: Mutex::new(StreamControl::default()),
            });
            entries.insert(key.clone(), Arc::clone(&entry));
            entry
        };

        stop_entry(&entry).await;
        self.mounts.unregister(&path);
        let mount = self
            .mounts
            .register(
                Arc::from(path.as_str()),
                MountConfig::Local {
                    description: MediaDescription::new(slug.as_str(), Vec::new()),
                },
            )
            .map_err(|error| GatewayError::Internal(format!("无法创建转码挂载点：{error}")))?;
        if let Some(config) =
            rtflow::media::bitstream::aac_audio_specific_config(AUDIO_SAMPLE_RATE, AUDIO_CHANNELS)
        {
            mount
                .mount()
                .announce_fmtp
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(
                    AUDIO_TRACK_ID,
                    Arc::from(rtflow::media::bitstream::aac_fmtp(&config)),
                );
        }

        let generation = self.next_publish_id.fetch_add(1, Ordering::Relaxed);
        self.active_publishes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(slug.clone(), generation);
        let publish_url = format!("rtmp://{}/cmcamara/{}", self.internal_rtmp_addr, slug);
        let cancel = self.shutdown_token.child_token();
        {
            let mut state = entry
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.phase = StreamPhase::Starting;
            state.last_error = None;
        }
        let task_entry = Arc::clone(&entry);
        let task_config = self.config.clone();
        let task_mounts = self.mounts.clone();
        let task_publishes = self.active_publishes.clone();
        let task_media_token = self.media_token.clone();
        let task_cancel = cancel.clone();
        let task = tokio::spawn(async move {
            run_stream(
                task_entry,
                hub,
                task_config,
                publish_url,
                generation,
                task_media_token,
                task_mounts,
                task_publishes,
                task_cancel,
            )
            .await;
        });
        let mut control = entry.control.lock().await;
        control.cancel = Some(cancel);
        control.task = Some(task);
        drop(control);
        Ok(self.status_entry(Some(&entry)))
    }

    pub async fn stop_camera(
        &self,
        key: &CameraKey,
    ) -> Result<(bool, GatewayStatus), GatewayError> {
        let mut entries = self.entries.lock().await;
        let Some(entry) = entries.remove(key) else {
            return Ok((false, self.stopped_status()));
        };
        stop_entry(&entry).await;
        Ok((true, self.stopped_status()))
    }

    pub async fn stop_account(&self, account_id: &str) -> Result<(), GatewayError> {
        let mut entries = self.entries.lock().await;
        let keys = entries
            .keys()
            .filter(|key| key.account_id == account_id)
            .cloned()
            .collect::<Vec<_>>();
        for key in keys {
            if let Some(entry) = entries.remove(&key) {
                stop_entry(&entry).await;
            }
        }
        Ok(())
    }

    pub async fn status(&self, key: &CameraKey) -> GatewayStatus {
        let entries = self.entries.lock().await;
        self.status_entry(entries.get(key))
    }

    pub fn share_urls(&self, key: &CameraKey) -> (String, String) {
        let slug = camera_slug(key);
        let host = format_advertise_host(&self.config.advertise_host);
        let token = self.media_token.expose();
        (
            format!(
                "rtmp://{host}:{}/cmcamara/{slug}?token={token}",
                self.config.rtmp_port
            ),
            format!(
                "rtsp://{host}:{}/cmcamara/{slug}?token={token}",
                self.config.rtsp_port
            ),
        )
    }

    fn status_entry(&self, entry: Option<&Arc<StreamEntry>>) -> GatewayStatus {
        if let Some(error) = self.server_failure() {
            return self.failed_status(error);
        }
        let Some(entry) = entry else {
            return self.stopped_status();
        };
        let state = entry
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let mount = self.mounts.get_handle(&entry.path);
        let has_tracks = mount
            .as_ref()
            .is_some_and(|handle| !handle.description().tracks.is_empty());
        let mount_snapshot = mount.as_ref().map(|handle| handle.snapshot());
        let ready = state.phase.is_active()
            && has_tracks
            && mount_snapshot.as_ref().is_some_and(|snapshot| {
                snapshot.stats.accepted_frames > 0 || snapshot.startup_cache_frames > 0
            });
        let clients = mount_snapshot
            .as_ref()
            .map(|snapshot| snapshot.subscriber_count.max(snapshot.broadcast_receivers))
            .unwrap_or(0);
        let (running, phase, last_error) = match state.phase {
            StreamPhase::Starting if ready => (true, "running".to_owned(), None),
            StreamPhase::Starting => (true, "starting".to_owned(), state.last_error),
            StreamPhase::Running if ready => (true, "running".to_owned(), None),
            StreamPhase::Running => (true, "starting".to_owned(), state.last_error),
            StreamPhase::Stopped => (false, "stopped".to_owned(), None),
            StreamPhase::Failed(error) => (false, "failed".to_owned(), Some(error)),
        };
        GatewayStatus {
            available: true,
            enabled: true,
            running,
            phase,
            rtmp_ready: ready,
            rtsp_ready: ready,
            clients,
            last_error,
        }
    }

    fn stopped_status(&self) -> GatewayStatus {
        if let Some(error) = self.server_failure() {
            return self.failed_status(error);
        }
        GatewayStatus {
            available: true,
            enabled: true,
            running: false,
            phase: "stopped".to_owned(),
            rtmp_ready: false,
            rtsp_ready: false,
            clients: 0,
            last_error: None,
        }
    }

    fn ensure_operational(&self) -> Result<(), GatewayError> {
        if let Some(error) = self.server_failure() {
            return Err(GatewayError::Unavailable(error));
        }
        if self.shutting_down.load(Ordering::SeqCst) || self.shutdown_token.is_cancelled() {
            return Err(GatewayError::Unavailable("转码网关正在关闭".to_owned()));
        }
        Ok(())
    }

    fn server_failure(&self) -> Option<String> {
        self.server_error
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn failed_status(&self, error: String) -> GatewayStatus {
        GatewayStatus {
            available: false,
            enabled: true,
            running: false,
            phase: "failed".to_owned(),
            rtmp_ready: false,
            rtsp_ready: false,
            clients: 0,
            last_error: Some(error),
        }
    }
}

async fn ensure_ffmpeg(executable: &str) -> Result<(), GatewayError> {
    let mut child = Command::new(executable)
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| {
            GatewayError::Unavailable(format!("无法启动 FFmpeg（{executable}）：{error}"))
        })?;
    match tokio::time::timeout(Duration::from_secs(8), child.wait()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => Err(GatewayError::Unavailable(format!(
            "FFmpeg 自检失败（退出码 {}）",
            status.code().unwrap_or(-1)
        ))),
        Ok(Err(error)) => Err(GatewayError::Unavailable(format!(
            "FFmpeg 自检失败：{error}"
        ))),
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            Err(GatewayError::Unavailable("FFmpeg 自检超时".to_owned()))
        }
    }
}

async fn stop_entry(entry: &Arc<StreamEntry>) {
    let (cancel, task) = {
        let mut control = entry.control.lock().await;
        (control.cancel.take(), control.task.take())
    };
    {
        let mut state = entry
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.phase.is_active() {
            state.phase = StreamPhase::Stopped;
            state.last_error = None;
        }
    }
    if let Some(cancel) = cancel {
        cancel.cancel();
    }
    if let Some(task) = task {
        let _ = task.await;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StreamProfile {
    /// 原样复制源视频与音频（不重编码，输出码率与源流一致）。
    Copy,
    /// 视频仍直接复制源流，只把不兼容 FLV 的音频（如 G.711）转成 AAC。
    CopyVideoAacAudio,
    /// 视频编码本身不兼容 FLV（如 HEVC）时的兜底转码。
    Transcode,
}

fn ffmpeg_args(profile: StreamProfile, publish_url: &str) -> Vec<String> {
    let mut args: Vec<String> = [
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-f",
        "mpegts",
        "-i",
        "pipe:0",
        "-map",
        "0:v:0",
        "-map",
        "0:a:0?",
    ]
    .map(str::to_owned)
    .to_vec();
    match profile {
        StreamProfile::Copy => args.extend(["-c", "copy"].map(str::to_owned)),
        StreamProfile::CopyVideoAacAudio => {
            args.extend(["-c:v", "copy"].map(str::to_owned));
            append_aac_audio_args(&mut args);
        }
        StreamProfile::Transcode => {
            args.extend(
                [
                    "-c:v",
                    "libx264",
                    "-preset",
                    "ultrafast",
                    "-tune",
                    "zerolatency",
                    "-pix_fmt",
                    "yuv420p",
                    "-force_key_frames",
                    "expr:gte(t,n_forced*2)",
                    "-sc_threshold",
                    "0",
                    "-crf",
                    "28",
                ]
                .map(str::to_owned),
            );
            append_aac_audio_args(&mut args);
        }
    }
    args.extend(["-f", "flv", publish_url].map(str::to_owned));
    args
}

fn append_aac_audio_args(args: &mut Vec<String>) {
    args.extend([
        "-c:a".to_owned(),
        "aac".to_owned(),
        "-profile:a".to_owned(),
        "aac_low".to_owned(),
        "-b:a".to_owned(),
        AUDIO_BITRATE.to_owned(),
        "-ar".to_owned(),
        AUDIO_SAMPLE_RATE.to_string(),
        "-ac".to_owned(),
        AUDIO_CHANNELS.to_string(),
    ]);
}

fn published_frames(mounts: &MountRegistry, path: &str) -> u64 {
    mounts
        .get_handle(path)
        .map(|handle| handle.snapshot().stats.accepted_frames)
        .unwrap_or(0)
}

/// Runs one FFmpeg attempt; returns `(exited_successfully, error_message)`.
async fn run_ffmpeg_attempt<S>(
    profile: StreamProfile,
    config: &GatewayConfig,
    publish_url: &str,
    stream: S,
    media_token: &SecretString,
    cancel: &CancellationToken,
) -> (bool, String)
where
    S: futures_util::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send + 'static,
{
    let mut command = Command::new(&config.ffmpeg);
    command
        .args(ffmpeg_args(profile, publish_url))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return (
                false,
                redact(&format!("无法启动 FFmpeg：{error}"), &[media_token], 500),
            );
        }
    };
    let stdin = child.stdin.take().expect("piped FFmpeg stdin");
    let stderr = child.stderr.take().expect("piped FFmpeg stderr");
    let stderr_task = tokio::spawn(capture_stderr(stderr));

    let feed_cancel = CancellationToken::new();
    let mut feed = tokio::spawn(feed_stream(stream, stdin, feed_cancel.clone()));
    let mut feed_outcome = None;
    let mut exit_success = false;
    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                feed_cancel.cancel();
                feed.abort();
                let _ = feed.await;
                let _ = child.kill().await;
                let _ = child.wait().await;
                break;
            }
            result = &mut feed => {
                feed_outcome = Some(result);
                match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
                    Ok(Ok(status)) => exit_success = status.success(),
                    _ => {
                        let _ = child.kill().await;
                        let _ = child.wait().await;
                    }
                }
                break;
            }
            _ = tokio::time::sleep(Duration::from_millis(50)) => {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        exit_success = status.success();
                        feed_cancel.cancel();
                        feed.abort();
                        let _ = feed.await;
                        break;
                    }
                    Ok(None) => {}
                    Err(error) => {
                        feed_outcome = Some(Ok(Err(format!("等待 FFmpeg 失败：{error}"))));
                        feed_cancel.cancel();
                        feed.abort();
                        let _ = feed.await;
                        let _ = child.kill().await;
                        let _ = child.wait().await;
                        break;
                    }
                }
            }
        }
    }
    let raw_stderr = stderr_task.await.unwrap_or_default();
    let detail = redact(&raw_stderr, &[media_token], 500);
    let feed_error = match feed_outcome {
        Some(Ok(Ok(()))) => Some("上游直播流已结束".to_owned()),
        Some(Ok(Err(message))) => Some(message),
        Some(Err(error)) => Some(format!("FFmpeg 输入任务异常：{error}")),
        None => None,
    };
    let message = if !detail.is_empty() {
        detail
    } else if let Some(error) = feed_error {
        error
    } else {
        "FFmpeg 进程已退出".to_owned()
    };
    (exit_success, message)
}

#[allow(clippy::too_many_arguments)]
async fn run_stream(
    entry: Arc<StreamEntry>,
    hub: Arc<RelayHub>,
    config: GatewayConfig,
    publish_url: String,
    generation: u64,
    media_token: SecretString,
    mounts: Arc<MountRegistry>,
    active_publishes: ActivePublishes,
    cancel: CancellationToken,
) {
    const PROFILES: [StreamProfile; 3] = [
        StreamProfile::Copy,
        StreamProfile::CopyVideoAacAudio,
        StreamProfile::Transcode,
    ];
    let mut last_error: Option<String> = None;
    for (index, profile) in PROFILES.into_iter().enumerate() {
        if cancel.is_cancelled() {
            finish_stream(&entry, &mounts, &active_publishes, generation, None);
            return;
        }
        let stream = tokio::select! {
            _ = cancel.cancelled() => {
                finish_stream(&entry, &mounts, &active_publishes, generation, None);
                return;
            }
            result = Arc::clone(&hub).subscribe() => match result {
                Ok(stream) => stream,
                Err(error) => {
                    let message = redact(&error.to_string(), &[&media_token], 500);
                    finish_stream(
                        &entry,
                        &mounts,
                        &active_publishes,
                        generation,
                        Some(message),
                    );
                    return;
                }
            },
        };
        if cancel.is_cancelled() {
            drop(stream);
            finish_stream(&entry, &mounts, &active_publishes, generation, None);
            return;
        }

        let frames_before = published_frames(&mounts, &entry.path);
        {
            let mut state = entry
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.phase = StreamPhase::Running;
            state.last_error = None;
        }
        let (exited_ok, message) = run_ffmpeg_attempt(
            profile,
            &config,
            &publish_url,
            stream,
            &media_token,
            &cancel,
        )
        .await;
        if cancel.is_cancelled() {
            finish_stream(&entry, &mounts, &active_publishes, generation, None);
            return;
        }
        let produced = published_frames(&mounts, &entry.path) > frames_before;
        let has_next = index + 1 < PROFILES.len();
        if !exited_ok && !produced && has_next {
            tracing::debug!(
                ?profile,
                error = %message,
                "gateway ffmpeg profile failed before publishing; trying fallback"
            );
            last_error = Some(message);
            // Give the internal RTMP server a moment to release the previous publisher.
            tokio::time::sleep(Duration::from_millis(400)).await;
            continue;
        }
        let error = if exited_ok && produced {
            None
        } else {
            Some(message)
        };
        finish_stream(&entry, &mounts, &active_publishes, generation, error);
        return;
    }
    finish_stream(
        &entry,
        &mounts,
        &active_publishes,
        generation,
        last_error.or_else(|| Some("FFmpeg 进程已退出".to_owned())),
    );
}

async fn feed_stream<S>(
    stream: S,
    stdin: ChildStdin,
    cancel: CancellationToken,
) -> Result<(), String>
where
    S: futures_util::Stream<Item = Result<bytes::Bytes, std::io::Error>>,
{
    let mut stream = Box::pin(stream);
    let mut writer = BufWriter::with_capacity(16 * 1024, stdin);
    let mut flush = tokio::time::interval(Duration::from_millis(40));
    flush.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                drop(writer);
                return Ok(());
            }
            _ = flush.tick() => {
                if let Err(error) = writer.flush().await {
                    return Err(format!("写入 FFmpeg 失败：{error}"));
                }
            }
            item = stream.next() => {
                match item {
                    Some(Ok(bytes)) => {
                        if let Err(error) = writer.write_all(&bytes).await {
                            return Err(format!("写入 FFmpeg 失败：{error}"));
                        }
                    }
                    Some(Err(error)) => return Err(format!("读取中继流失败：{error}")),
                    None => return Ok(()),
                }
            }
        }
    }
}

async fn capture_stderr(mut stderr: tokio::process::ChildStderr) -> String {
    let mut captured = Vec::new();
    let mut buffer = [0_u8; 1024];
    loop {
        match stderr.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                let remaining = STDERR_LIMIT.saturating_sub(captured.len());
                if remaining > 0 {
                    captured.extend_from_slice(&buffer[..read.min(remaining)]);
                }
            }
        }
    }
    String::from_utf8_lossy(&captured).trim().to_owned()
}

fn finish_stream(
    entry: &StreamEntry,
    mounts: &MountRegistry,
    active_publishes: &ActivePublishes,
    generation: u64,
    error: Option<String>,
) {
    mounts.unregister(&entry.path);
    let mut active = active_publishes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if active.get(&entry.slug) == Some(&generation) {
        active.remove(&entry.slug);
    }
    drop(active);
    let mut state = entry
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(error) = error {
        state.phase = StreamPhase::Failed(error.clone());
        state.last_error = Some(error);
    } else if state.phase.is_active() {
        state.phase = StreamPhase::Stopped;
        state.last_error = None;
    }
}

fn camera_slug(key: &CameraKey) -> String {
    format!("{}_{}_{}", key.account_id.len(), key.account_id, key.mac_id)
}

fn format_advertise_host(host: &str) -> String {
    let trimmed = host.trim();
    let unbracketed = trimmed
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(trimmed);
    if unbracketed.parse::<Ipv6Addr>().is_ok() {
        format!("[{unbracketed}]")
    } else {
        unbracketed.to_owned()
    }
}

fn query_token<'a>(value: &'a str, name: &str) -> Option<&'a str> {
    value.split('&').find_map(|pair| {
        let (key, token) = pair.split_once('=')?;
        (key == name).then_some(token)
    })
}

fn bearer_token(header: Option<&str>) -> Option<&str> {
    let (scheme, token) = header?.trim().split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then_some(token.trim())
}

fn redact(text: &str, secrets: &[&SecretString], limit: usize) -> String {
    let mut output = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" | ");
    for secret in secrets {
        if !secret.is_empty() {
            output = output.replace(secret.expose(), "<redacted>");
        }
    }
    while output.chars().count() > limit {
        output.pop();
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_and_url_encoding_are_stable() {
        let key = CameraKey::new("home", "4650682000165196");
        assert_eq!(camera_slug(&key), "4_home_4650682000165196");
        assert_eq!(format_advertise_host("[::1]"), "[::1]");
        assert_eq!(format_advertise_host("::1"), "[::1]");
        assert_eq!(format_advertise_host("camera.example"), "camera.example");
    }

    #[test]
    fn copy_profile_streams_source_without_reencoding() {
        let args = ffmpeg_args(StreamProfile::Copy, "rtmp://internal/cmcamara/demo");
        let joined = args.join(" ");
        assert!(
            joined.contains("-c copy"),
            "copy profile must use stream copy: {joined}"
        );
        assert!(
            !joined.contains("libx264"),
            "copy profile must not re-encode: {joined}"
        );
        assert!(
            !joined.contains("aac"),
            "copy profile by default copies audio too: {joined}"
        );
        assert!(joined.ends_with("-f flv rtmp://internal/cmcamara/demo"));

        let fallback = ffmpeg_args(
            StreamProfile::CopyVideoAacAudio,
            "rtmp://internal/cmcamara/demo",
        )
        .join(" ");
        assert!(fallback.contains("-c:v copy"));
        assert!(fallback.contains("-c:a aac"));

        let transcode =
            ffmpeg_args(StreamProfile::Transcode, "rtmp://internal/cmcamara/demo").join(" ");
        assert!(transcode.contains("-c:v libx264"));
        assert!(
            !transcode.contains("-b:v"),
            "no fixed target bitrate that inflates low-bitrate sources"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shutdown_releases_gateway_ports() {
        if ensure_ffmpeg("ffmpeg").await.is_err() {
            return;
        }
        fn free_port() -> u16 {
            std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port()
        }
        let rtmp_port = free_port();
        let rtsp_port = loop {
            let candidate = free_port();
            if candidate != rtmp_port {
                break candidate;
            }
        };
        let config = GatewayConfig {
            enabled: true,
            bind: "127.0.0.1".to_owned(),
            advertise_host: "127.0.0.1".to_owned(),
            rtmp_port,
            rtsp_port,
            ffmpeg: "ffmpeg".to_owned(),
            max_streams: 1,
        };
        let gateway = Gateway::start(config, SecretString::new("media-token".to_owned()))
            .await
            .unwrap();
        gateway.shutdown().await;
        for (protocol, port) in [("RTMP", rtmp_port), ("RTSP", rtsp_port)] {
            assert!(
                tokio::net::TcpStream::connect(("127.0.0.1", port))
                    .await
                    .is_err(),
                "{protocol} port {port} still accepts connections"
            );
        }
    }
}
