/** The CMCamara backend.
 *
 * In a browser the console is always served by the backend itself, so every
 * request must use the page's own origin — a LAN deployment such as
 * `http://192.168.1.10:9092` must not talk to the viewer's own `127.0.0.1`.
 * Native NSH runs have no page origin and fall back to the default local bind. */
import { platform } from "nsh";

const FALLBACK_API_BASE = "http://127.0.0.1:9092";

interface LocationLike {
  protocol?: string;
  origin?: string;
}

function resolveApiBase(): string {
  if (platform.os !== "web") return FALLBACK_API_BASE;
  try {
    const top = (globalThis as unknown as { top?: { location?: LocationLike } }).top;
    const loc = top?.location;
    if (loc && (loc.protocol === "http:" || loc.protocol === "https:") && loc.origin && loc.origin !== "null") {
      return loc.origin;
    }
  } catch {
    // Cross-origin or unavailable: keep the default local bind.
  }
  return FALLBACK_API_BASE;
}

export const API_BASE = resolveApiBase();

export const SESSION_COOKIE_NAME = "cmcamara_session";

export function absoluteUrl(path: string, base = API_BASE): string {
  if (/^https?:\/\//i.test(path)) return path;
  return `${base.replace(/\/+$/, "")}${path.startsWith("/") ? path : `/${path}`}`;
}
