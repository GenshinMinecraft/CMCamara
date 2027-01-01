"use strict";
/* CMCamara WebView player page (/player).
 *
 * Runs inside NSH's WebView. On the web target NSH sandboxes iframes without
 * `allow-same-origin` (opaque origin `null`): NSH's inline MessagePort bridge
 * only exists for inline HTML, while WebViewRef.postMessage posts straight to
 * this window's `message` event and window.parent.postMessage reaches the
 * console window. Stream URLs carry the media token in the query string.
 *
 * mpegts.js requires `load()` after `attachMediaElement()` — without it the
 * MediaSource opens but no fetch is ever issued and play() hangs forever.
 */
(() => {
  const video = document.getElementById("video");
  const mpegts = window.mpegts;
  let player = null;
  let generation = 0;
  let activeUrl = null;
  let attempt = 0;
  let live = false;
  let watchdog = null;

  const MAX_RETRIES = 2;
  const WATCHDOG_MS = 20000;

  function post(payload) {
    const message = JSON.stringify(Object.assign({ source: "cmcamara-player" }, payload));
    try {
      window.parent.postMessage(message, "*");
    } catch (_) {}
  }

  function phase(name, detail) {
    post({ type: "phase", phase: name, detail: detail || "" });
  }

  function clearTimers() {
    if (watchdog) {
      clearTimeout(watchdog);
      watchdog = null;
    }
  }

  function destroyPlayer() {
    clearTimers();
    if (player) {
      try {
        player.pause();
        player.unload();
        player.detachMediaElement();
        player.destroy();
      } catch (_) {}
      player = null;
    }
    try {
      video.pause();
      video.removeAttribute("src");
      video.load();
    } catch (_) {}
  }

  function scheduleRetry(gen, reason) {
    if (gen !== generation || !activeUrl) return;
    if (attempt < MAX_RETRIES) {
      attempt += 1;
      const detail = "第 " + attempt + " 次重连 · " + reason;
      setTimeout(() => {
        if (gen === generation && activeUrl) createPlayer(activeUrl, gen, detail);
      }, 1200);
    } else {
      phase("error", reason);
    }
  }

  function createPlayer(url, gen, label) {
    destroyPlayer();
    if (gen !== generation) return;
    phase(attempt > 0 ? "reconnecting" : "connecting", label || "");
    if (!mpegts || typeof mpegts.createPlayer !== "function" || !mpegts.isSupported()) {
      phase("error", "当前环境不支持 mpegts.js 或 MSE 播放");
      return;
    }
    try {
      player = mpegts.createPlayer(
        { type: "mpegts", isLive: true, url: url },
        {
          enableStashBuffer: false,
          liveBufferLatencyChasing: true,
          liveBufferLatencyMaxLatency: 1.5,
          liveBufferMinLatency: 0.5,
          lazyLoad: false,
          autoCleanupSourceBuffer: true,
        },
      );
      player.attachMediaElement(video);
      // Required: starts the stream fetch and transmuxing.
      player.load();

      const events = mpegts.Events || {};
      player.on(events.ERROR || "error", (type, detail) => {
        if (gen !== generation) return;
        scheduleRetry(gen, "流错误 " + type + (detail ? "（" + String(detail) + "）" : ""));
      });
      player.on(events.LOADING_COMPLETE || "loading_complete", () => {
        if (gen !== generation) return;
        scheduleRetry(gen, "上游直播流结束");
      });
      player.on(events.MEDIA_INFO || "media_info", (info) => {
        if (gen !== generation || !info) return;
        if (info.width && info.height) {
          post({ type: "resolution", width: info.width, height: info.height });
        }
      });
    } catch (error) {
      scheduleRetry(gen, "播放器初始化失败");
      return;
    }

    video.muted = true;
    const playPromise = video.play();
    if (playPromise && typeof playPromise.catch === "function") {
      playPromise.catch(() => {
        // Autoplay is usually allowed when muted; retry once muted.
        video.muted = true;
        video.play().catch(() => {
          if (gen === generation && !live) {
            scheduleRetry(gen, "浏览器拒绝自动播放");
          }
        });
      });
    }

    watchdog = setTimeout(() => {
      watchdog = null;
      if (gen === generation && !live) {
        scheduleRetry(gen, "等待画面超时");
      }
    }, WATCHDOG_MS);
  }

  video.addEventListener("playing", () => {
    if (!activeUrl || video.videoWidth <= 0 || live) return;
    live = true;
    attempt = 0;
    clearTimers();
    phase("playing");
    post({ type: "resolution", width: video.videoWidth, height: video.videoHeight });
  });

  window.addEventListener("message", (event) => {
    let command;
    try {
      command = typeof event.data === "string" ? JSON.parse(event.data) : event.data;
    } catch (_) {
      return;
    }
    if (!command || typeof command.type !== "string") return;
    if (command.type === "play") {
      if (typeof command.url === "string" && command.url) {
        if (command.url === activeUrl && player) return; // duplicate retry for the same stream
        generation += 1;
        activeUrl = command.url;
        attempt = 0;
        live = false;
        video.muted = true;
        createPlayer(activeUrl, generation, "");
      }
    } else if (command.type === "stop") {
      generation += 1;
      activeUrl = null;
      live = false;
      destroyPlayer();
      phase("stopped");
    } else if (command.type === "mute") {
      video.muted = Boolean(command.value);
    } else if (command.type === "volume") {
      video.volume = Math.min(1, Math.max(0, Number(command.value) / 100));
    }
  });

  post({ type: "ready" });
})();
