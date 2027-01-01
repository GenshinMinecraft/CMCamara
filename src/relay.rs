use crate::config::UpstreamConfig;
use crate::error::UpstreamError;
use crate::ts::{EmittedPackets, TsChunker, TsSequence};
use crate::upstream::{CameraRuntime, now_unix_seconds};
use bytes::Bytes;
use futures_util::Stream;
use futures_util::StreamExt;
use serde::Serialize;
use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, broadcast, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use url::Url;

const RECENT_PACKET_LIMIT: usize = 20_000;
const RECENT_BYTE_LIMIT: usize = 8 * 1024 * 1024;
const BROADCAST_CAPACITY: usize = 4096;
const RECONNECT_DELAY: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
pub struct CameraKey {
    pub account_id: String,
    pub mac_id: String,
}

impl CameraKey {
    pub fn new(account_id: impl Into<String>, mac_id: impl Into<String>) -> Self {
        Self {
            account_id: account_id.into(),
            mac_id: mac_id.into(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RelayPhase {
    Idle,
    Connecting,
    Ready,
    Failed(String),
}

impl RelayPhase {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Idle => "idle",
            Self::Connecting => "connecting",
            Self::Ready => "ready",
            Self::Failed(_) => "failed",
        }
    }
}

#[derive(Clone)]
struct SeqFrame {
    sequence: u64,
    data: Bytes,
}

#[derive(Clone)]
enum HubFrame {
    Packet(SeqFrame),
    End,
}

struct SequenceState {
    ready: bool,
    next_sequence: u64,
    recent: VecDeque<SeqFrame>,
    recent_bytes: usize,
}

#[derive(Clone, Debug, Default)]
struct RelayStats {
    upstream_connected: bool,
    bytes_from_upstream: u64,
    last_chunk_at: Option<i64>,
    last_error: Option<String>,
    last_keepalive_at: Option<i64>,
    last_keepalive_error: Option<String>,
}

#[derive(Default)]
struct RunState {
    cancel: Option<CancellationToken>,
    task: Option<JoinHandle<()>>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayStatus {
    pub account_id: String,
    pub mac_id: String,
    pub phase: String,
    pub upstream_connected: bool,
    pub keyframe_aligned: bool,
    pub clients: usize,
    pub video_codec: String,
    pub bytes_from_upstream: u64,
    pub last_chunk_at: Option<String>,
    pub last_error: Option<String>,
    pub last_keepalive_at: Option<String>,
    pub last_keepalive_error: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum RelayError {
    #[error("等待上游直播画面超时")]
    Timeout,
    #[error("{0}")]
    Failed(String),
    #[error("中继已停止")]
    Stopped,
}

enum PumpOutcome {
    EndedAfterReady,
    EndedBeforeReady,
    Cancelled,
}

pub struct RelayHub {
    key: CameraKey,
    camera: Arc<CameraRuntime>,
    upstream: UpstreamConfig,
    sequence: StdMutex<SequenceState>,
    frames: broadcast::Sender<HubFrame>,
    phase: watch::Sender<RelayPhase>,
    run: Mutex<RunState>,
    clients: AtomicUsize,
    stats: StdMutex<RelayStats>,
}

impl RelayHub {
    pub fn new(camera: Arc<CameraRuntime>, upstream: UpstreamConfig) -> Self {
        let (frames, _) = broadcast::channel(BROADCAST_CAPACITY);
        let (phase, _) = watch::channel(RelayPhase::Idle);
        let key = CameraKey::new(camera.account_id.clone(), camera.mac_id().to_owned());
        Self {
            key,
            camera,
            upstream,
            sequence: StdMutex::new(SequenceState {
                ready: false,
                next_sequence: 1,
                recent: VecDeque::new(),
                recent_bytes: 0,
            }),
            frames,
            phase,
            run: Mutex::new(RunState::default()),
            clients: AtomicUsize::new(0),
            stats: StdMutex::new(RelayStats::default()),
        }
    }

    pub fn key(&self) -> &CameraKey {
        &self.key
    }

    pub fn uses_camera(&self, camera: &Arc<CameraRuntime>) -> bool {
        Arc::ptr_eq(&self.camera, camera)
    }

    pub async fn ensure_started(self: &Arc<Self>) {
        let mut run = self.run.lock().await;
        let alive = run
            .task
            .as_ref()
            .map(|task| !task.is_finished())
            .unwrap_or(false);
        if alive {
            return;
        }
        let cancel = CancellationToken::new();
        self.set_phase(RelayPhase::Connecting);
        let task_cancel = cancel.clone();
        let hub = Arc::clone(self);
        let task = tokio::spawn(async move {
            hub.run_loop(task_cancel).await;
        });
        run.cancel = Some(cancel);
        run.task = Some(task);
    }

    pub async fn prewarm(self: &Arc<Self>) {
        self.ensure_started().await;
        self.schedule_idle_if_unused();
    }

    fn schedule_idle_if_unused(self: &Arc<Self>) {
        if self.clients.load(Ordering::SeqCst) != 0 {
            return;
        }
        let hub = Arc::clone(self);
        let delay = Duration::from_secs(self.upstream.idle_timeout_seconds);
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            hub.stop_if_idle().await;
        });
    }

    async fn stop_if_idle(self: &Arc<Self>) {
        let mut run = self.run.lock().await;
        if self.clients.load(Ordering::SeqCst) != 0 {
            return;
        }
        self.stop_run_locked(&mut run).await;
    }

    pub async fn stop(&self) {
        let mut run = self.run.lock().await;
        self.stop_run_locked(&mut run).await;
        let _ = self.frames.send(HubFrame::End);
    }

    async fn stop_run_locked(&self, run: &mut RunState) {
        if let Some(cancel) = run.cancel.take() {
            cancel.cancel();
        }
        if let Some(task) = run.task.take() {
            task.abort();
            let _ = task.await;
        }
        self.mark_disconnected();
        self.set_phase(RelayPhase::Idle);
    }

    pub async fn subscribe(
        self: Arc<Self>,
    ) -> Result<impl Stream<Item = Result<Bytes, io::Error>> + Send + 'static, RelayError> {
        self.clients.fetch_add(1, Ordering::SeqCst);
        let guard = ClientGuard {
            hub: Arc::clone(&self),
        };
        self.ensure_started().await;

        let wait_seconds = self.upstream.keyframe_timeout_seconds.saturating_mul(2) + 4;
        let deadline = Instant::now() + Duration::from_secs(wait_seconds);
        let mut phase_rx = self.phase.subscribe();
        let receiver = self.frames.subscribe();

        let (initial, last_sequence) = loop {
            match phase_rx.borrow_and_update().clone() {
                RelayPhase::Ready => {
                    let snapshot = {
                        let sequence = self.sequence.lock().expect("sequence lock poisoned");
                        if sequence.ready && !sequence.recent.is_empty() {
                            Some((
                                sequence
                                    .recent
                                    .iter()
                                    .map(|frame| frame.data.clone())
                                    .collect::<VecDeque<_>>(),
                                sequence
                                    .recent
                                    .back()
                                    .map(|frame| frame.sequence)
                                    .unwrap_or(0),
                            ))
                        } else {
                            None
                        }
                    };
                    if let Some(snapshot) = snapshot {
                        break snapshot;
                    }
                }
                RelayPhase::Failed(message) => {
                    return Err(RelayError::Failed(message));
                }
                RelayPhase::Idle if Instant::now() >= deadline => {
                    return Err(RelayError::Stopped);
                }
                RelayPhase::Connecting | RelayPhase::Idle => {}
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(RelayError::Timeout);
            }
            match tokio::time::timeout(remaining, phase_rx.changed()).await {
                Ok(Ok(())) => continue,
                Ok(Err(_)) => return Err(RelayError::Stopped),
                Err(_) => return Err(RelayError::Timeout),
            }
        };

        let state = (initial, receiver, last_sequence, Some(guard));
        let stream = futures_util::stream::unfold(state, |mut state| async move {
            loop {
                if let Some(data) = state.0.pop_front() {
                    return Some((Ok(data), state));
                }
                match state.1.recv().await {
                    Ok(HubFrame::Packet(frame)) => {
                        if frame.sequence <= state.2 {
                            continue;
                        }
                        state.2 = frame.sequence;
                        return Some((Ok(frame.data), state));
                    }
                    Ok(HubFrame::End) => return None,
                    Err(broadcast::error::RecvError::Closed) => return None,
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        return Some((
                            Err(io::Error::other("slow client lagged behind live stream")),
                            state,
                        ));
                    }
                }
            }
        });
        Ok(stream)
    }

