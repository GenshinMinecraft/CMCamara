use crate::error::UpstreamError;
use crate::relay::CameraKey;
use crate::upstream::{CameraRuntime, PtzDirection, now_unix_seconds};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

pub const PTZ_MAX_HOLD_MS: u64 = 3_000;
pub const PTZ_RETRY_STOP_MS: u64 = 750;

static NEXT_MOVE_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PtzActionResult {
    pub account_id: String,
    pub mac_id: String,
    pub action: String,
    pub direction: String,
    pub direction_code: u8,
    pub speed: u8,
    pub max_hold_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped_at: Option<String>,
}

struct ActiveMove {
    id: u64,
    camera: Arc<CameraRuntime>,
    direction: PtzDirection,
    speed: u8,
    watchdog: Option<JoinHandle<()>>,
}

pub struct CameraPtz {
    key: CameraKey,
    active: Mutex<Option<ActiveMove>>,
    shutting_down: Arc<AtomicBool>,
}

impl CameraPtz {
    fn new(key: CameraKey, shutting_down: Arc<AtomicBool>) -> Self {
        Self {
            key,
            active: Mutex::new(None),
            shutting_down,
        }
    }

    pub async fn start(
        self: &Arc<Self>,
        camera: Arc<CameraRuntime>,
        direction: PtzDirection,
        speed: u8,
        duration_ms: u64,
    ) -> Result<PtzActionResult, UpstreamError> {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(UpstreamError::Business);
        }
        let mut guard = self.active.lock().await;
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(UpstreamError::Business);
        }
        if guard.is_some() {
            self.stop_locked(&mut guard, Some(Duration::from_millis(PTZ_RETRY_STOP_MS)))
                .await
                .map_err(|_| UpstreamError::Business)?;
            if self.shutting_down.load(Ordering::SeqCst) {
                return Err(UpstreamError::Business);
            }
        }

        let move_id = NEXT_MOVE_ID.fetch_add(1, Ordering::Relaxed);
        let watchdog = spawn_watchdog(
            Arc::downgrade(self),
            move_id,
            Duration::from_millis(duration_ms),
        );
        *guard = Some(ActiveMove {
            id: move_id,
            camera: Arc::clone(&camera),
            direction,
            speed,
            watchdog: Some(watchdog),
        });
        let start_result = tokio::time::timeout(
            Duration::from_millis(duration_ms),
            camera.ptz_control("start", direction, speed, 0),
        )
        .await;
        match start_result {
            Ok(Ok(())) => Ok(PtzActionResult {
                account_id: self.key.account_id.clone(),
                mac_id: self.key.mac_id.clone(),
                action: "start".to_owned(),
                direction: direction.name().to_owned(),
                direction_code: direction.code(),
                speed,
                max_hold_ms: duration_ms,
                stopped_at: None,
            }),
            Ok(Err(start_error)) => {
                let stop_result = self
                    .stop_locked(&mut guard, Some(Duration::from_millis(PTZ_RETRY_STOP_MS)))
                    .await;
                if stop_result.is_err() {
                    tracing::warn!(
                        account = %self.key.account_id,
                        camera = %self.key.mac_id,
                        "PTZ emergency stop failed; automatic retries remain armed"
                    );
                }
                Err(start_error)
            }
            Err(_) => {
                let stop_result = self
                    .stop_locked(&mut guard, Some(Duration::from_millis(PTZ_RETRY_STOP_MS)))
                    .await;
                if stop_result.is_err() {
                    tracing::warn!(
                        account = %self.key.account_id,
                        camera = %self.key.mac_id,
                        "PTZ start timed out and emergency stop failed; automatic retries remain armed"
                    );
                }
                Err(UpstreamError::Timeout)
            }
        }
    }

    pub async fn stop(
        self: &Arc<Self>,
        fallback_camera: Option<Arc<CameraRuntime>>,
        fallback_direction: Option<PtzDirection>,
        fallback_speed: u8,
    ) -> Result<Option<PtzActionResult>, UpstreamError> {
        let mut guard = self.active.lock().await;
        if guard.is_some() {
            return self
                .stop_locked(&mut guard, Some(Duration::from_millis(PTZ_RETRY_STOP_MS)))
                .await
                .map(Some);
        }
        let Some(camera) = fallback_camera else {
            return Ok(None);
        };
        let Some(direction) = fallback_direction else {
            return Ok(None);
        };
        camera
            .ptz_control("stop", direction, fallback_speed, 0)
            .await?;
        Ok(Some(PtzActionResult {
            account_id: self.key.account_id.clone(),
            mac_id: self.key.mac_id.clone(),
            action: "stop".to_owned(),
            direction: direction.name().to_owned(),
            direction_code: direction.code(),
            speed: fallback_speed,
            max_hold_ms: 0,
            stopped_at: Some(
                chrono::DateTime::from_timestamp(now_unix_seconds(), 0)
                    .map(|value| value.to_rfc3339())
                    .unwrap_or_default(),
            ),
        }))
    }

    pub async fn is_moving(&self) -> bool {
        self.active.lock().await.is_some()
    }

    async fn stop_locked(
        self: &Arc<Self>,
        guard: &mut Option<ActiveMove>,
        retry_delay: Option<Duration>,
    ) -> Result<PtzActionResult, UpstreamError> {
        let Some(active) = guard.as_ref() else {
            return Ok(PtzActionResult {
                account_id: self.key.account_id.clone(),
                mac_id: self.key.mac_id.clone(),
                action: "stop".to_owned(),
                direction: "up".to_owned(),
                direction_code: 1,
                speed: 5,
                max_hold_ms: 0,
                stopped_at: Some(chrono::Utc::now().to_rfc3339()),
            });
        };
        let camera = Arc::clone(&active.camera);
        let direction = active.direction;
        let speed = active.speed;
        match camera.ptz_control("stop", direction, speed, 0).await {
            Ok(()) => {
                if let Some(mut active) = guard.take()
                    && let Some(watchdog) = active.watchdog.take()
                {
                    watchdog.abort();
                }
                Ok(PtzActionResult {
                    account_id: self.key.account_id.clone(),
                    mac_id: self.key.mac_id.clone(),
                    action: "stop".to_owned(),
                    direction: direction.name().to_owned(),
                    direction_code: direction.code(),
                    speed,
                    max_hold_ms: 0,
                    stopped_at: Some(chrono::Utc::now().to_rfc3339()),
                })
            }
            Err(error) => {
                if let Some(active) = guard.as_mut() {
                    self.arm_watchdog_if_needed(active, retry_delay);
                }
                Err(error)
            }
        }
    }

    fn arm_watchdog_if_needed(
        self: &Arc<Self>,
        active: &mut ActiveMove,
        retry_delay: Option<Duration>,
    ) {
        let Some(delay) = retry_delay else {
            return;
        };
        if active
            .watchdog
            .as_ref()
            .is_some_and(|watchdog| !watchdog.is_finished())
        {
            return;
        }
        active.watchdog = Some(spawn_watchdog(Arc::downgrade(self), active.id, delay));
    }

    async fn watchdog_stop(self: Arc<Self>, move_id: u64) {
        let mut guard = self.active.lock().await;
        let Some(active) = guard.as_mut() else {
            return;
        };
        if active.id != move_id {
            return;
        }
        // This task owns the handle currently stored in the move. Dropping it
        // detaches without cancelling the upstream stop request that follows.
        active.watchdog.take();
        if self
            .stop_locked(&mut guard, Some(Duration::from_millis(PTZ_RETRY_STOP_MS)))
            .await
            .is_err()
        {
            tracing::warn!(
                account = %self.key.account_id,
                camera = %self.key.mac_id,
                "PTZ automatic stop failed; retrying"
            );
        }
    }

    pub async fn shutdown(self: &Arc<Self>) {
        for attempt in 0..3 {
            let result = {
                let mut guard = self.active.lock().await;
                if guard.is_none() {
                    return;
                }
                self.stop_locked(&mut guard, Some(Duration::from_millis(PTZ_RETRY_STOP_MS)))
                    .await
            };
            if result.is_ok() {
                return;
            }
            if attempt < 2 {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
        tracing::error!(
            account = %self.key.account_id,
            camera = %self.key.mac_id,
            "Unable to confirm PTZ stop during shutdown"
        );
    }
}

fn spawn_watchdog(
    camera: std::sync::Weak<CameraPtz>,
    move_id: u64,
    delay: Duration,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        tokio::time::sleep(delay).await;
        if let Some(camera) = camera.upgrade() {
            camera.watchdog_stop(move_id).await;
        }
    })
}

