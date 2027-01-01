// Owns the single persistent <iframe> that renders /player on web builds.
//
// NSH's web runtime reconciles component `children` ranges by detaching and
// re-attaching DOM subtrees on polling updates — any <iframe> inside NSH's DOM
// tree reloads whenever an ancestor is removed and re-inserted, even within a
// single tick. Keeping ONE iframe as a direct child of the top window's
// document.body makes it invisible to NSH's reconciler (it never reloads during
// polling or scrolling).
//
// Its layout position only changes on window resize or camera selection because
// the player card sits in a fixed pane above the workspace `<Scroll>`. We sync
// from the anchor's public `measure()` and only write styles when the rectangle
// actually changed, so there is no per-scroll lag and no layout thrash.

import { absoluteUrl } from "./config";

interface PointLike {
  x: number;
  y: number;
}
interface BoundsLike {
  size: { width: number; height: number };
}
export interface AnchorRefLike {
  measure?: () => Promise<{ bounds: BoundsLike; pagePosition: PointLike } | null>;
}

interface StyleLike {
  [key: string]: string;
}
interface FrameLike {
  parentNode?: unknown;
  src: string;
  style: StyleLike;
  setAttribute: (name: string, value: string) => void;
  contentWindow: { postMessage: (data: string, origin: string) => void } | null;
}
interface DocumentLike {
  createElement?: (tag: string) => FrameLike;
  body?: { appendChild?: (node: unknown) => unknown } | null;
  querySelectorAll?: (selector: string) => ArrayLike<{ getBoundingClientRect?: () => { width: number; height: number } }>;
}
interface HostWindowLike {
  document?: DocumentLike;
  addEventListener?: (type: string, listener: (event?: unknown) => void) => void;
  top?: HostWindowLike | null;
}

const PLAYER_SRC = absoluteUrl("/player");
const SYNC_INTERVAL_MS = 200;

let frame: FrameLike | null = null;
let anchorRef: AnchorRefLike | null = null;
let active = false;
let occluded = false;
let measuring = false;
let loopStarted = false;
let lastRect = "";
let lastDisplay = "";
let lastVisibility = "";

function hostWindow(): HostWindowLike {
  const self = globalThis as unknown as HostWindowLike;
  try {
    const top = self.top;
    if (top && top !== self && top.document && typeof top.document.createElement === "function") {
      return top;
    }
  } catch {
    // Fall back to local document if cross-origin.
  }
  return self;
}

let eventHandler: ((raw: string) => void) | null = null;
let messageListenerAttached = false;

export function setPlayerEventHandler(handler: ((raw: string) => void) | null): void {
  eventHandler = handler;
}

function attachMessageListener(): void {
  if (messageListenerAttached) return;
  const win = hostWindow();
  if (typeof win.addEventListener !== "function") return;
  messageListenerAttached = true;
  win.addEventListener("message", (event) => {
    const data = event ? (event as { data?: unknown }).data : undefined;
    if (typeof data !== "string" || !data.includes("cmcamara-player")) return;
    if (!eventHandler) return;
    try {
      const parsed = JSON.parse(data) as { source?: string };
      if (parsed && parsed.source === "cmcamara-player") eventHandler(data);
    } catch {
      // Ignore malformed messages.
    }
  });
}

function ensureFrame(): FrameLike | null {
  if (frame) return frame;
  const doc = hostWindow().document;
  if (!doc || typeof doc.createElement !== "function" || !doc.body || typeof doc.body.appendChild !== "function") {
    return null;
  }
  const el = doc.createElement("iframe");
  el.setAttribute("sandbox", "allow-scripts allow-forms allow-popups allow-downloads");
  el.setAttribute("allow", "autoplay");
  el.style.position = "fixed";
  el.style.left = "0px";
  el.style.top = "0px";
  el.style.width = "0px";
  el.style.height = "0px";
  el.style.border = "0";
  el.style.background = "#000000";
  el.style.borderRadius = "7px";
  el.style.zIndex = "5";
  el.style.display = "none";
  el.style.visibility = "visible";
  el.src = PLAYER_SRC;
  doc.body.appendChild(el);
  frame = el;
  return el;
}

function applyDisplay(el: FrameLike, display: string, visibility: string): void {
  if (display !== lastDisplay) {
    el.style.display = display;
    lastDisplay = display;
  }
  if (visibility !== lastVisibility) {
    el.style.visibility = visibility;
    lastVisibility = visibility;
  }
}

function syncNow(): void {
  const el = ensureFrame();
  if (!el) return;
  if (!active || !anchorRef || typeof anchorRef.measure !== "function") {
    applyDisplay(el, "none", "visible");
    return;
  }
  if (measuring) return;
  measuring = true;
  Promise.resolve(anchorRef.measure())
    .then((res) => {
      measuring = false;
      if (!res || !res.bounds.size.width || !res.bounds.size.height) {
        if (frame) applyDisplay(frame, "none", "visible");
        return;
      }
      // Inset by 1px so the card's rounded border ring stays crisp around the video.
      const left = Math.round(res.pagePosition.x) + 1;
      const top = Math.round(res.pagePosition.y) + 1;
      const width = Math.round(res.bounds.size.width) - 2;
      const height = Math.round(res.bounds.size.height) - 2;
      if (width <= 0 || height <= 0) {
        if (frame) applyDisplay(frame, "none", "visible");
        return;
      }
      const rect = `${left},${top},${width},${height}`;
      if (rect !== lastRect) {
        el.style.left = `${left}px`;
        el.style.top = `${top}px`;
        el.style.width = `${width}px`;
        el.style.height = `${height}px`;
        lastRect = rect;
      }
      applyDisplay(el, "block", occluded || hasOpenModal() ? "hidden" : "visible");
    })
    .catch(() => {
      measuring = false;
    });
}

function hasOpenModal(): boolean {
  const doc = hostWindow().document;
  if (!doc || typeof doc.querySelectorAll !== "function") return false;
  try {
    const nodes = Array.from(doc.querySelectorAll('[role="dialog"], [aria-modal="true"], dialog[open]'));
    return nodes.some((n) => {
      if (!n.getBoundingClientRect) return true;
      const r = n.getBoundingClientRect();
      return r.width > 0 && r.height > 0;
    });
  } catch {
    return false;
  }
}

function tick(): void {
  syncNow();
}

/** Starts the persistent player iframe (idempotent). */
export function ensurePlayerHost(): void {
  ensureFrame();
  attachMessageListener();
  if (!loopStarted) {
    loopStarted = true;
    const win = hostWindow();
    if (typeof win.addEventListener === "function") {
      win.addEventListener("resize", () => syncNow());
    }
    setInterval(tick, SYNC_INTERVAL_MS);
  }
}

/** Registers the layout anchor View ref; its rect guides the iframe position. */
export function setPlayerAnchor(ref: AnchorRefLike | null | undefined): void {
  ensurePlayerHost();
  if (ref) {
    anchorRef = ref;
    syncNow();
  }
}

/** Shows/hides the iframe. */
export function updatePlayerHostVisibility(nextActive: boolean, nextOccluded: boolean): void {
  const changed = nextActive !== active || nextOccluded !== occluded;
  active = nextActive;
  occluded = nextOccluded;
  ensurePlayerHost();
  if (changed) syncNow();
}

/** Posts a JSON command string directly to the player window. */
export function postToPlayer(payload: string): boolean {
  const el = ensureFrame();
  if (!el || !el.contentWindow) return false;
  try {
    el.contentWindow.postMessage(payload, "*");
    return true;
  } catch {
    return false;
  }
}