    pub fn status(&self) -> RelayStatus {
        let phase = self.phase.borrow().clone();
        let sequence = self.sequence.lock().expect("sequence lock poisoned");
        let stats = self.stats.lock().expect("stats lock poisoned").clone();
        RelayStatus {
            account_id: self.key.account_id.clone(),
            mac_id: self.key.mac_id.clone(),
            phase: phase.as_str().to_owned(),
            upstream_connected: stats.upstream_connected,
            keyframe_aligned: sequence.ready,
            clients: self.clients.load(Ordering::SeqCst),
            video_codec: "hevc".to_owned(),
            bytes_from_upstream: stats.bytes_from_upstream,
            last_chunk_at: stats
                .last_chunk_at
                .and_then(|value| chrono::DateTime::from_timestamp(value, 0))
                .map(|value| value.to_rfc3339()),
            last_error: stats.last_error,
            last_keepalive_at: stats
                .last_keepalive_at
                .and_then(|value| chrono::DateTime::from_timestamp(value, 0))
                .map(|value| value.to_rfc3339()),
            last_keepalive_error: stats.last_keepalive_error,
        }
    }

    async fn run_loop(self: Arc<Self>, cancel: CancellationToken) {
        let keepalive_cancel = cancel.clone();
        let camera = Arc::clone(&self.camera);
        let hub = Arc::downgrade(&self);
        let interval = Duration::from_secs(self.upstream.keepalive_interval_seconds);
        let keepalive_task = tokio::spawn(async move {
            keepalive_loop(camera, hub, keepalive_cancel, interval).await;
        });

        while !cancel.is_cancelled() {
            self.set_phase(RelayPhase::Connecting);
            {
                let mut stats = self.stats.lock().expect("stats lock poisoned");
                stats.upstream_connected = false;
            }
            for attempt in 0..2 {
                if cancel.is_cancelled() {
                    break;
                }
                match self.connect_and_pump(attempt > 0, &cancel).await {
                    Ok(PumpOutcome::EndedAfterReady) => break,
                    Ok(PumpOutcome::EndedBeforeReady) => {
                        if attempt == 0 {
                            self.set_error("关键帧到达前上游直播连接中断");
                            continue;
                        }
                    }
                    Ok(PumpOutcome::Cancelled) => break,
                    Err(error) => {
                        self.set_error(error.public_message());
                        self.set_phase(RelayPhase::Failed(error.public_message()));
                        if attempt == 0 {
                            continue;
                        }
                    }
                }
            }
            self.mark_disconnected();
            if cancel.is_cancelled() {
                break;
            }
            let hub = Arc::downgrade(&self);
            tokio::spawn(async move {
                if let Some(hub) = hub.upgrade() {
                    hub.schedule_idle_if_unused();
                }
            });
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep(RECONNECT_DELAY) => {}
            }
        }