pub struct PtzRegistry {
    devices: Mutex<HashMap<CameraKey, Arc<CameraPtz>>>,
    shutting_down: Arc<AtomicBool>,
}

impl Default for PtzRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl PtzRegistry {
    pub fn new() -> Self {
        Self {
            devices: Mutex::new(HashMap::new()),
            shutting_down: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn begin_shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
    }

    pub async fn for_camera(&self, key: &CameraKey) -> Arc<CameraPtz> {
        let mut map = self.devices.lock().await;
        map.entry(key.clone())
            .or_insert_with(|| {
                Arc::new(CameraPtz::new(key.clone(), Arc::clone(&self.shutting_down)))
            })
            .clone()
    }

    pub async fn active_count(&self) -> usize {
        let map = self.devices.lock().await;
        let items = map.values().cloned().collect::<Vec<_>>();
        drop(map);
        let mut count = 0;
        for item in items {
            if item.is_moving().await {
                count += 1;
            }
        }
        count
    }

    pub async fn stop_account(&self, account_id: &str) {
        let items = {
            let map = self.devices.lock().await;
            map.iter()
                .filter(|(key, _)| key.account_id == account_id)
                .map(|(_, value)| Arc::clone(value))
                .collect::<Vec<_>>()
        };
        for item in items {
            item.shutdown().await;
        }
    }

    pub async fn shutdown_all(&self) {
        self.begin_shutdown();
        let items = {
            let map = self.devices.lock().await;
            map.values().cloned().collect::<Vec<_>>()
        };
        for item in items {
            item.shutdown().await;
        }
    }
}

pub fn validate_speed(speed: Option<u8>) -> Result<u8, &'static str> {
    let speed = speed.unwrap_or(5);
    if (1..=10).contains(&speed) {
        Ok(speed)
    } else {
        Err("speed 必须是 1 到 10 的整数")
    }
}

pub fn validate_duration(duration_ms: Option<u64>, default_ms: u64) -> Result<u64, &'static str> {
    let duration = duration_ms.unwrap_or(default_ms);
    if (10..=PTZ_MAX_HOLD_MS).contains(&duration) {
        Ok(duration)
    } else {
        Err("duration_ms 必须在 10 到 3000 之间")
    }
}
