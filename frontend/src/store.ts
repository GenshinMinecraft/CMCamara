/** The app's store: module-level signals, one owner per piece of state.
 * Components read these; actions in here are the only writers. */

import { computed, signal } from "nsh";
import { AlertDialog } from "nsh/base";
import { Clipboard } from "nsh";
import { api, ApiError, formatApiError } from "./api";
import { absoluteUrl } from "./config";
import type {
  AccountCreateRequest,
  AccountView,
  AppStatus,
  CameraPatchRequest,
  CameraView,
  GatewayStatus,
  PtzDirection,
} from "./types";
import { showToast } from "./ui/toast";
import { ensurePlayerHost, postToPlayer, setPlayerEventHandler } from "./player-host";

// --- Session -----------------------------------------------------------------

export type SessionState = "checking" | "out" | "in";

export const session = signal<{ state: SessionState; expiresAt: string | null }>({ state: "checking", expiresAt: null });
/** The typed password, kept in memory only: the WebView player uses it to open
 * its own session. Never rendered, logged or persisted. */
export const password = signal("");
export const loginError = signal("");

export async function login(entered: string): Promise<void> {
  loginError.set("");
  try {
    const result = await api.login(entered);
    if (result.authenticated) {
      password.set(entered);
      session.set({ state: "in", expiresAt: result.expiresAt ?? null });
      await loadAll(false);
    } else {
      loginError.set("服务密码不正确");
    }
  } catch (error) {
    loginError.set(formatApiError(error, "登录失败，请稍后重试"));
  }
}

export async function logout(): Promise<void> {
  pendingPlay = null;
  stopPlayRetries();
  playerMounted.set(false);
  playerPhase.set({ phase: "idle", detail: "" });
  playerCommand({ type: "stop" });
  try {
    await api.logout();
  } catch {
    // The local session is cleared regardless.
  }
  password.set("");
  session.set({ state: "out", expiresAt: null });
  accounts.set([]);
  cameras.set([]);
  appStatus.set(null);
  selectCamera(null);
  addLog("已退出登录。");
}

// --- Data --------------------------------------------------------------------

export const accounts = signal<AccountView[]>([]);
export const cameras = signal<CameraView[]>([]);
export const appStatus = signal<AppStatus | null>(null);
export const loading = signal(false);
export const loadError = signal("");

export const selectedKey = signal<string | null>(null);
export const search = signal("");
export const accountFilter = signal("");

export const selectedCamera = computed<CameraView | null>(() => {
  const key = selectedKey();
  if (!key) return null;
  return cameras().find((camera) => `${camera.accountId}/${camera.macId}` === key) ?? null;
});

export const filteredCameras = computed<CameraView[]>(() => {
  const query = search().trim().toLowerCase();
  const filter = accountFilter();
  return cameras().filter((camera) => {
    if (filter && camera.accountId !== filter) return false;
    if (!query) return true;
    return (
      camera.name.toLowerCase().includes(query) ||
      camera.model.toLowerCase().includes(query) ||
      camera.macId.toLowerCase().includes(query)
    );
  });
});

export function selectCamera(key: string | null): void {
  if (selectedKey() === key) return;
  if (playerMounted()) stopPlayback(true);
  ptzCancel();
  selectedKey.set(key);
  gateway.set(null);
  if (key) {
    const camera = selectedCamera();
    if (camera) addLog(`已选择 ${camera.name}。`);
  }
}

// --- Activity log --------------------------------------------------------------

export interface LogEntry {
  id: number;
  at: string;
  text: string;
}

const logEntries = signal<LogEntry[]>([]);
let nextLogId = 1;

export const logs = computed(() => logEntries().slice(-100).reverse());

export function addLog(text: string): void {
  const at = new Date().toLocaleTimeString("zh-CN", { hour12: false });
  logEntries.update((list) => [...list.slice(-99), { id: nextLogId, at, text }]);
  nextLogId += 1;
}

