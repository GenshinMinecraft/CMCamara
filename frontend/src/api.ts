/** Typed client for the CMCamara backend API.
 *
 * Auth works two ways at once: browsers keep the `cmcamara_session` cookie in
 * their jar (`credentials: "include"`), native NSH runs have no cookie jar, so
 * the login response's cookie is captured and sent explicitly. The cookie
 * value stays in memory only. */

import { API_BASE, SESSION_COOKIE_NAME, absoluteUrl } from "./config";
import type {
  AccountCreateRequest,
  AccountUpdateRequest,
  AccountView,
  AppStatus,
  AuthSession,
  CameraPatchRequest,
  CameraView,
  GatewayStatus,
  PtzDirection,
  RelayStatus,
} from "./types";

const NETWORK_ERROR_MESSAGE = "无法连接本机服务，请确认 CMCamara 正在运行";
const DEFAULT_ERROR_MESSAGE = "请求失败，请稍后重试";

export class ApiError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(message: string, status = 0, code = "request_failed") {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.code = code;
  }
}

/** Keeps secrets and local addresses out of error copy shown in the UI. */
export function sanitizeServerText(value: unknown, fallback = DEFAULT_ERROR_MESSAGE): string {
  const safeFallback = typeof fallback === "string" && fallback.trim() ? fallback.trim() : DEFAULT_ERROR_MESSAGE;
  if (typeof value !== "string") return safeFallback;
  const text = value
    .replace(/\b(?:https?|rtmps?|rtsps?|wss?):\/\/[^\s"'<>]+/gi, "[链接已隐藏]")
    .replace(/([?&](?:token|access_token|media_token|auth|key|password|jwt)=)[^&\s"'<>]+/gi, "$1[已隐藏]")
    .replace(/\bBearer\s+[A-Za-z0-9._~+/=-]+/gi, "Bearer [已隐藏]")
    .replace(/\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b/g, "[令牌已隐藏]")
    .replace(/\b[0-9a-fA-F]{32,}\b/g, "[令牌已隐藏]")
    .replace(/\b(?:\d{1,3}\.){3}\d{1,3}\b/g, "[地址已隐藏]")
    .replace(/[\u0000-\u001f\u007f]+/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  return text ? text.slice(0, 200) : safeFallback;
}

export function formatApiError(error: unknown, fallback = DEFAULT_ERROR_MESSAGE): string {
  if (error instanceof ApiError) return sanitizeServerText(error.message, fallback);
  if (error instanceof Error) return sanitizeServerText(error.message, fallback);
  if (typeof error === "string") return sanitizeServerText(error, fallback);
  return sanitizeServerText(fallback);
}

function defaultMessageForStatus(status: number): string {
  if (status === 401) return "登录状态已失效，请重新登录";
  if (status === 403) return "没有权限执行该操作";
  if (status === 404) return "请求的资源不存在";
  if (status >= 500) return "服务端暂时不可用，请稍后重试";
  return `请求失败（HTTP ${status}）`;
}

function readSetCookieHeaders(headers: Headers): string[] {
  const candidate = headers as Headers & { getSetCookie?: () => string[] };
  if (typeof candidate.getSetCookie === "function") {
    const values = candidate.getSetCookie();
    if (Array.isArray(values) && values.length > 0) return values;
  }
  const single = headers.get("set-cookie");
  return single ? [single] : [];
}

function extractSessionCookie(setCookies: readonly string[]): string | null {
  for (const raw of setCookies) {
    const pair = raw.split(";", 1)[0]?.trim() ?? "";
    const separator = pair.indexOf("=");
    if (separator <= 0) continue;
    const name = pair.slice(0, separator).trim();
    const value = pair.slice(separator + 1).trim();
    if (name === SESSION_COOKIE_NAME && /^[A-Za-z0-9._~-]{1,512}$/.test(value)) {
      return `${SESSION_COOKIE_NAME}=${value}`;
    }
  }
  return null;
}

export class ApiClient {
  private sessionCookie: string | null = null;
  private unauthorizedHandler: (() => void) | null = null;

  get authenticated(): boolean {
    return this.sessionCookie !== null;
  }

  /** For WebView playback bootstrap only; never render or persist this value. */
  sessionCookieHeader(): string | null {
    return this.sessionCookie;
  }

  setUnauthorizedHandler(handler: (() => void) | null): void {
    this.unauthorizedHandler = handler;
  }

  clearSession(): void {
    this.sessionCookie = null;
  }

  private async send<T>(path: string, method: string, body?: unknown): Promise<T> {
    const headers: Record<string, string> = { Accept: "application/json" };
    if (this.sessionCookie) headers.Cookie = this.sessionCookie;
    const init: RequestInit = {
      method,
      headers,
      credentials: "include",
      cache: "no-store",
    };
    if (body !== undefined) {
      headers["Content-Type"] = "application/json";
      init.body = JSON.stringify(body);
    }
    let response: Response;
    try {
      response = await fetch(absoluteUrl(path), init);
    } catch {
      throw new ApiError(NETWORK_ERROR_MESSAGE, 0, "network_error");
    }
    let payload: unknown = null;
    try {
      const text = await response.text();
      if (text.trim()) payload = JSON.parse(text);
    } catch {
      payload = null;
    }
    const ok = typeof response.ok === "boolean" ? response.ok : response.status >= 200 && response.status < 300;
    if (!ok) {
      const record = (payload && typeof payload === "object" ? payload : null) as { message?: unknown; error?: unknown } | null;
      const message = sanitizeServerText(record?.message, defaultMessageForStatus(response.status));
      if (response.status === 401 && this.unauthorizedHandler) {
        this.sessionCookie = null;
        try {
          this.unauthorizedHandler();
        } catch {
          // UI callbacks must not mask the API error.
        }
      }
      throw new ApiError(message, response.status, typeof record?.error === "string" ? record.error : "request_failed");
    }
    return (payload ?? {}) as T;
  }

  private get<T>(path: string): Promise<T> {
    return this.send<T>(path, "GET");
  }

  private post<T>(path: string, body: unknown = {}): Promise<T> {
    return this.send<T>(path, "POST", body);
  }

  session(): Promise<AuthSession> {
    return this.get<AuthSession>("/api/auth/session");
  }

  async login(password: string): Promise<AuthSession> {
    let response: Response;
    try {
      response = await fetch(absoluteUrl("/api/auth/login"), {
        method: "POST",
        headers: { Accept: "application/json", "Content-Type": "application/json" },
        body: JSON.stringify({ password }),
        credentials: "include",
        cache: "no-store",
      });
    } catch {
      throw new ApiError(NETWORK_ERROR_MESSAGE, 0, "network_error");
    }
    let payload: unknown = null;
    try {
      const text = await response.text();
      if (text.trim()) payload = JSON.parse(text);
    } catch {
      payload = null;
    }
    if (!response.ok) {
      const record = (payload && typeof payload === "object" ? payload : null) as { message?: unknown } | null;
      throw new ApiError(sanitizeServerText(record?.message, defaultMessageForStatus(response.status)), response.status, "unauthorized");
    }
    // Native runs have no cookie jar; keep the session cookie in memory.
    const cookie = extractSessionCookie(readSetCookieHeaders(response.headers));
    if (cookie) this.sessionCookie = cookie;
    return (payload ?? {}) as AuthSession;
  }

  logout(): Promise<void> {
    return this.post<void>("/api/auth/logout")
      .then(() => undefined)
      .finally(() => this.clearSession());
  }

  status(): Promise<{ data: AppStatus }> {
    return this.get<{ data: AppStatus }>("/api/status");
  }

  accounts(): Promise<{ accounts: AccountView[] }> {
    return this.get<{ accounts: AccountView[] }>("/api/accounts");
  }

  createAccount(request: AccountCreateRequest): Promise<{ account: AccountView }> {
    return this.post<{ account: AccountView }>("/api/accounts", request);
  }

  updateAccount(accountId: string, request: AccountUpdateRequest): Promise<{ account: AccountView }> {
    return this.send<{ account: AccountView }>(`/api/accounts/${encodeURIComponent(accountId)}`, "PUT", request);
  }

  deleteAccount(accountId: string): Promise<void> {
    return this.send<{ deleted: boolean }>(`/api/accounts/${encodeURIComponent(accountId)}`, "DELETE").then(() => undefined);
  }

  refreshAccount(accountId: string): Promise<{ cameras: CameraView[] }> {
    return this.post<{ cameras: CameraView[] }>(`/api/accounts/${encodeURIComponent(accountId)}/refresh`);
  }

  refreshAll(): Promise<{ results: { accountId: string; ok: boolean; message?: string }[] }> {
    return this.post<{ results: { accountId: string; ok: boolean; message?: string }[] }>("/api/refresh");
  }

  cameras(): Promise<{ cameras: CameraView[] }> {
    return this.get<{ cameras: CameraView[] }>("/api/cameras");
  }

  patchCamera(accountId: string, macId: string, request: CameraPatchRequest): Promise<{ camera: CameraView }> {
    return this.send<{ camera: CameraView }>(
      `/api/cameras/${encodeURIComponent(accountId)}/${encodeURIComponent(macId)}`,
      "PATCH",
      request,
    );
  }

  startLive(accountId: string, macId: string): Promise<{ camera: CameraView }> {
    return this.post<{ camera: CameraView }>(`/api/cameras/${encodeURIComponent(accountId)}/${encodeURIComponent(macId)}/live/start`);
  }

  stopLive(accountId: string, macId: string): Promise<void> {
    return this.post<{ stopped: boolean }>(`/api/cameras/${encodeURIComponent(accountId)}/${encodeURIComponent(macId)}/live/stop`).then(() => undefined);
  }

  cameraStatus(accountId: string, macId: string): Promise<{ relay: RelayStatus | null; ptzMoving: boolean }> {
    return this.get<{ relay: RelayStatus | null; ptzMoving: boolean }>(
      `/api/cameras/${encodeURIComponent(accountId)}/${encodeURIComponent(macId)}/status`,
    );
  }

  gatewayStatus(accountId: string, macId: string): Promise<{ gateway: GatewayStatus }> {
    return this.get<{ gateway: GatewayStatus }>(`/api/cameras/${encodeURIComponent(accountId)}/${encodeURIComponent(macId)}/gateway/status`);
  }

  gatewayStart(accountId: string, macId: string): Promise<{ gateway: GatewayStatus }> {
    return this.post<{ gateway: GatewayStatus }>(`/api/cameras/${encodeURIComponent(accountId)}/${encodeURIComponent(macId)}/gateway/start`);
  }

  gatewayStop(accountId: string, macId: string): Promise<{ stopped: boolean; gateway: GatewayStatus }> {
    return this.post<{ stopped: boolean; gateway: GatewayStatus }>(`/api/cameras/${encodeURIComponent(accountId)}/${encodeURIComponent(macId)}/gateway/stop`);
  }

  /** Returns media URLs directly to the caller; never retain, log, or render them. */
  gatewayShare(accountId: string, macId: string): Promise<{ rtmpUrl: string; rtspUrl: string; gateway: GatewayStatus }> {
    return this.post<{ rtmpUrl: string; rtspUrl: string; gateway: GatewayStatus }>(
      `/api/cameras/${encodeURIComponent(accountId)}/${encodeURIComponent(macId)}/gateway/share`,
    );
  }

  /** The TS share URL, with the media token attached server-side. Never render or persist it. */
  streamShare(accountId: string, macId: string): Promise<{ tsUrl: string }> {
    return this.post<{ tsUrl: string }>(`/api/cameras/${encodeURIComponent(accountId)}/${encodeURIComponent(macId)}/stream/share`);
  }

  ptzStart(accountId: string, macId: string, direction: PtzDirection, speed: number, durationMs: number): Promise<unknown> {
    return this.post(`/api/cameras/${encodeURIComponent(accountId)}/${encodeURIComponent(macId)}/ptz/start`, {
      direction,
      speed,
      durationMs,
    });
  }

  ptzStop(accountId: string, macId: string, direction?: PtzDirection, speed?: number): Promise<unknown> {
    const body: { direction?: string; speed?: number } = {};
    if (direction) body.direction = direction;
    if (typeof speed === "number") body.speed = speed;
    return this.post(`/api/cameras/${encodeURIComponent(accountId)}/${encodeURIComponent(macId)}/ptz/stop`, body);
  }
}

export const api = new ApiClient();