        keepalive_task.abort();
        let _ = keepalive_task.await;
        self.mark_disconnected();
        self.set_phase(RelayPhase::Idle);
    }

    async fn connect_and_pump(
        &self,
        force_new_url: bool,
        cancel: &CancellationToken,
    ) -> Result<PumpOutcome, UpstreamError> {
        let stream_url = tokio::select! {
            _ = cancel.cancelled() => return Ok(PumpOutcome::Cancelled),
            result = self.camera.stream_url_secret(force_new_url) => result?,
        };
        let url = Url::parse(stream_url.expose()).map_err(|_| UpstreamError::InvalidStreamUrl)?;
        let headers = self.camera.media_request_headers().await?;
        let request = self.camera.http_client().get(url).headers(headers);
        let response = tokio::select! {
            _ = cancel.cancelled() => return Ok(PumpOutcome::Cancelled),
            result = request.send() => result.map_err(classify_reqwest_error)?,
        };
        if !response.status().is_success() {
            return Err(UpstreamError::Http(response.status().as_u16()));
        }
        {
            let mut stats = self.stats.lock().expect("stats lock poisoned");
            stats.upstream_connected = true;
        }
        tracing::info!(
            account = %self.key.account_id,
            camera = %self.key.mac_id,
            status = response.status().as_u16(),
            "Upstream media connection established"
        );

        let mut bytes_stream = response.bytes_stream();
        let keyframe_timeout = Duration::from_secs(self.upstream.keyframe_timeout_seconds);
        let deadline = tokio::time::Instant::now() + keyframe_timeout;
        let mut chunker = TsChunker::new();
        let mut sequence = TsSequence::new();
        let mut connection_ready = false;

        loop {
            let next = if connection_ready {
                tokio::select! {
                    _ = cancel.cancelled() => return Ok(PumpOutcome::Cancelled),
                    next = bytes_stream.next() => next,
                }
            } else {
                tokio::select! {
                    _ = cancel.cancelled() => return Ok(PumpOutcome::Cancelled),
                    result = tokio::time::timeout_at(deadline, bytes_stream.next()) => {
                        match result {
                            Ok(next) => next,
                            Err(_) => return Err(UpstreamError::Timeout),
                        }
                    }
                }
            };

            let Some(chunk) = next else {
                let emission = sequence.flush_on_end();
                self.apply_emission(emission, &mut connection_ready);
                return Ok(if connection_ready {
                    PumpOutcome::EndedAfterReady
                } else {
                    PumpOutcome::EndedBeforeReady
                });
            };
            let chunk = chunk.map_err(classify_reqwest_error)?;
            {
                let mut stats = self.stats.lock().expect("stats lock poisoned");
                stats.bytes_from_upstream =
                    stats.bytes_from_upstream.saturating_add(chunk.len() as u64);
                stats.last_chunk_at = Some(now_unix_seconds());
            }
            for packet in chunker.feed(&chunk) {
                let emission = sequence.push(packet);
                self.apply_emission(emission, &mut connection_ready);
            }
        }
    }

    fn apply_emission(&self, emission: EmittedPackets, connection_ready: &mut bool) {
        match emission {
            EmittedPackets::None => {}
            EmittedPackets::Append(packets) => {
                let mut sequence = self.sequence.lock().expect("sequence lock poisoned");
                if !sequence.ready {
                    return;
                }
                for packet in packets {
                    let frame = SeqFrame {
                        sequence: sequence.next_sequence,
                        data: packet,
                    };
                    sequence.next_sequence = sequence.next_sequence.saturating_add(1);
                    sequence.recent_bytes = sequence.recent_bytes.saturating_add(frame.data.len());
                    sequence.recent.push_back(frame.clone());
                    while (sequence.recent.len() > RECENT_PACKET_LIMIT
                        || sequence.recent_bytes > RECENT_BYTE_LIMIT)
                        && sequence.recent.len() > 1
                    {
                        if let Some(removed) = sequence.recent.pop_front() {
                            sequence.recent_bytes =
                                sequence.recent_bytes.saturating_sub(removed.data.len());
                        }
                    }
                    let _ = self.frames.send(HubFrame::Packet(frame));
                }
            }
            EmittedPackets::Reset(packets) => {
                *connection_ready = true;
                {
                    let mut sequence = self.sequence.lock().expect("sequence lock poisoned");
                    sequence.ready = true;
                    sequence.recent.clear();
                    sequence.recent_bytes = 0;
                    for packet in packets {
                        let frame = SeqFrame {
                            sequence: sequence.next_sequence,
                            data: packet,
                        };
                        sequence.next_sequence = sequence.next_sequence.saturating_add(1);
                        sequence.recent_bytes =
                            sequence.recent_bytes.saturating_add(frame.data.len());
                        sequence.recent.push_back(frame.clone());
                        let _ = self.frames.send(HubFrame::Packet(frame));
                    }
                    self.stats.lock().expect("stats lock poisoned").last_error = None;
                }
                self.set_phase(RelayPhase::Ready);
                tracing::info!(
                    account = %self.key.account_id,
                    camera = %self.key.mac_id,
                    "Upstream stream aligned to a video keyframe"
                );
            }
        }
    }

    fn mark_disconnected(&self) {
        if let Ok(mut sequence) = self.sequence.lock() {
            sequence.ready = false;
            sequence.recent.clear();
            sequence.recent_bytes = 0;
        }
        if let Ok(mut stats) = self.stats.lock() {
            stats.upstream_connected = false;
        }
    }

    fn set_error(&self, message: impl Into<String>) {
        self.stats.lock().expect("stats lock poisoned").last_error = Some(message.into());
    }

    fn set_phase(&self, phase: RelayPhase) {
        self.phase.send_replace(phase);
    }
}

struct ClientGuard {
    hub: Arc<RelayHub>,
}

impl Drop for ClientGuard {
    fn drop(&mut self) {
        if self.hub.clients.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.hub.schedule_idle_if_unused();
        }
    }
}

async fn keepalive_loop(
    camera: Arc<CameraRuntime>,
    hub: Weak<RelayHub>,
    cancel: CancellationToken,
    interval: Duration,
) {
    loop {
        let result = tokio::select! {
            _ = cancel.cancelled() => break,
            result = camera.keep_alive() => result,
        };
        if let Some(hub) = hub.upgrade() {
            let now = now_unix_seconds();
            let mut stats = hub.stats.lock().expect("stats lock poisoned");
            match result {
                Ok(()) => {
                    stats.last_keepalive_at = Some(now);
                    stats.last_keepalive_error = None;
                }
                Err(error) => {
                    stats.last_keepalive_error = Some(error.public_message());
                }
            }
        }
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = tokio::time::sleep(interval) => {}
        }
    }
}

fn classify_reqwest_error(error: reqwest::Error) -> UpstreamError {
    if error.is_timeout() {
        UpstreamError::Timeout
    } else {
        UpstreamError::Network
    }
}