// --- Loading -------------------------------------------------------------------

export async function loadAll(silent: boolean): Promise<void> {
  if (!silent) loading.set(true);
  try {
    const [accountPayload, cameraPayload, statusPayload] = await Promise.all([
      api.accounts(),
      api.cameras(),
      api.status().catch(() => null),
    ]);
    accounts.set(accountPayload.accounts);
    cameras.set(cameraPayload.cameras);
    if (statusPayload) appStatus.set(statusPayload.data);
    loadError.set("");
    // Keep the selection only when its camera still exists.
    const key = selectedKey();
    if (key && !cameraPayload.cameras.some((camera) => `${camera.accountId}/${camera.macId}` === key)) {
      selectCamera(null);
    }
  } catch (error) {
    const message = formatApiError(error, "加载失败");
    if (!silent) loadError.set(message);
    if (!(error instanceof ApiError && error.status === 401)) {
      addLog(`刷新数据失败：${message}`);
    }
  } finally {
    if (!silent) loading.set(false);
  }
}

export async function refreshAccount(accountId: string): Promise<void> {
  const account = accounts().find((item) => item.id === accountId);
  try {
    await api.refreshAccount(accountId);
    await loadAll(true);
    addLog(`已刷新账号 ${account?.label ?? accountId}。`);
    showToast("账号已刷新", "success");
  } catch (error) {
    const message = formatApiError(error, "刷新失败");
    showToast(message, "error");
    addLog(`刷新账号 ${account?.label ?? accountId} 失败：${message}`);
    await loadAll(true);
  }
}

export async function refreshAll(): Promise<void> {
  try {
    await api.refreshAll();
  } catch {
    // fall through to a plain reload below
  }
  await loadAll(true);
  addLog("已刷新全部账号。");
  showToast("已刷新全部账号", "success");
}

// --- Light polling ---------------------------------------------------------------

let pollTimer: ReturnType<typeof setInterval> | null = null;

export function startPolling(): void {
  if (pollTimer) return;
  pollTimer = setInterval(() => {
    if (session().state !== "in") return;
    void pollTick();
  }, 5000);
}

async function pollTick(): Promise<void> {
  const camera = selectedCamera();
  if (camera && playerPhase().phase !== "idle") {
    try {
      const status = await api.cameraStatus(camera.accountId, camera.macId);
      relay.set(status.relay);
    } catch {
      // Transient polling errors stay quiet.
    }
  }
  await loadAll(true);
}

// --- Relay / playback ------------------------------------------------------------

export interface PlayerPhaseInfo {
  phase: "idle" | "connecting" | "reconnecting" | "playing" | "buffering" | "stopped" | "error";
  detail: string;
}

export const playerPhase = signal<PlayerPhaseInfo>({ phase: "idle", detail: "" });
export const playerResolution = signal<{ width: number; height: number } | null>(null);
export const relay = signal<CameraView["relay"]>(null);
export const muted = signal(true);
export const volume = signal(70);

export const playerMounted = signal(false);

let pendingPlay: Record<string, unknown> | null = null;
let playRetryTimer: ReturnType<typeof setInterval> | null = null;
let playRetries = 0;

export function playerCommand(command: Record<string, unknown>): void {
  postToPlayer(JSON.stringify(command));
}

function stopPlayRetries(): void {
  if (playRetryTimer !== null) {
    clearInterval(playRetryTimer);
    playRetryTimer = null;
  }
  playRetries = 0;
}

function flushPendingPlay(): void {
  if (pendingPlay && playerMounted()) {
    playerCommand(pendingPlay);
  }
}

function schedulePlayRetries(): void {
  stopPlayRetries();
  playRetryTimer = setInterval(() => {
    if (!pendingPlay || !playerMounted() || playRetries >= 20) {
      stopPlayRetries();
      return;
    }
    playRetries += 1;
    flushPendingPlay();
  }, 800);
}

