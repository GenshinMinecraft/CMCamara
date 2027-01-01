/** Types of the CMCamara backend API (serde `camelCase`). */

export interface AuthSession {
  authenticated: boolean;
  authType?: string | null;
  expiresAt?: string | null;
}

export interface AccountView {
  id: string;
  label: string;
  phoneMasked: string;
  enabled: boolean;
  hasToken: boolean;
  hasCookie: boolean;
  loadedOnce: boolean;
  refreshing: boolean;
  lastRefreshAt?: string | null;
  lastError?: string | null;
  deviceCount: number;
  onlineCount: number;
  supportedCount: number;
  activeStreams: number;
}

export interface RelayStatus {
  accountId: string;
  macId: string;
  phase: string;
  upstreamConnected: boolean;
  keyframeAligned: boolean;
  clients: number;
  videoCodec: string;
  bytesFromUpstream: number;
  lastChunkAt?: string | null;
  lastError?: string | null;
  lastKeepaliveAt?: string | null;
  lastKeepaliveError?: string | null;
}

export interface CameraView {
  accountId: string;
  accountLabel: string;
  accountEnabled: boolean;
  macId: string;
  name: string;
  upstreamName: string;
  customName: boolean;
  model: string;
  online: boolean;
  ptzSupport: boolean;
  supported: boolean;
  enabled: boolean;
  cloudStatus?: unknown;
  baseUrlHost: string;
  deviceType?: number | null;
  accessType?: number | null;
  jwtExpiresAt?: string | null;
  liveExpiresAt?: number | null;
  streamPath?: string | null;
  relay?: RelayStatus | null;
  ptzMoving: boolean;
}

export interface AppStatus {
  version: string;
  accounts: number;
  enabledAccounts: number;
  devices: number;
  cameras: number;
  onlineCameras: number;
  activeStreams: number;
  ptzMoving: number;
  bind: string;
  allowRemote: boolean;
}

export interface GatewayStatus {
  available: boolean;
  enabled: boolean;
  running: boolean;
  phase: string;
  rtmpReady: boolean;
  rtspReady: boolean;
  clients: number;
  lastError?: string | null;
}

export type PtzDirection = "up" | "down" | "left" | "right";

export interface AccountCreateRequest {
  id?: string;
  label: string;
  phone: string;
  deviceId: string;
  token: string;
  cookie?: string;
  enabled?: boolean;
}

export interface AccountUpdateRequest {
  label?: string;
  phone?: string;
  deviceId?: string;
  token?: string;
  cookie?: string;
  clearCookie?: boolean;
  enabled?: boolean;
}

export interface CameraPatchRequest {
  name?: string;
  enabled?: boolean;
  reset?: boolean;
}
