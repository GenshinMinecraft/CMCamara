/** The CMCamara backend. The canonical deployment serves this app from the
 * backend itself (same origin); the constant keeps `nsh run` previews working
 * against a locally served backend on the default bind. */
export const API_BASE = "http://127.0.0.1:9092";

export const SESSION_COOKIE_NAME = "cmcamara_session";

export function absoluteUrl(path: string, base = API_BASE): string {
  if (/^https?:\/\//i.test(path)) return path;
  return `${base.replace(/\/+$/, "")}${path.startsWith("/") ? path : `/${path}`}`;
}