export function handlePlayerEvent(raw: string): void {
  let event: Record<string, unknown>;
  try {
    event = JSON.parse(raw) as Record<string, unknown>;
  } catch {
    return;
  }
  const kind = event.type;
  if (kind === "ready") {
    flushPendingPlay();
    schedulePlayRetries();
  } else if (kind === "phase") {
    const phase = (event.phase as PlayerPhaseInfo["phase"]) ?? "connecting";
    if (phase === "idle") return; // never unmount the live WebView from a child idle report
    if (phase === "connecting" || phase === "playing" || phase === "reconnecting" || phase === "buffering") {
      stopPlayRetries(); // the player acknowledged our play command
    }
    playerPhase.set({
      phase,
      detail: typeof event.detail === "string" ? event.detail : "",
    });
  } else if (kind === "resolution") {
    const width = Number(event.width);
    const height = Number(event.height);
    if (Number.isFinite(width) && Number.isFinite(height) && width > 0 && height > 0) {
      playerResolution.set({ width, height });
    }
  } else if (kind === "error") {
    addLog(`播放错误：${String(event.message ?? "未知错误")}`);
  }
}

setPlayerEventHandler(handlePlayerEvent);

export async function startPlayback(): Promise<void> {
  const camera = selectedCamera();
  if (!camera?.streamPath) return;
  stopPlayRetries();
  pendingPlay = null;
  ensurePlayerHost();
  playerResolution.set(null);
  playerMounted.set(true);
  playerPhase.set({ phase: "connecting", detail: "" });
  try {
    await api.startLive(camera.accountId, camera.macId);
    // Inside NSH's sandboxed iframe cookies are not shared; use the same
    // token-authenticated share URL we hand out for external players.
    const share = await api.streamShare(camera.accountId, camera.macId);
    pendingPlay = {
      type: "play",
      url: absoluteUrl(share.tsUrl),
    };
    flushPendingPlay();
    schedulePlayRetries();
  } catch (error) {
    const message = formatApiError(error, "启动直播失败");
    playerPhase.set({ phase: "error", detail: message });
    showToast(message, "error");
    return;
  }
  addLog(`正在连接 ${camera.name} 的本地直播。`);
}

export function stopPlayback(callApi: boolean): void {
  const camera = selectedCamera();
  pendingPlay = null;
  stopPlayRetries();
  playerCommand({ type: "stop" });
  playerMounted.set(false);
  playerPhase.set({ phase: "stopped", detail: "" });
  if (callApi && camera) {
    void api.stopLive(camera.accountId, camera.macId).catch(() => undefined);
    addLog(`已停止 ${camera.name} 的本地直播。`);
  }
}

export function toggleMuted(): void {
  muted.update((value) => !value);
  playerCommand({ type: "mute", value: muted() });
}

export function setVolume(value: number): void {
  volume.set(value);
  playerCommand({ type: "volume", value });
}

// --- Stream / gateway share ------------------------------------------------------

async function copyText(text: string, label: string): Promise<void> {
  try {
    const result = await Clipboard.writeText(text);
    if (result === "failed") throw new Error("clipboard write failed");
    showToast(`${label}已复制到剪贴板`, "success");
    addLog(`已复制${label}。`);
  } catch {
    showToast("无法写入剪贴板，请检查系统权限", "error");
  }
}

export async function copyStreamUrl(): Promise<void> {
  const camera = selectedCamera();
  if (!camera?.streamPath) return;
  try {
    const payload = await api.streamShare(camera.accountId, camera.macId);
    await copyText(absoluteUrl(payload.tsUrl), "本地代理地址（已附带媒体 Token）");
  } catch (error) {
    const message = formatApiError(error, "获取直播地址失败");
    showToast(message, "error");
    addLog(`复制本地代理地址失败：${message}`);
  }
}

export const gateway = signal<GatewayStatus | null>(null);
export const gatewayBusy = signal<"start" | "stop" | "rtmp" | "rtsp" | null>(null);
export const gatewayError = signal("");

export async function refreshGateway(): Promise<void> {
  const camera = selectedCamera();
  if (!camera) return;
  try {
    const payload = await api.gatewayStatus(camera.accountId, camera.macId);
    gateway.set(payload.gateway);
    gatewayError.set("");
  } catch (error) {
    gateway.set(null);
    gatewayError.set(formatApiError(error, "无法获取转码输出状态"));
  }
}

export async function startGateway(): Promise<void> {
  const camera = selectedCamera();
  if (!camera || gatewayBusy()) return;
  gatewayBusy.set("start");
  try {
    const payload = await api.gatewayStart(camera.accountId, camera.macId);
    gateway.set(payload.gateway);
    gatewayError.set("");
    if (payload.gateway.phase === "failed") {
      showToast(payload.gateway.lastError ?? "启动转码失败", "error");
    } else {
      showToast(payload.gateway.phase === "running" ? "转码输出已启动" : "转码输出正在启动", "success");
      addLog(`已启动 ${camera.name} 的 RTMP / RTSP 转码输出。`);
    }
  } catch (error) {
    showToast(formatApiError(error, "启动转码失败"), "error");
    await refreshGateway();
  } finally {
    gatewayBusy.set(null);
  }
}

export async function stopGateway(): Promise<void> {
  const camera = selectedCamera();
  if (!camera || gatewayBusy()) return;
  gatewayBusy.set("stop");
  try {
    const payload = await api.gatewayStop(camera.accountId, camera.macId);
    gateway.set(payload.gateway);
    showToast("转码输出已停止", "success");
    addLog(`已停止 ${camera.name} 的转码输出。`);
  } catch (error) {
    showToast(formatApiError(error, "停止转码失败"), "error");
    await refreshGateway();
  } finally {
    gatewayBusy.set(null);
  }
}

export async function copyGatewayAddress(kind: "rtmp" | "rtsp"): Promise<void> {
  const camera = selectedCamera();
  if (!camera || gatewayBusy()) return;
  gatewayBusy.set(kind);
  try {
    if (gateway()?.phase !== "running") {
      const started = await api.gatewayStart(camera.accountId, camera.macId);
      gateway.set(started.gateway);
      if (started.gateway.phase === "failed") {
        throw new ApiError(started.gateway.lastError ?? "启动转码失败", 502, "gateway_failed");
      }
    }
    const shared = await api.gatewayShare(camera.accountId, camera.macId);
    gateway.set(shared.gateway);
    const url = kind === "rtmp" ? shared.rtmpUrl : shared.rtspUrl;
    await copyText(url, `RTMP / RTSP 分享地址（${kind.toUpperCase()}）`);
  } catch (error) {
    showToast(formatApiError(error, "获取分享地址失败"), "error");
  } finally {
    gatewayBusy.set(null);
  }
}

// --- PTZ -------------------------------------------------------------------------

export const ptzSpeed = signal(5);
export const ptzDirection = signal<PtzDirection | null>(null);

function ptzCancel(): void {
  ptzDirection.set(null);
}

export async function ptzPressDown(direction: PtzDirection): Promise<void> {
  const camera = selectedCamera();
  if (!camera || !camera.ptzSupport || !camera.online || ptzDirection()) return;
  ptzDirection.set(direction);
  try {
    // The server guards every move: it stops by itself at durationMs at the latest.
    await api.ptzStart(camera.accountId, camera.macId, direction, ptzSpeed(), 3000);
  } catch (error) {
    const message = formatApiError(error, "云台启动失败");
    showToast(message, "error");
    addLog(`云台 ${direction} 启动失败：${message}`);
    ptzDirection.set(null);
  }
}

export async function ptzPressUp(): Promise<void> {
  const camera = selectedCamera();
  const direction = ptzDirection();
  if (!camera) return;
  ptzDirection.set(null);
  if (!direction) return;
  try {
    await api.ptzStop(camera.accountId, camera.macId, direction, ptzSpeed());
  } catch (error) {
    // The server retries a protective stop on its own; surface it quietly.
    addLog(`云台停止请求失败：${formatApiError(error, "云台停止失败")}`);
  }
}

// --- Dialog controllers ---------------------------------------------------------------

export interface DialogAccountState {
  open: boolean;
  id: string | null;
}

export interface DialogCameraState {
  open: boolean;
  camera: string | null;
}

export const accountDialogState = signal<DialogAccountState>({ open: false, id: null });
export const cameraDialogState = signal<DialogCameraState>({ open: false, camera: null });

export function openDialogAccount(id: string | null): void {
  accountDialogState.set({ open: true, id });
}

export function closeDialogAccount(): void {
  accountDialogState.set({ open: false, id: null });
}

export function openDialogCamera(key: string): void {
  cameraDialogState.set({ open: true, camera: key });
}

export function closeDialogCamera(): void {
  cameraDialogState.set({ open: false, camera: null });
}

export async function copyFetchScript(): Promise<void> {
  const { accountFetchScript } = await import("./account-import");
  await copyText(accountFetchScript(), "控制台获取代码");
}

// --- Account / camera mutations ----------------------------------------------------

export async function saveAccount(id: string | null, request: AccountCreateRequest): Promise<boolean> {
  try {
    if (id) {
      await api.updateAccount(id, request);
      addLog(`已更新账号 ${request.label}。`);
    } else {
      await api.createAccount(request);
      addLog(`已添加账号 ${request.label}。`);
    }
    await loadAll(true);
    showToast(id ? "账号已更新" : "账号已添加", "success");
    return true;
  } catch (error) {
    showToast(formatApiError(error, "保存账号失败"), "error");
    return false;
  }
}

export async function deleteAccount(account: AccountView): Promise<boolean> {
  const { action } = await AlertDialog.show({
    title: `删除账号「${account.label}」？`,
    description: "其摄像头列表与本地覆盖配置将一并移除，无法恢复。",
    actions: [
      { id: "cancel", label: "取消", role: "cancel" },
      { id: "delete", label: "删除", role: "destructive" },
    ],
  });
  if (action !== "delete") return false;
  try {
    if (selectedCamera()?.accountId === account.id) {
      if (playerMounted()) stopPlayback(false);
      selectCamera(null);
    }
    await api.deleteAccount(account.id);
    addLog(`已删除账号 ${account.label}。`);
    await loadAll(true);
    showToast("账号已删除", "success");
    return true;
  } catch (error) {
    showToast(formatApiError(error, "删除账号失败"), "error");
    return false;
  }
}

export async function saveCamera(camera: CameraView, request: CameraPatchRequest): Promise<boolean> {
  try {
    await api.patchCamera(camera.accountId, camera.macId, request);
    addLog(`已更新摄像头 ${request.name ?? camera.name}。`);
    await loadAll(true);
    showToast("摄像头已更新", "success");
    return true;
  } catch (error) {
    showToast(formatApiError(error, "保存摄像头失败"), "error");
    return false;
  }
}

// --- Bootstrap ----------------------------------------------------------------------

let bootstrapped = false;

export function bootstrap(): void {
  if (bootstrapped) return;
  bootstrapped = true;
  api.setUnauthorizedHandler(() => {
    if (session().state !== "out") {
      session.set({ state: "out", expiresAt: null });
      password.set("");
      showToast("登录状态已失效，请重新登录", "error");
    }
  });
  void (async () => {
    try {
      const result = await api.session();
      if (result.authenticated) {
        session.set({ state: "in", expiresAt: result.expiresAt ?? null });
        await loadAll(false);
      } else {
        session.set({ state: "out", expiresAt: null });
      }
    } catch {
      session.set({ state: "out", expiresAt: null });
    }
  })();
  startPolling();
}
