"use strict";

(() => {
  const $ = (id) => document.getElementById(id);

  const els = {};
  const state = {
    accounts: [],
    cameras: [],
    status: null,
    selectedKey: null,
    authenticated: false,
    showingLogin: true,
    loadSequence: 0,
    player: null,
    playerToken: 0,
    playerKey: null,
    playerLive: false,
    playbackInProgress: false,
    playbackRetries: 0,
    playbackRetryTimer: null,
    playbackWatchdog: null,
    streamStoppedKeys: new Set(),
    playbackFailedKeys: new Set(),
    ptzActiveDirection: null,
    ptzPointerId: null,
    ptzLastDirection: "up",
    ptzAutoTimer: null,
    ptzBusy: false,
    ptzStartPromise: null,
    ptzStopPromise: null,
    accountPollTimer: null,
    relayPollTimer: null,
    gateway: null,
    gatewayKey: null,
    gatewayRequestId: 0,
    gatewayLoading: false,
    gatewayError: "",
    gatewayBusy: null,
    toastTimer: null,
    logCount: 0,
  };

  class ApiError extends Error {
    constructor(message, status = 0, code = "network_error") {
      super(message);
      this.name = "ApiError";
      this.status = status;
      this.code = code;
    }
  }

  function cacheElements() {
    [
      "bootScreen",
      "loginView",
      "loginForm",
      "loginPasswordInput",
      "loginError",
      "loginSubmitBtn",
      "appView",
      "serverStatus",
      "refreshAllBtn",
      "logoutBtn",
      "addAccountBtn",
      "accountList",
      "cameraCount",
      "cameraSearch",
      "accountFilter",
      "cameraList",
      "selectedCameraName",
      "selectedCameraMeta",
      "editCameraBtn",
      "playerFrame",
      "liveVideo",
      "playerOverlay",
      "playerOverlayTitle",
      "playerOverlayText",
      "streamPhaseBadge",
      "streamResolutionBadge",
      "muteBtn",
      "volumeRange",
      "reconnectBtn",
      "stopStreamBtn",
      "fullscreenBtn",
      "playbackStateText",
      "streamPathText",
      "copyStreamPathBtn",
      "gatewayStatusBadge",
      "gatewayDetailText",
      "gatewayStartBtn",
      "gatewayStopBtn",
      "gatewayCopyRtmpBtn",
      "gatewayCopyRtspBtn",
      "ptzStatus",
      "ptzStopBtn",
      "ptzSpeed",
      "ptzSpeedValue",
      "clearLogBtn",
      "logList",
      "accountDialog",
      "accountForm",
      "accountDialogTitle",
      "accountCloseBtn",
      "accountEditingId",
      "accountQuickImport",
      "accountCopyScriptBtn",
      "accountFetchScript",
      "accountClipboardImportBtn",
      "accountParseImportBtn",
      "accountImportInput",
      "accountImportStatus",
      "accountIdInput",
      "accountLabelInput",
      "accountPhoneInput",
      "accountDeviceIdInput",
      "accountTokenInput",
      "accountCookieInput",
      "accountSecretHint",
      "clearCookieRow",
      "clearCookieInput",
      "accountEnabledInput",
      "accountFormError",
      "accountCancelBtn",
      "accountSubmitBtn",
      "cameraDialog",
      "cameraForm",
      "cameraCloseBtn",
      "cameraEditingKey",
      "cameraDialogIdentity",
      "cameraNameInput",
      "cameraEnabledInput",
      "cameraFormError",
      "cameraResetBtn",
      "cameraCancelBtn",
      "cameraSubmitBtn",
      "toast",
    ].forEach((id) => {
      els[id] = $(id);
    });
    els.dpadButtons = Array.from(document.querySelectorAll(".dpad-btn[data-direction]"));
  }

  function cameraKey(camera) {
    return `${camera.accountId}|${camera.macId}`;
  }

  function selectedCamera() {
    if (!state.selectedKey) {
      return null;
    }
    return state.cameras.find((camera) => cameraKey(camera) === state.selectedKey) || null;
  }

  function cameraApiPath(camera, suffix) {
    return `/api/cameras/${encodeURIComponent(camera.accountId)}/${encodeURIComponent(camera.macId)}${suffix}`;
  }

  function canPlay(camera) {
    return Boolean(
      camera &&
        camera.accountEnabled &&
        camera.enabled &&
        camera.online &&
        camera.supported &&
        camera.streamPath,
    );
  }

  function canPtz(camera) {
    return canPlay(camera) && camera.ptzSupport;
  }

  function playBlockedReason(camera) {
    if (!camera) {
      return "请选择摄像头";
    }
    if (!camera.accountEnabled) {
      return "所属账号已停用";
    }
    if (!camera.enabled) {
      return "摄像头已在本地停用";
    }
    if (!camera.supported) {
      return "当前设备不是受支持的 V2 摄像头";
    }
    if (!camera.online) {
      return "摄像头当前离线";
    }
    if (!camera.streamPath) {
      return "该摄像头当前不可播放";
    }
    return "";
  }

  function ptzBlockedReason(camera) {
    const playReason = playBlockedReason(camera);
    if (playReason) {
      return playReason;
    }
    if (!camera.ptzSupport) {
      return "该摄像头不支持云台控制";
    }
    return "";
  }

  function canGateway(camera) {
    return Boolean(camera && camera.accountEnabled && camera.enabled && camera.online);
  }

  function gatewayBlockedReason(camera) {
    if (!camera) {
      return "请选择摄像头";
    }
    if (!camera.accountEnabled) {
      return "所属账号已停用";
    }
    if (!camera.enabled) {
      return "摄像头已在本地停用";
    }
    if (!camera.online) {
      return "摄像头当前离线";
    }
    return "";
  }

  function isEditableTarget(target) {
    if (!(target instanceof Element)) {
      return false;
    }
    return Boolean(target.closest("input, textarea, select, [contenteditable='true']"));
  }

  function createElement(tag, className, text) {
    const node = document.createElement(tag);
    if (className) {
      node.className = className;
    }
    if (text !== undefined) {
      node.textContent = text;
    }
    return node;
  }

  function miniTag(text, tone = "") {
    return createElement("span", `mini-tag ${tone}`.trim(), text);
  }

  function showToast(message, tone = "") {
    if (state.toastTimer) {
      window.clearTimeout(state.toastTimer);
    }
    els.toast.textContent = message;
    els.toast.className = `toast ${tone}`.trim();
    els.toast.hidden = false;
    state.toastTimer = window.setTimeout(() => {
      els.toast.hidden = true;
      state.toastTimer = null;
    }, 3600);
  }

  function addLog(message, tone = "") {
    const item = createElement("li", `log-item ${tone}`.trim());
    const time = createElement("time");
    const now = new Date();
    time.dateTime = now.toISOString();
    time.textContent = now.toLocaleTimeString("zh-CN", {
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
      hour12: false,
    });
    const text = createElement("span", "", String(message));
    item.append(time, text);
    els.logList.prepend(item);
    state.logCount += 1;
    while (els.logList.children.length > 160) {
      els.logList.lastElementChild.remove();
    }
  }

  async function api(path, options = {}) {
    const request = {
      method: options.method || "GET",
      credentials: "same-origin",
      headers: new Headers(options.headers || {}),
      cache: "no-store",
    };
    if (options.keepalive) {
      request.keepalive = true;
    }
    if (options.body !== undefined) {
      if (typeof options.body === "string") {
        request.body = options.body;
      } else {
        request.headers.set("Content-Type", "application/json");
        request.body = JSON.stringify(options.body);
      }
    }

    let response;
    try {
      response = await fetch(path, request);
    } catch (_error) {
      throw new ApiError("无法连接本机服务，请确认 CMCamara 正在运行", 0, "network_error");
    }

    const contentType = response.headers.get("content-type") || "";
    let payload = null;
    if (contentType.includes("application/json")) {
      try {
        payload = await response.json();
      } catch (_error) {
        payload = null;
      }
    }

    if (!response.ok) {
      const message =
        (payload && typeof payload.message === "string" && payload.message) ||
        `请求失败（HTTP ${response.status}）`;
      const error = new ApiError(message, response.status, payload?.error || "request_failed");
      if (
        response.status === 401 &&
        !options.skipAuthRedirect &&
        path !== "/api/auth/login"
      ) {
        handleUnauthorized();
      }
      throw error;
    }
    return payload || {};
  }

  function setServerStatus(text, tone) {
    els.serverStatus.textContent = text;
    els.serverStatus.className = `status-pill ${tone}`;
  }

  function setStreamPhase(text, tone) {
    els.streamPhaseBadge.textContent = text;
    els.streamPhaseBadge.className = `status-pill ${tone}`;
  }

  function setPlaybackState(text) {
    els.playbackStateText.textContent = text;
  }

  function setOverlay(mode, title, detail) {
    els.playerOverlay.classList.toggle("is-hidden", mode === "hidden");
    els.playerOverlay.classList.toggle("is-idle", mode === "idle");
    els.playerOverlay.classList.toggle("is-error", mode === "error");
    els.playerOverlayTitle.textContent = title;
    els.playerOverlayText.textContent = detail;
  }

  function setResolution(width, height) {
    if (!width || !height) {
      els.streamResolutionBadge.hidden = true;
      return;
    }
    els.streamResolutionBadge.textContent = `${width} × ${height}`;
    els.streamResolutionBadge.hidden = false;
  }

  function formatDateTime(value) {
    if (!value) {
      return "";
    }
    const date = new Date(value);
    if (Number.isNaN(date.getTime())) {
      return "";
    }
    return date.toLocaleString("zh-CN", {
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
      hour12: false,
    });
  }

  function showBoot() {
    els.bootScreen.hidden = false;
    els.loginView.hidden = true;
    els.appView.hidden = true;
  }

  function showLogin(message = "") {
    state.authenticated = false;
    state.showingLogin = true;
    els.bootScreen.hidden = true;
    els.appView.hidden = true;
    els.loginView.hidden = false;
    els.loginError.hidden = !message;
    els.loginError.textContent = message;
    els.loginSubmitBtn.disabled = false;
    els.loginSubmitBtn.textContent = "登录控制台";
    window.setTimeout(() => els.loginPasswordInput.focus(), 20);
  }

  function showApp() {
    state.authenticated = true;
    state.showingLogin = false;
    els.bootScreen.hidden = true;
    els.loginView.hidden = true;
    els.appView.hidden = false;
  }

  function stopPolling() {
    if (state.relayPollTimer) {
      window.clearInterval(state.relayPollTimer);
      state.relayPollTimer = null;
    }
    if (state.accountPollTimer) {
      window.clearTimeout(state.accountPollTimer);
      state.accountPollTimer = null;
    }
  }

  function startPolling() {
    stopPolling();
    state.relayPollTimer = window.setInterval(() => {
      if (state.authenticated && !document.hidden) {
        pollSelectedStatus();
      }
    }, 3000);
  }

  function handleUnauthorized() {
    if (state.showingLogin) {
      return;
    }
    stopPolling();
    cancelPlaybackRetry();
    destroyPlayer();
    state.playbackInProgress = false;
    state.ptzActiveDirection = null;
    state.ptzPointerId = null;
    state.ptzBusy = false;
    resetGatewayState(null);
    if (state.ptzAutoTimer) {
      window.clearTimeout(state.ptzAutoTimer);
      state.ptzAutoTimer = null;
    }
    showLogin("会话已过期或未登录，请重新输入密码。");
  }

  async function loadAll() {
    const sequence = ++state.loadSequence;
    const [accountsPayload, camerasPayload, statusPayload] = await Promise.all([
      api("/api/accounts"),
      api("/api/cameras"),
      api("/api/status"),
    ]);
    if (sequence !== state.loadSequence || state.showingLogin) {
      return;
    }
    const nextCameras = camerasPayload.cameras || [];
    const selectedStillPresent =
      !state.selectedKey || nextCameras.some((camera) => cameraKey(camera) === state.selectedKey);
    if (!selectedStillPresent && state.ptzActiveDirection) {
      finishPtz("摄像头已移除", { forceFallback: true });
    }
    state.accounts = accountsPayload.accounts || [];
    state.cameras = nextCameras;
    state.status = statusPayload.data || null;
    renderStatus();
    updateAccountFilter();
    renderAccounts();
    renderCameras();
    reconcileSelection();
    if (hasPendingRefreshes()) {
      scheduleAccountPoll(700);
    }
  }

  function renderStatus() {
    const status = state.status;
    if (!status) {
      setServerStatus("服务状态未知", "neutral");
      return;
    }
    const suffix = status.allowRemote ? " · LAN" : "";
    setServerStatus(
      `本机服务 · ${status.onlineCameras}/${status.cameras} 在线${suffix}`,
      status.allowRemote ? "warn" : "ok",
    );
  }

  function updateAccountFilter() {
    const previous = els.accountFilter.value;
    els.accountFilter.replaceChildren();
    const all = createElement("option", "", "全部账号");
    all.value = "";
    els.accountFilter.append(all);
    for (const account of state.accounts) {
      const option = createElement("option", "", `${account.label}（${account.supportedCount}）`);
      option.value = account.id;
      els.accountFilter.append(option);
    }
    const stillExists = state.accounts.some((account) => account.id === previous);
    els.accountFilter.value = stillExists ? previous : "";
  }

  function hasPendingRefreshes() {
    return state.accounts.some(
      (account) =>
        account.refreshing ||
        (account.enabled && !account.loadedOnce && !account.lastError),
    );
  }

  function scheduleAccountPoll(delay = 700) {
    if (state.accountPollTimer) {
      return;
    }
    state.accountPollTimer = window.setTimeout(() => {
      state.accountPollTimer = null;
      pollAccountRefreshes(0);
    }, delay);
  }

  async function pollAccountRefreshes(attempt) {
    if (!state.authenticated || state.showingLogin) {
      return;
    }
    try {
      const payload = await api("/api/accounts");
      state.accounts = payload.accounts || [];
      renderAccounts();
      updateAccountFilter();
      if (hasPendingRefreshes() && attempt < 28) {
        state.accountPollTimer = window.setTimeout(() => {
          state.accountPollTimer = null;
          pollAccountRefreshes(attempt + 1);
        }, 1200);
        return;
      }
      await loadAll();
      if (attempt > 0) {
        addLog(`账号刷新完成，当前共发现 ${state.cameras.length} 台设备。`, "success");
      }
    } catch (error) {
      if (error.status === 401) {
        return;
      }
      if (attempt < 12) {
        state.accountPollTimer = window.setTimeout(() => {
          state.accountPollTimer = null;
          pollAccountRefreshes(attempt + 1);
        }, 1800);
      }
    }
  }

  function renderAccounts() {
    els.accountList.replaceChildren();
    if (state.accounts.length === 0) {
      els.accountList.append(
        createElement(
          "div",
          "empty-state",
          "尚未配置账号。点击“添加”，填入网页会话的 phone、deviceId 和 token。",
        ),
      );
      return;
    }

    for (const account of state.accounts) {
      const card = createElement("article", `account-card ${account.enabled ? "" : "is-disabled"}`.trim());

      const top = createElement("div", "account-top");
      const title = createElement("div", "account-title");
      title.append(
        createElement("strong", "", account.label),
        createElement("small", "", `${account.id} · ${account.phoneMasked || "手机号已隐藏"}`),
      );
      const stateTag = miniTag(account.enabled ? "已启用" : "已停用", account.enabled ? "ok" : "warn");
      top.append(title, stateTag);

      const metrics = createElement("div", "account-metrics");
      const metricItems = [
        `设备 ${account.deviceCount}`,
        `在线 ${account.onlineCount}`,
        `V2 ${account.supportedCount}`,
        `直播 ${account.activeStreams}`,
      ];
      for (const text of metricItems) {
        metrics.append(createElement("span", "", text));
      }

      const statusLine = createElement("div", "tag-row");
      if (account.refreshing) {
        statusLine.append(miniTag("刷新中", "blue"));
      } else if (account.loadedOnce) {
        statusLine.append(
          miniTag(
            `刷新于 ${formatDateTime(account.lastRefreshAt) || "刚刚"}`,
            "ok",
          ),
        );
      } else if (account.enabled) {
        statusLine.append(miniTag("等待刷新", "warn"));
      }
      if (account.hasCookie) {
        statusLine.append(miniTag("含 Cookie"));
      }

      card.append(top, metrics, statusLine);
      if (account.lastError) {
        card.append(createElement("p", "account-error", account.lastError));
      }

      const actions = createElement("div", "account-actions");
      const refreshButton = createElement(
        "button",
        "btn secondary compact",
        account.refreshing ? "刷新中…" : "刷新",
      );
      refreshButton.type = "button";
      refreshButton.disabled = account.refreshing;
      refreshButton.addEventListener("click", () => refreshAccount(account.id, refreshButton));
      const editButton = createElement("button", "btn ghost compact", "编辑");
      editButton.type = "button";
      editButton.addEventListener("click", () => openAccountDialog(account));
      const deleteButton = createElement("button", "btn danger-soft compact", "删除");
      deleteButton.type = "button";
      deleteButton.addEventListener("click", () => deleteAccount(account));
      actions.append(refreshButton, editButton, deleteButton);
      card.append(actions);
      els.accountList.append(card);
    }
  }

  function renderCameras() {
    const search = els.cameraSearch.value.trim().toLowerCase();
    const accountFilter = els.accountFilter.value;
    const cameras = state.cameras.filter((camera) => {
      if (accountFilter && camera.accountId !== accountFilter) {
        return false;
      }
      if (!search) {
        return true;
      }
      return [camera.name, camera.upstreamName, camera.macId, camera.model, camera.accountLabel, camera.accountId]
        .join(" ")
        .toLowerCase()
        .includes(search);
    });

    els.cameraCount.textContent = String(cameras.length);
    els.cameraList.replaceChildren();
    if (cameras.length === 0) {
      const message =
        state.cameras.length === 0
          ? "还没有摄像头。添加并刷新账号后，设备会显示在这里。"
          : "没有符合当前筛选条件的摄像头。";
      els.cameraList.append(createElement("div", "empty-state", message));
      return;
    }

    for (const camera of cameras) {
      const key = cameraKey(camera);
      const card = createElement(
        "button",
        `camera-card ${key === state.selectedKey ? "is-selected" : ""} ${
          camera.enabled && camera.accountEnabled ? "" : "is-disabled"
        }`.trim(),
      );
      card.type = "button";
      card.dataset.key = key;
      card.setAttribute("aria-pressed", key === state.selectedKey ? "true" : "false");

      const top = createElement("div", "camera-card-top");
      const name = createElement("div", "camera-card-name");
      name.append(
        createElement("strong", "", camera.name),
        createElement("small", "", `${camera.macId}${camera.model ? ` · ${camera.model}` : ""}`),
      );
      top.append(name, createElement("span", "camera-card-account", camera.accountLabel));

      const tags = createElement("div", "tag-row");
      tags.append(miniTag(camera.online ? "在线" : "离线", camera.online ? "ok" : "danger"));
      tags.append(miniTag(camera.supported ? "V2 可播放" : "不支持", camera.supported ? "blue" : "warn"));
      if (camera.ptzSupport) {
        tags.append(miniTag("支持云台", "blue"));
      }
      if (!camera.accountEnabled) {
        tags.append(miniTag("账号停用", "warn"));
      } else if (!camera.enabled) {
        tags.append(miniTag("摄像头停用", "warn"));
      }
      if (camera.relay && camera.relay.clients > 0) {
        tags.append(miniTag(`代理 ${camera.relay.clients}`, "ok"));
      }
      if (camera.ptzMoving) {
        tags.append(miniTag("云台移动中", "warn"));
      }
      card.append(top, tags);
      card.addEventListener("click", () => {
        selectCamera(key, { autoStart: true, explicit: true });
      });
      els.cameraList.append(card);
    }
  }

  function reconcileSelection() {
    let camera = selectedCamera();
    if (!camera) {
      if (state.selectedKey || state.gatewayKey) {
        resetGatewayState(null);
      }
      if (state.selectedKey) {
        if (state.ptzActiveDirection) {
          finishPtz("摄像头已移除", { forceFallback: true });
        }
        cancelPlaybackRetry();
        destroyPlayer();
        state.playbackInProgress = false;
        state.selectedKey = null;
        setResolution(0, 0);
        setOverlay("idle", "等待选择摄像头", "从左侧选择一台可播放的摄像头");
        setStreamPhase("未连接", "neutral");
        setPlaybackState("等待选择摄像头。");
      }
      camera = chooseDefaultCamera();
      if (camera) {
        selectCamera(cameraKey(camera), { autoStart: true, explicit: false });
        return;
      }
      renderSelectedHeader();
      updateControlsForSelection();
      updatePtzUi();
      updateGatewayUi();
      return;
    }

    if (!canPlay(camera) && (state.player || state.playbackInProgress)) {
      cancelPlaybackRetry();
      destroyPlayer();
      state.playbackInProgress = false;
      const reason = playBlockedReason(camera);
      setOverlay("idle", "当前无法播放", reason);
      setStreamPhase("不可用", "warn");
      setPlaybackState(reason);
      setResolution(0, 0);
    } else if (!canPlay(camera) && !state.player && !state.playbackInProgress) {
      const reason = playBlockedReason(camera);
      setOverlay("idle", "当前无法播放", reason);
      setStreamPhase("不可用", "warn");
      setPlaybackState(reason);
      setResolution(0, 0);
    }
    renderSelectedHeader();
    updateControlsForSelection();
    updatePtzUi();
    if (state.gatewayKey !== state.selectedKey) {
      resetGatewayState(state.selectedKey);
    }
    updateGatewayUi();
    refreshGatewayStatus(camera, { silent: true });
  }

  function chooseDefaultCamera() {
    return (
      state.cameras.find((camera) => canPlay(camera)) ||
      state.cameras.find((camera) => camera.supported && camera.accountEnabled && camera.enabled) ||
      state.cameras[0] ||
      null
    );
  }

  function selectCamera(key, options = {}) {
    const camera = state.cameras.find((item) => cameraKey(item) === key);
    if (!camera) {
      return;
    }
    const changed = state.selectedKey !== key;
    if (changed) {
      if (state.ptzActiveDirection) {
        finishPtz("切换摄像头", { forceFallback: true });
      }
      cancelPlaybackRetry();
      destroyPlayer();
      state.playbackInProgress = false;
      state.playbackRetries = 0;
      state.selectedKey = key;
      state.ptzLastDirection = "up";
      resetGatewayState(key);
      setResolution(0, 0);
      if (canPlay(camera)) {
        setOverlay("idle", camera.name, "准备连接本地代理直播…");
        setStreamPhase("未连接", "neutral");
        setPlaybackState("准备播放。");
      } else {
        const reason = playBlockedReason(camera);
        setOverlay("idle", camera.name, reason);
        setStreamPhase("不可用", "warn");
        setPlaybackState(reason);
      }
    }
    if (options.explicit) {
      state.streamStoppedKeys.delete(key);
      state.playbackFailedKeys.delete(key);
    }
    renderCameras();
    renderSelectedHeader();
    updateControlsForSelection();
    updatePtzUi();
    updateGatewayUi();
    if (!state.gatewayBusy && (changed || options.explicit)) {
      refreshGatewayStatus(camera, { silent: !changed });
    }

    if (
      options.autoStart &&
      canPlay(camera) &&
      !state.streamStoppedKeys.has(key) &&
      !state.playbackFailedKeys.has(key) &&
      !state.player &&
      !state.playbackInProgress
    ) {
      startPlayback({ resetRetries: true });
    }
  }

  function renderSelectedHeader() {
    const camera = selectedCamera();
    els.selectedCameraMeta.replaceChildren();
    if (!camera) {
      els.selectedCameraName.textContent = "请选择摄像头";
      els.editCameraBtn.disabled = true;
      els.streamPathText.textContent = "—";
      return;
    }

    els.selectedCameraName.textContent = camera.name;
    const tags = [
      [camera.accountLabel, "blue"],
      [camera.online ? "在线" : "离线", camera.online ? "ok" : "danger"],
      [camera.supported ? "V2" : "不支持", camera.supported ? "blue" : "warn"],
      [camera.ptzSupport ? "支持云台" : "无云台", camera.ptzSupport ? "blue" : ""],
      [camera.macId, ""],
    ];
    if (!camera.accountEnabled) {
      tags.push(["账号停用", "warn"]);
    } else if (!camera.enabled) {
      tags.push(["本地停用", "warn"]);
    }
    if (camera.customName) {
      tags.push(["自定义名称", "blue"]);
    }
    if (camera.baseUrlHost) {
      tags.push([camera.baseUrlHost, ""]);
    }
    for (const [text, tone] of tags) {
      els.selectedCameraMeta.append(miniTag(text, tone));
    }
    els.editCameraBtn.disabled = false;
    els.streamPathText.textContent = camera.streamPath || "—";
  }

  function updateControlsForSelection() {
    const camera = selectedCamera();
    const playable = canPlay(camera);
    els.reconnectBtn.disabled = !playable;
    els.reconnectBtn.textContent = state.playerLive ? "重连" : "播放";
    els.stopStreamBtn.disabled = !(
      state.player ||
      state.playbackInProgress ||
      state.playbackRetryTimer
    );
    els.fullscreenBtn.disabled = !state.player;
    els.copyStreamPathBtn.disabled = !(
      camera &&
      camera.streamPath &&
      camera.accountEnabled &&
      camera.enabled
    );
    els.editCameraBtn.disabled = !camera;
  }

  function updatePtzUi() {
    const camera = selectedCamera();
    const available = canPtz(camera);
    const directionLabels = {
      up: "上",
      down: "下",
      left: "左",
      right: "右",
    };

    for (const button of els.dpadButtons) {
      const direction = button.dataset.direction;
      button.classList.toggle("is-active", state.ptzActiveDirection === direction);
      button.disabled = !available;
    }
    els.ptzStopBtn.disabled = !available && !state.ptzActiveDirection;
    els.ptzSpeedValue.textContent = els.ptzSpeed.value;

    if (!camera) {
      els.ptzStatus.textContent = "请选择摄像头";
      els.ptzStatus.className = "status-pill neutral";
      return;
    }
    const reason = ptzBlockedReason(camera);
    if (reason) {
      els.ptzStatus.textContent = reason;
      els.ptzStatus.className = "status-pill warn";
    } else if (state.ptzStopPromise) {
      els.ptzStatus.textContent = "正在停止…";
      els.ptzStatus.className = "status-pill warn";
    } else if (state.ptzActiveDirection) {
      els.ptzStatus.textContent = `正在向${directionLabels[state.ptzActiveDirection] || "指定方向"}移动`;
      els.ptzStatus.className = "status-pill warn";
    } else if (camera.ptzMoving) {
      els.ptzStatus.textContent = "云台移动中";
      els.ptzStatus.className = "status-pill warn";
    } else {
      els.ptzStatus.textContent = "云台就绪";
      els.ptzStatus.className = "status-pill ok";
    }
  }

  function replaceCamera(camera) {
    if (!camera) {
      return;
    }
    const key = cameraKey(camera);
    const index = state.cameras.findIndex((item) => cameraKey(item) === key);
    if (index >= 0) {
      state.cameras[index] = { ...state.cameras[index], ...camera };
    }
  }

  function destroyPlayer() {
    state.playerToken += 1;
    cancelPlaybackRetry();
    if (state.playbackWatchdog) {
      window.clearTimeout(state.playbackWatchdog);
      state.playbackWatchdog = null;
    }
    const player = state.player;
    state.player = null;
    state.playerKey = null;
    state.playerLive = false;
    if (player) {
      try {
        player.pause();
        player.unload();
        player.detachMediaElement();
        player.destroy();
      } catch (_error) {
        // A partially created mpegts player can throw during teardown.
      }
    }
    try {
      els.liveVideo.pause();
      els.liveVideo.removeAttribute("src");
      els.liveVideo.load();
    } catch (_error) {
      // Ignore media teardown failures from older browsers.
    }
    updateControlsForSelection();
  }

  function cancelPlaybackRetry() {
    if (state.playbackRetryTimer) {
      window.clearTimeout(state.playbackRetryTimer);
      state.playbackRetryTimer = null;
    }
  }

  async function startPlayback(options = {}) {
    const camera = selectedCamera();
    if (!camera) {
      return;
    }
    if (options.resetRetries) {
      state.playbackRetries = 0;
      state.playbackFailedKeys.delete(state.selectedKey);
    }
    const reason = playBlockedReason(camera);
    if (reason) {
      setOverlay("idle", "当前无法播放", reason);
      setStreamPhase("不可用", "warn");
      setPlaybackState(reason);
      updateControlsForSelection();
      return;
    }

    cancelPlaybackRetry();
    destroyPlayer();
    const token = ++state.playerToken;
    const key = state.selectedKey;
    state.playbackInProgress = true;
    state.playerKey = key;
    state.streamStoppedKeys.delete(key);
    setOverlay("loading", "正在连接直播…", "本机服务正在申请直播地址并等待可解码关键帧");
    setStreamPhase("连接中", "info");
    setPlaybackState("正在通过本地代理连接摄像头…");
    setResolution(0, 0);
    updateControlsForSelection();

    try {
      const payload = await api(cameraApiPath(camera, "/live/start"), {
        method: "POST",
        body: {},
      });
      if (token !== state.playerToken || state.selectedKey !== key) {
        return;
      }
      if (payload.camera) {
        replaceCamera(payload.camera);
      }
      const current = selectedCamera();
      if (!current || !canPlay(current)) {
        throw new ApiError(playBlockedReason(current) || "摄像头不可播放", 400, "not_playable");
      }
      state.playbackInProgress = false;
      mountPlayer(current.streamPath, token);
      updateControlsForSelection();
    } catch (error) {
      if (token !== state.playerToken || state.selectedKey !== key) {
        return;
      }
      state.playbackInProgress = false;
      setOverlay("error", "直播启动失败", error.message);
      setStreamPhase("启动失败", "error");
      setPlaybackState(error.message);
      addLog(`直播启动失败：${error.message}`, "error");
      updateControlsForSelection();
      if (error.status === 0 || error.status >= 500) {
        schedulePlaybackRetry("启动失败");
      } else {
        state.playbackFailedKeys.add(key);
      }
    }
  }

  function mountPlayer(streamPath, token) {
    if (token !== state.playerToken) {
      return;
    }
    if (!window.mpegts || typeof window.mpegts.createPlayer !== "function") {
      const error = "本地 mpegts.js 尚未加载";
      setOverlay("error", "播放器不可用", error);
      setStreamPhase("不可用", "error");
      setPlaybackState(error);
      addLog(error, "error");
      return;
    }
    if (typeof window.mpegts.isSupported === "function" && !window.mpegts.isSupported()) {
      const error = "当前浏览器不支持 MSE / MPEG-TS 播放";
      setOverlay("error", "浏览器不支持播放", error);
      setStreamPhase("不可用", "error");
      setPlaybackState(error);
      addLog(error, "error");
      state.playbackFailedKeys.add(state.selectedKey);
      return;
    }

    const absoluteUrl = new URL(streamPath, window.location.href).href;
    let player;
    try {
      player = window.mpegts.createPlayer(
        {
          type: "mpegts",
          isLive: true,
          url: absoluteUrl,
        },
        {
          enableWorker: true,
          enableStashBuffer: false,
          liveBufferLatencyChasing: true,
          liveBufferLatencyMaxLatency: 1.5,
          liveBufferMinLatency: 0.5,
          lazyLoad: false,
          autoCleanupSourceBuffer: true,
        },
      );
    } catch (error) {
      setOverlay("error", "无法创建播放器", "本地播放器初始化失败");
      setStreamPhase("播放失败", "error");
      setPlaybackState("本地播放器初始化失败");
      addLog("本地播放器初始化失败", "error");
      schedulePlaybackRetry("播放器初始化失败");
      return;
    }

    state.player = player;
    state.playerKey = state.selectedKey;
    state.playerLive = false;
    const events = window.mpegts.Events || {};
    player.on(events.ERROR || "error", (type, detail) => {
      if (token !== state.playerToken) {
        return;
      }
      addLog(`播放器错误：${String(type || "error")} / ${String(detail || "unknown")}`, "error");
      setOverlay("error", "直播连接异常", "正在尝试自动恢复直播画面…");
      setStreamPhase("异常", "error");
      setPlaybackState("播放器报告错误，准备重试。");
      schedulePlaybackRetry("播放器错误");
    });
    player.on(events.MEDIA_INFO || "media_info", (info) => {
      if (token !== state.playerToken || !info) {
        return;
      }
      if (info.width && info.height) {
        setResolution(info.width, info.height);
      }
    });

    try {
      player.attachMediaElement(els.liveVideo);
      player.load();
      const playPromise = els.liveVideo.play();
      if (playPromise && typeof playPromise.catch === "function") {
        playPromise.catch(() => {
          if (token !== state.playerToken) {
            return;
          }
          setOverlay("idle", "点击“重连”开始播放", "浏览器阻止了自动播放，请点击播放或重连");
          setStreamPhase("待播放", "warn");
          setPlaybackState("浏览器阻止了自动播放，请点击“重连”。");
          addLog("浏览器阻止了自动播放，等待手动播放。", "error");
        });
      }
    } catch (error) {
      if (token === state.playerToken) {
        addLog("绑定本地视频播放器失败。", "error");
        schedulePlaybackRetry("播放器绑定失败");
      }
      return;
    }

    if (state.playbackWatchdog) {
      window.clearTimeout(state.playbackWatchdog);
    }
    state.playbackWatchdog = window.setTimeout(() => {
      state.playbackWatchdog = null;
      if (token !== state.playerToken || state.playerLive) {
        return;
      }
      addLog("等待直播画面超时。", "error");
      setOverlay("error", "等待画面超时", "本地中继正在自动重连");
      setStreamPhase("超时", "error");
      setPlaybackState("等待直播画面超时，准备重试。");
      schedulePlaybackRetry("等待画面超时");
    }, 22000);
  }

  function markPlayerLive() {
    const camera = selectedCamera();
    if (!state.player || !camera || state.playerKey !== state.selectedKey) {
      return;
    }
    if (els.liveVideo.videoWidth <= 0 || els.liveVideo.videoHeight <= 0) {
      return;
    }
    if (state.playbackWatchdog) {
      window.clearTimeout(state.playbackWatchdog);
      state.playbackWatchdog = null;
    }
    if (!state.playerLive) {
      addLog(`直播画面已就绪：${camera.name} · ${els.liveVideo.videoWidth} × ${els.liveVideo.videoHeight}`, "success");
    }
    state.playerLive = true;
    state.playbackRetries = 0;
    state.playbackFailedKeys.delete(state.selectedKey);
    setOverlay("hidden", "", "");
    setStreamPhase("直播中", "ok");
    setResolution(els.liveVideo.videoWidth, els.liveVideo.videoHeight);
    setPlaybackState("实时画面已连接，由本机服务自动保活。");
    updateControlsForSelection();
  }

  function schedulePlaybackRetry(reason) {
    const key = state.selectedKey;
    if (!key || state.streamStoppedKeys.has(key) || state.playbackRetryTimer) {
      return;
    }
    if (state.playbackRetries >= 5) {
      state.playbackFailedKeys.add(key);
      setOverlay("error", "自动重连失败", "已连续重试 5 次，请检查账号状态或点击重连");
      setStreamPhase("连接失败", "error");
      setPlaybackState("已连续重试 5 次，请检查账号或稍后手动重连。");
      addLog("已连续重试 5 次仍未恢复直播画面。", "error");
      updateControlsForSelection();
      return;
    }

    destroyPlayer();
    state.playbackInProgress = false;
    state.playbackRetries += 1;
    const attempt = state.playbackRetries;
    const delay = Math.min(1000 * attempt, 4000);
    setOverlay("loading", `正在自动重连（${attempt}/5）`, reason);
    setStreamPhase("重连中", "warn");
    setPlaybackState(`等待第 ${attempt}/5 次重试…`);
    state.playbackRetryTimer = window.setTimeout(() => {
      state.playbackRetryTimer = null;
      if (state.selectedKey !== key || state.streamStoppedKeys.has(key)) {
        return;
      }
      startPlayback({ resetRetries: false });
    }, delay);
    updateControlsForSelection();
  }

  async function stopStream() {
    const camera = selectedCamera();
    if (!camera) {
      return;
    }
    const key = state.selectedKey;
    state.streamStoppedKeys.add(key);
    cancelPlaybackRetry();
    destroyPlayer();
    state.playbackInProgress = false;
    state.playbackRetries = 0;
    setOverlay("idle", "直播已停止", "点击“播放”可重新建立本地代理连接");
    setStreamPhase("已停止", "neutral");
    setPlaybackState("直播已停止。");
    setResolution(0, 0);
    updateControlsForSelection();
    addLog(`已停止 ${camera.name} 的本地直播。`);
    try {
      await api(cameraApiPath(camera, "/live/stop"), { method: "POST", body: {} });
    } catch (error) {
      if (error.status !== 401) {
        addLog(`停止代理直播失败：${error.message}`, "error");
      }
    }
  }

  function reconnectStream() {
    const camera = selectedCamera();
    if (!camera || !canPlay(camera)) {
      return;
    }
    state.streamStoppedKeys.delete(state.selectedKey);
    state.playbackFailedKeys.delete(state.selectedKey);
    state.playbackRetries = 0;
    addLog(`重新连接 ${camera.name}…`);
    startPlayback({ resetRetries: true });
  }

  async function copyStreamPath() {
    const camera = selectedCamera();
    if (!camera || !camera.streamPath) {
      return;
    }
    const absolute = new URL(camera.streamPath, window.location.href).href;
    try {
      if (navigator.clipboard && window.isSecureContext) {
        await navigator.clipboard.writeText(absolute);
      } else {
        const helper = createElement("textarea");
        helper.value = absolute;
        helper.setAttribute("readonly", "");
        helper.hidden = true;
        document.body.append(helper);
        helper.select();
        document.execCommand("copy");
        helper.remove();
      }
      showToast("已复制本地代理地址；外部播放器请追加 ?token= 媒体 Token");
      addLog("已复制本地代理流地址。", "success");
    } catch (_error) {
      window.prompt("复制本地代理流地址：", absolute);
    }
  }

  function resetGatewayState(key = null) {
    state.gateway = null;
    state.gatewayKey = key;
    state.gatewayRequestId += 1;
    state.gatewayLoading = false;
    state.gatewayError = "";
    state.gatewayBusy = null;
  }

  function hasGatewaySensitiveText(text) {
    return (
      /[a-z][a-z0-9+.-]*:\/\//i.test(text) ||
      /\b(?:token|access[_-]?token|auth|secret|password|passwd|pwd|api[_-]?key)\b\s*[:=]\s*\S+/i.test(
        text,
      ) ||
      /\b(?:localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1\])(?::\d+)?\b/i.test(text) ||
      /\b(?:\d{1,3}\.){3}\d{1,3}(?::\d{2,5})?\b/.test(text)
    );
  }

  function gatewaySafeText(raw, fallback, maxLength = 140) {
    const text = String(raw || "").replace(/[\r\n\t]+/g, " ").trim();
    if (!text || hasGatewaySensitiveText(text)) {
      return fallback;
    }
    return text.length > maxLength ? `${text.slice(0, maxLength)}…` : text;
  }

  function gatewayErrorMessage(error, fallback) {
    const text = gatewaySafeText(error && error.message, fallback, 120);
    if (text === fallback) {
      return fallback;
    }
    return /[\u4e00-\u9fff]/.test(text) ? text : `${fallback}（${text}）`;
  }

  function gatewayStatusDetail(raw, fallback) {
    const text = gatewaySafeText(raw, "");
    if (!text || !/[\u4e00-\u9fff]/.test(text)) {
      return fallback;
    }
    return text;
  }

  function updateGatewayUi() {
    const camera = selectedCamera();
    const key = state.selectedKey;
    const status = camera && state.gatewayKey === key ? state.gateway : null;
    const busy = camera ? state.gatewayBusy : null;
    const blockedReason = gatewayBlockedReason(camera);
    const canStartBase = canGateway(camera);
    const rawPhase = status && typeof status.phase === "string" ? status.phase : "";
    const phase = rawPhase || (status && status.running ? "running" : "stopped");
    const phaseKnown = ["stopped", "starting", "running", "stopping", "failed"].includes(phase);
    const available = Boolean(status && status.available === true);
    const enabled = Boolean(status && status.enabled === true);
    const starting = phase === "starting";
    const stopping = phase === "stopping";
    const running = Boolean(
      status && (phase === "running" || (status.running && !starting && !stopping && phase !== "failed")),
    );

    let badgeText = "未选择";
    let badgeTone = "neutral";
    let detail = blockedReason;

    if (camera) {
      if (busy === "start") {
        badgeText = "启动中";
        badgeTone = "warn";
        detail = "正在启动本机 FFmpeg 转码输出…";
      } else if (busy === "stop") {
        badgeText = "停止中";
        badgeTone = "warn";
        detail = "正在停止转码输出…";
      } else if (busy === "rtmp" || busy === "rtsp") {
        if (running) {
          badgeText = "运行中";
          badgeTone = "ok";
          detail = "正在获取分享地址并写入剪贴板…";
        } else {
          badgeText = "启动中";
          badgeTone = "warn";
          detail = "正在启动转码并获取分享地址…";
        }
      } else if (state.gatewayError) {
        badgeText = "状态异常";
        badgeTone = "error";
        detail = state.gatewayError;
      } else if (!status) {
        badgeText = "检查中";
        badgeTone = "info";
        detail = "正在检查转码输出状态…";
      } else if (!enabled) {
        badgeText = "未启用";
        badgeTone = "warn";
        detail = gatewayStatusDetail(status.lastError, "转码输出未在配置中启用");
      } else if (!available) {
        badgeText = "不可用";
        badgeTone = "warn";
        detail = gatewayStatusDetail(
          status.lastError,
          "当前环境未启用转码输出，请确认本机已安装 FFmpeg 并可在命令行调用",
        );
      } else if (!phaseKnown) {
        badgeText = "状态未知";
        badgeTone = "warn";
        detail = "转码输出返回了无法识别的状态";
      } else if (starting) {
        badgeText = "启动中";
        badgeTone = "warn";
        detail = "正在启动本机 FFmpeg 转码输出…";
      } else if (stopping) {
        badgeText = "停止中";
        badgeTone = "warn";
        detail = "正在停止转码输出…";
      } else if (phase === "failed") {
        badgeText = "运行失败";
        badgeTone = "error";
        detail = gatewayStatusDetail(status.lastError, "转码输出异常，请检查 FFmpeg 与本机服务日志");
      } else if (running) {
        badgeText = "运行中";
        badgeTone = "ok";
        const parts = [
          `RTMP ${status.rtmpReady ? "就绪" : "未就绪"}`,
          `RTSP ${status.rtspReady ? "就绪" : "未就绪"}`,
        ];
        const clients = Number(status.clients);
        if (Number.isFinite(clients)) {
          parts.push(`${Math.max(0, Math.trunc(clients))} 个客户端`);
        }
        if (!canStartBase) {
          parts.push(blockedReason);
        }
        detail = parts.join(" · ");
      } else {
        if (canStartBase) {
          badgeText = "已停止";
          badgeTone = "neutral";
          detail = "点击“启动转码”，或直接复制地址自动启动";
        } else {
          badgeText = "不可用";
          badgeTone = "warn";
          detail = blockedReason;
        }
      }
    }

    els.gatewayStatusBadge.textContent = badgeText;
    els.gatewayStatusBadge.className = `status-pill ${badgeTone}`;
    els.gatewayDetailText.textContent = detail;

    const statusReady = Boolean(status && available && enabled && phaseKnown);
    const idleAllowed = Boolean(statusReady && !running && !starting && !stopping && !busy);
    const copyAllowed = Boolean(
      statusReady && !starting && !stopping && !busy && (running || canStartBase),
    );
    const stopAllowed = Boolean(status && !busy && (running || starting));
    els.gatewayStartBtn.disabled = !(idleAllowed && canStartBase);
    els.gatewayStopBtn.disabled = !stopAllowed;
    els.gatewayCopyRtmpBtn.disabled = !copyAllowed;
    els.gatewayCopyRtspBtn.disabled = !copyAllowed;

    const showStartingLabel =
      busy === "start" || starting || ((busy === "rtmp" || busy === "rtsp") && !running);
    els.gatewayStartBtn.textContent = showStartingLabel ? "启动中…" : "启动转码";
    els.gatewayStopBtn.textContent = busy === "stop" || stopping ? "停止中…" : "停止转码";
    els.gatewayCopyRtmpBtn.textContent =
      busy === "rtmp" ? (running ? "复制中…" : "启动中…") : "复制 RTMP";
    els.gatewayCopyRtspBtn.textContent =
      busy === "rtsp" ? (running ? "复制中…" : "启动中…") : "复制 RTSP";
  }

  async function refreshGatewayStatus(camera, options = {}) {
    const current = selectedCamera();
    if (!camera || !current || cameraKey(current) !== cameraKey(camera)) {
      updateGatewayUi();
      return;
    }
    const key = cameraKey(camera);
    if (state.gatewayKey !== key) {
      resetGatewayState(key);
    }
    if (options.silent && state.gatewayLoading) {
      return;
    }
    const requestId = ++state.gatewayRequestId;
    if (!state.gateway) {
      state.gatewayLoading = true;
      state.gatewayError = "";
      updateGatewayUi();
    }
    try {
      const payload = await api(cameraApiPath(camera, "/gateway/status"));
      if (requestId !== state.gatewayRequestId || state.selectedKey !== key) {
        return;
      }
      state.gatewayLoading = false;
      state.gatewayKey = key;
      state.gateway = payload.gateway && typeof payload.gateway === "object" ? payload.gateway : null;
      state.gatewayError = state.gateway ? "" : "转码输出状态响应无效";
      updateGatewayUi();
    } catch (error) {
      if (error.status === 401) {
        return;
      }
      if (requestId !== state.gatewayRequestId || state.selectedKey !== key) {
        return;
      }
      state.gatewayLoading = false;
      if (options.silent && state.gateway) {
        updateGatewayUi();
        return;
      }
      state.gateway = null;
      state.gatewayError = "无法获取转码输出状态，请稍后重试";
      updateGatewayUi();
    }
  }

  async function startGateway() {
    const camera = selectedCamera();
    if (!camera || state.gatewayBusy) {
      return;
    }
    const key = state.selectedKey;
    const blocked = gatewayBlockedReason(camera);
    if (blocked) {
      showToast(blocked, "error");
      return;
    }
    const status = state.gateway && state.gatewayKey === key ? state.gateway : null;
    if (!status) {
      showToast("尚未获取到转码输出状态，请稍后再试", "error");
      return;
    }
    if (status.enabled !== true) {
      showToast("转码输出未在配置中启用", "error");
      return;
    }
    if (status.available !== true) {
      showToast("当前环境未启用转码输出，请确认本机已安装 FFmpeg", "error");
      return;
    }
    const phase = typeof status.phase === "string" ? status.phase : status.running ? "running" : "stopped";
    if (status.running || phase === "running" || phase === "starting" || phase === "stopping") {
      return;
    }

    state.gatewayBusy = "start";
    updateGatewayUi();
    try {
      const payload = await api(cameraApiPath(camera, "/gateway/start"), {
        method: "POST",
        body: {},
      });
      if (state.selectedKey !== key) {
        return;
      }
      if (payload.gateway && typeof payload.gateway === "object") {
        state.gateway = payload.gateway;
        state.gatewayKey = key;
        state.gatewayRequestId += 1;
        state.gatewayError = "";
      }
      if (payload.gateway && payload.gateway.phase === "failed") {
        const message = gatewayErrorMessage(
          { message: payload.gateway.lastError },
          "启动转码失败，请检查 FFmpeg 与本机服务日志",
        );
        showToast(message, "error");
        addLog(`${camera.name} 的转码输出启动失败。`, "error");
      } else if (payload.gateway && payload.gateway.phase === "starting") {
        showToast("转码输出正在启动");
        addLog(`正在启动 ${camera.name} 的 RTMP / RTSP 转码输出。`, "success");
      } else {
        showToast("转码输出已启动");
        addLog(`已启动 ${camera.name} 的 RTMP / RTSP 转码输出。`, "success");
      }
    } catch (error) {
      if (error.status !== 401 && state.selectedKey === key) {
        const message = gatewayErrorMessage(error, "启动转码失败，请检查 FFmpeg 与本机服务日志");
        showToast(message, "error");
        addLog(`${camera.name} 的转码输出启动失败。`, "error");
        refreshGatewayStatus(camera, { silent: true });
      }
    } finally {
      if (state.selectedKey === key && state.gatewayBusy === "start") {
        state.gatewayBusy = null;
        updateGatewayUi();
      }
    }
  }

  async function stopGateway() {
    const camera = selectedCamera();
    if (!camera || state.gatewayBusy) {
      return;
    }
    const key = state.selectedKey;
    const status = state.gateway && state.gatewayKey === key ? state.gateway : null;
    if (!status) {
      showToast("尚未获取到转码输出状态，请稍后再试", "error");
      return;
    }

    state.gatewayBusy = "stop";
    updateGatewayUi();
    try {
      const payload = await api(cameraApiPath(camera, "/gateway/stop"), {
        method: "POST",
        body: {},
      });
      if (state.selectedKey !== key) {
        return;
      }
      if (payload.gateway && typeof payload.gateway === "object") {
        state.gateway = payload.gateway;
        state.gatewayKey = key;
        state.gatewayRequestId += 1;
        state.gatewayError = "";
      }
      showToast(payload.stopped === true ? "转码输出已停止" : "已发送停止请求");
      addLog(`已停止 ${camera.name} 的 RTMP / RTSP 转码输出。`, "success");
    } catch (error) {
      if (error.status !== 401 && state.selectedKey === key) {
        const message = gatewayErrorMessage(error, "停止转码失败，请稍后重试");
        showToast(message, "error");
        addLog(`${camera.name} 的转码输出停止失败。`, "error");
        refreshGatewayStatus(camera, { silent: true });
      }
    } finally {
      if (state.selectedKey === key && state.gatewayBusy === "stop") {
        state.gatewayBusy = null;
        updateGatewayUi();
      }
    }
  }

  async function copyGatewayAddress(kind) {
    const camera = selectedCamera();
    if (!camera || state.gatewayBusy) {
      return;
    }
    const key = state.selectedKey;
    const label = kind === "rtmp" ? "RTMP" : "RTSP";
    const field = kind === "rtmp" ? "rtmpUrl" : "rtspUrl";
    const status = state.gateway && state.gatewayKey === key ? state.gateway : null;
    if (!status) {
      showToast("尚未获取到转码输出状态，请稍后再试", "error");
      return;
    }
    if (status.enabled !== true) {
      showToast("转码输出未在配置中启用", "error");
      return;
    }
    if (status.available !== true) {
      showToast("当前环境未启用转码输出，请确认本机已安装 FFmpeg", "error");
      return;
    }
    const rawPhase = typeof status.phase === "string" ? status.phase : status.running ? "running" : "stopped";
    const running = Boolean(status.running || rawPhase === "running");
    if (rawPhase === "starting" || rawPhase === "stopping") {
      return;
    }
    const blocked = gatewayBlockedReason(camera);
    if (!running && blocked) {
      showToast(blocked, "error");
      return;
    }

    state.gatewayBusy = kind;
    updateGatewayUi();
    try {
      if (!running) {
        const startPayload = await api(cameraApiPath(camera, "/gateway/start"), {
          method: "POST",
          body: {},
        });
        if (state.selectedKey !== key) {
          return;
        }
        if (startPayload.gateway && typeof startPayload.gateway === "object") {
          state.gateway = startPayload.gateway;
          state.gatewayKey = key;
          state.gatewayRequestId += 1;
          state.gatewayError = "";
          updateGatewayUi();
        }
        if (startPayload.gateway && startPayload.gateway.phase === "failed") {
          throw new ApiError(
            gatewayErrorMessage(
              { message: startPayload.gateway.lastError },
              "启动转码失败，请检查 FFmpeg 与本机服务日志",
            ),
            502,
            "gateway_failed",
          );
        }
      }

      const sharePayload = await api(cameraApiPath(camera, "/gateway/share"), {
        method: "POST",
        body: {},
      });
      if (state.selectedKey !== key) {
        return;
      }
      if (sharePayload.gateway && typeof sharePayload.gateway === "object") {
        state.gateway = sharePayload.gateway;
        state.gatewayKey = key;
        state.gatewayRequestId += 1;
        state.gatewayError = "";
        updateGatewayUi();
      }
      const shareUrl = sharePayload[field];
      if (typeof shareUrl !== "string" || !shareUrl.trim()) {
        throw new ApiError(`未获取到可复制的 ${label} 地址`, 502, "missing_share_url");
      }
      try {
        await writeClipboardText(shareUrl);
      } catch (_error) {
        throw new ApiError("无法写入剪贴板，请检查浏览器权限后重试", 0, "clipboard_failed");
      }
      const runningNow = Boolean(sharePayload.running);
      showToast(`${label} 地址已复制${runningNow ? "" : "（转码正在启动，请稍候连接）"}`);
      addLog(`已复制 ${camera.name} 的 ${label} 分享地址。`, "success");
    } catch (error) {
      if (error.status !== 401 && state.selectedKey === key) {
        const action = running ? `复制 ${label} 地址失败` : `启动转码或复制 ${label} 地址失败`;
        const message = gatewayErrorMessage(error, `${action}，请检查 FFmpeg 与本机服务日志`);
        showToast(message, "error");
        addLog(`${camera.name}：${action}。`, "error");
        refreshGatewayStatus(camera, { silent: true });
      }
    } finally {
      if (state.selectedKey === key && state.gatewayBusy === kind) {
        state.gatewayBusy = null;
        updateGatewayUi();
      }
    }
  }

  function syncMuteButton() {
    const muted = els.liveVideo.muted || els.liveVideo.volume === 0;
    els.muteBtn.textContent = muted ? "静音中" : "有声";
    els.muteBtn.setAttribute("aria-label", muted ? "取消静音" : "静音");
  }

  async function toggleFullscreen() {
    try {
      if (document.fullscreenElement) {
        await document.exitFullscreen();
      } else {
        await els.playerFrame.requestFullscreen();
      }
    } catch (_error) {
      addLog("浏览器拒绝进入全屏。", "error");
    }
  }

  const ACCOUNT_FETCH_SCRIPT = `(() => {
  const aliases = {
    token: ["token", "authorizationtoken", "authtoken"],
    phone: ["phone", "userid", "mobile", "phonenumber"],
    deviceId: ["deviceid"]
  };
  const lookup = {};
  Object.entries(aliases).forEach(([field, names]) => {
    names.forEach((name) => {
      lookup[name] = field;
    });
  });
  const normalizeKey = (key) => String(key).toLowerCase().replace(/[^a-z0-9]/g, "");
  const clean = (value) => String(value ?? "").trim().replace(/^['"]|['"]$/g, "");
  const result = {};
  const assign = (field, rawValue) => {
    if (!field || result[field] || (typeof rawValue !== "string" && typeof rawValue !== "number")) {
      return;
    }
    const value = clean(rawValue);
    if (value) {
      result[field] = value;
    }
  };
  const visit = (value, depth) => {
    if (value === null || value === undefined || depth > 4) {
      return;
    }
    if (typeof value === "string") {
      const trimmed = value.trim();
      if (trimmed.startsWith("{") || trimmed.startsWith("[")) {
        try {
          visit(JSON.parse(trimmed), depth + 1);
        } catch (_) {}
      }
      return;
    }
    if (typeof value !== "object") {
      return;
    }
    Object.keys(value).forEach((key) => {
      const field = lookup[normalizeKey(key)];
      const nested = value[key];
      assign(field, nested);
      if (nested && typeof nested === "object") {
        visit(nested, depth + 1);
      } else if (typeof nested === "string") {
        visit(nested, depth + 1);
      }
    });
  };
  ["sessionStorage", "localStorage"].forEach((storageName) => {
    try {
      const storage = window[storageName];
      for (let index = 0; index < storage.length; index += 1) {
        const key = storage.key(index);
        const value = storage.getItem(key);
        assign(lookup[normalizeKey(key)], value);
        visit(value, 0);
      }
    } catch (_) {}
  });
  const cookie = typeof document !== "undefined" ? clean(document.cookie) : "";
  if (cookie) {
    result.cookie = cookie;
  }
  const output = JSON.stringify(result);
  console.log(output);
  try {
    if (typeof copy === "function") {
      copy(output);
      console.log("已复制到剪贴板；若未复制，请手动复制上面的 JSON。");
    } else {
      console.log("请手动复制上面的 JSON。");
    }
  } catch (_) {
    console.log("自动复制失败，请手动复制上面的 JSON。");
  }
})();`;

  const ACCOUNT_IMPORT_ALIASES = {
    token: ["token", "authorizationtoken", "authtoken"],
    phone: ["phone", "userid", "mobile", "phonenumber"],
    deviceid: ["deviceid"],
    cookie: ["cookie", "cookies"],
  };

  function setAccountImportStatus(message = "", tone = "") {
    els.accountImportStatus.textContent = message;
    els.accountImportStatus.className = `import-status ${tone}`.trim();
  }

  function resetAccountImportState(clearSecrets = false) {
    els.accountImportInput.value = "";
    setAccountImportStatus();
    if (clearSecrets) {
      els.accountTokenInput.value = "";
      els.accountCookieInput.value = "";
      els.clearCookieInput.checked = false;
    }
  }

  async function writeClipboardText(text) {
    if (navigator.clipboard && window.isSecureContext) {
      await navigator.clipboard.writeText(text);
      return;
    }
    const helper = createElement("textarea");
    helper.value = text;
    helper.setAttribute("readonly", "");
    helper.hidden = true;
    document.body.append(helper);
    helper.select();
    let copied = false;
    try {
      copied = document.execCommand("copy");
    } finally {
      helper.remove();
    }
    if (!copied) {
      throw new Error("clipboard_unavailable");
    }
  }

  async function copyAccountFetchScript() {
    try {
      await writeClipboardText(ACCOUNT_FETCH_SCRIPT);
      setAccountImportStatus(
        "获取代码已复制，请到移动看家网页的 Console 粘贴执行。",
        "success",
      );
    } catch (_error) {
      setAccountImportStatus("复制失败，请在代码框内手动选择并复制。", "error");
    }
  }

  function accountFieldForImportKey(rawKey) {
    const normalized = String(rawKey).toLowerCase().replace(/[_\-\s]/g, "");
    for (const [field, aliases] of Object.entries(ACCOUNT_IMPORT_ALIASES)) {
      if (aliases.includes(normalized)) {
        return field;
      }
    }
    return "";
  }

  function normalizeImportedValue(value) {
    if (typeof value !== "string" && typeof value !== "number") {
      return "";
    }
    return String(value).trim().replace(/^['"]|['"]$/g, "").trim();
  }

  function extractAccountFields(text) {
    const source = String(text || "").trim();
    const found = {};
    if (!source) {
      return found;
    }

    const assign = (field, rawValue) => {
      if (!field || found[field]) {
        return;
      }
      const value = normalizeImportedValue(rawValue);
      if (value) {
        found[field] = value;
      }
    };

    const visit = (value, depth = 0) => {
      if (value === null || value === undefined || depth > 5) {
        return;
      }
      if (typeof value === "string") {
        const trimmed = value.trim();
        if (trimmed.startsWith("{") || trimmed.startsWith("[")) {
          try {
            visit(JSON.parse(trimmed), depth + 1);
          } catch (_error) {
            // Not a nested JSON value.
          }
        }
        return;
      }
      if (Array.isArray(value)) {
        value.forEach((item) => visit(item, depth + 1));
        return;
      }
      if (typeof value !== "object") {
        return;
      }
      for (const [rawKey, rawValue] of Object.entries(value)) {
        const field = accountFieldForImportKey(rawKey);
        assign(field, rawValue);
        if (rawValue && typeof rawValue === "object") {
          visit(rawValue, depth + 1);
        } else if (typeof rawValue === "string") {
          visit(rawValue, depth + 1);
        }
      }
    };

    try {
      visit(JSON.parse(source));
    } catch (_error) {
      // Fall through to key/value parsing.
    }

    const patterns = {
      token:
        /(?:^|[\s,{;"'])(?:authorization[_-]?token|auth[_-]?token|token)["']?\s*[:=]\s*(?:"([^"\r\n]+)"|'([^'\r\n]+)'|([^"'\s,;}]+))/im,
      phone:
        /(?:^|[\s,{;"'])(?:phone|user[_-]?id|mobile|phone[_-]?number)["']?\s*[:=]\s*(?:"([^"\r\n]+)"|'([^'\r\n]+)'|(\+?\d[\d\s-]{4,20}\d))/im,
      deviceid:
        /(?:^|[\s,{;"'])(?:device[_-]?id)["']?\s*[:=]\s*(?:"([^"\r\n]+)"|'([^'\r\n]+)'|([A-Za-z0-9._:-]{4,256}))/im,
      cookie:
        /(?:^|[\r\n])\s*["']?(?:cookie|cookies)["']?\s*[:=]\s*(?:"([^"\r\n]+)"|'([^'\r\n]+)'|([^\r\n]+))/im,
    };

    for (const [field, pattern] of Object.entries(patterns)) {
      if (found[field]) {
        continue;
      }
      const match = source.match(pattern);
      if (match) {
        assign(field, match[1] || match[2] || match[3] || "");
      }
    }

    if (found.phone) {
      found.phone = found.phone.replace(/[\s-]/g, "");
      if (!found.phone) {
        delete found.phone;
      }
    }

    if (Object.keys(found).length === 0) {
      const uuid = source.match(
        /\b[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\b/i,
      );
      const hexToken = source.match(/\b[a-f0-9]{32}\b/i);
      const rawPhone = source.match(/^\+?\d{7,15}$/);
      if (hexToken) {
        found.token = hexToken[0];
      }
      if (uuid) {
        found.deviceid = uuid[0];
      }
      if (rawPhone) {
        found.phone = rawPhone[0];
      }
    }

    return found;
  }

  function parseAccountImport() {
    const source = els.accountImportInput.value.trim();
    if (!source) {
      setAccountImportStatus("请先粘贴控制台输出的 JSON 或键值文本。", "error");
      els.accountImportInput.focus();
      return false;
    }

    const fields = extractAccountFields(source);
    const labels = [];
    if (fields.token) {
      els.accountTokenInput.value = fields.token;
      labels.push("token");
    }
    if (fields.phone) {
      els.accountPhoneInput.value = fields.phone;
      labels.push("phone");
    }
    if (fields.deviceid) {
      els.accountDeviceIdInput.value = fields.deviceid;
      labels.push("deviceId");
    }
    if (fields.cookie) {
      els.accountCookieInput.value = fields.cookie;
      els.clearCookieInput.checked = false;
      labels.push("Cookie");
    }

    if (labels.length === 0) {
      setAccountImportStatus(
        "未识别到 token、phone、deviceId 或 Cookie，请检查粘贴内容。",
        "error",
      );
      els.accountImportInput.focus();
      return false;
    }

    const editing = Boolean(els.accountEditingId.value.trim());
    if (!editing && !els.accountLabelInput.value.trim() && fields.phone) {
      const digits = fields.phone.replace(/\D/g, "");
      if (digits.length >= 4) {
        els.accountLabelInput.value = `移动看家 ${digits.slice(-4)}`;
      }
    }

    setAccountImportStatus(`已回填：${labels.join("、")}`, "success");
    return true;
  }

  async function importAccountFromClipboard() {
    setAccountImportStatus("正在读取剪贴板…");
    try {
      if (!navigator.clipboard || typeof navigator.clipboard.readText !== "function") {
        throw new Error("clipboard_unavailable");
      }
      const text = await navigator.clipboard.readText();
      els.accountImportInput.value = text;
      if (!text.trim()) {
        setAccountImportStatus("剪贴板为空，请先复制 Console 输出。", "error");
        els.accountImportInput.focus();
        return;
      }
      parseAccountImport();
    } catch (_error) {
      setAccountImportStatus(
        "无法读取剪贴板，请在下方输入框粘贴后点击“解析并回填”。",
        "error",
      );
      els.accountImportInput.focus();
    }
  }

  function openAccountDialog(account = null) {
    const editing = Boolean(account);
    els.accountDialogTitle.textContent = editing ? "编辑账号" : "添加账号";
    els.accountEditingId.value = editing ? account.id : "";
    els.accountIdInput.value = editing ? account.id : "";
    els.accountIdInput.disabled = editing;
    els.accountLabelInput.value = editing ? account.label : "";
    els.accountPhoneInput.value = "";
    els.accountDeviceIdInput.value = "";
    els.accountTokenInput.value = "";
    els.accountCookieInput.value = "";
    els.accountQuickImport.open = !editing;
    resetAccountImportState();
    els.accountPhoneInput.required = !editing;
    els.accountDeviceIdInput.required = !editing;
    els.accountTokenInput.required = !editing;
    els.accountPhoneInput.placeholder = editing
      ? "留空保持当前手机号"
      : "原网页 sessionStorage.phone";
    els.accountDeviceIdInput.placeholder = editing
      ? "留空保持当前 deviceId"
      : "原网页 sessionStorage.deviceId";
    els.accountTokenInput.placeholder = editing
      ? "留空保持当前网页 Token"
      : "原网页 sessionStorage.token（只写，不回显）";
    els.accountCookieInput.placeholder = editing
      ? "留空保持当前 Cookie（只写，不回显）"
      : "可选的 Cookie 请求头内容（只写，不回显）";
    els.accountSecretHint.hidden = !editing;
    els.clearCookieRow.hidden = !editing || !account.hasCookie;
    els.clearCookieInput.checked = false;
    els.accountEnabledInput.checked = editing ? account.enabled : true;
    els.accountFormError.hidden = true;
    els.accountFormError.textContent = "";
    els.accountSubmitBtn.disabled = false;
    els.accountSubmitBtn.textContent = editing ? "保存修改" : "保存账号";
    els.accountDialog.showModal();
    window.setTimeout(() => {
      els.accountLabelInput.focus();
    }, 20);
  }

  function closeAccountDialog() {
    resetAccountImportState(true);
    if (els.accountDialog.open) {
      els.accountDialog.close();
    }
  }

  async function submitAccountForm(event) {
    event.preventDefault();
    if (!els.accountForm.reportValidity()) {
      return;
    }
    els.accountFormError.hidden = true;
    const editingId = els.accountEditingId.value.trim();
    const editing = Boolean(editingId);
    let payload;
    if (editing) {
      payload = {
        label: els.accountLabelInput.value.trim(),
        enabled: els.accountEnabledInput.checked,
      };
      if (els.accountPhoneInput.value.trim()) {
        payload.phone = els.accountPhoneInput.value.trim();
      }
      if (els.accountDeviceIdInput.value.trim()) {
        payload.deviceId = els.accountDeviceIdInput.value.trim();
      }
      if (els.accountTokenInput.value.trim()) {
        payload.token = els.accountTokenInput.value.trim();
      }
      if (els.clearCookieInput.checked) {
        payload.clearCookie = true;
      } else if (els.accountCookieInput.value.trim()) {
        payload.cookie = els.accountCookieInput.value.trim();
      }
    } else {
      payload = {
        label: els.accountLabelInput.value.trim(),
        phone: els.accountPhoneInput.value.trim(),
        deviceId: els.accountDeviceIdInput.value.trim(),
        token: els.accountTokenInput.value.trim(),
        cookie: els.accountCookieInput.value.trim(),
        enabled: els.accountEnabledInput.checked,
      };
      if (els.accountIdInput.value.trim()) {
        payload.id = els.accountIdInput.value.trim();
      }
    }

    els.accountSubmitBtn.disabled = true;
    els.accountSubmitBtn.textContent = "保存中…";
    try {
      if (editing) {
        await api(`/api/accounts/${encodeURIComponent(editingId)}`, {
          method: "PUT",
          body: payload,
        });
        addLog(`账号“${payload.label}”已更新。`, "success");
      } else {
        const response = await api("/api/accounts", {
          method: "POST",
          body: payload,
        });
        addLog(`账号“${response.account?.label || payload.label}”已添加。`, "success");
      }
      closeAccountDialog();
      await loadAll();
      if (hasPendingRefreshes()) {
        scheduleAccountPoll(500);
      }
    } catch (error) {
      if (error.status !== 401) {
        els.accountFormError.textContent = error.message;
        els.accountFormError.hidden = false;
      }
    } finally {
      els.accountSubmitBtn.disabled = false;
      els.accountSubmitBtn.textContent = editing ? "保存修改" : "保存账号";
    }
  }

  async function deleteAccount(account) {
    const confirmed = window.confirm(
      `确定删除账号“${account.label}”及其本地配置吗？\n云端摄像头和账号本身不会被删除。`,
    );
    if (!confirmed) {
      return;
    }
    try {
      await api(`/api/accounts/${encodeURIComponent(account.id)}`, { method: "DELETE" });
      addLog(`账号“${account.label}”已删除。`);
      await loadAll();
    } catch (error) {
      if (error.status !== 401) {
        addLog(`删除账号失败：${error.message}`, "error");
        showToast(error.message, "error");
      }
    }
  }

  async function refreshAccount(accountId, button = null) {
    if (button) {
      button.disabled = true;
      button.textContent = "刷新中…";
    }
    addLog(`正在刷新账号 ${accountId}…`);
    try {
      const payload = await api(`/api/accounts/${encodeURIComponent(accountId)}/refresh`, {
        method: "POST",
        body: {},
      });
      addLog(`账号 ${accountId} 刷新完成：${payload.cameras?.length || 0} 台设备。`, "success");
    } catch (error) {
      if (error.status !== 401) {
        addLog(`账号 ${accountId} 刷新失败：${error.message}`, "error");
        showToast(error.message, "error");
      }
    } finally {
      if (button) {
        button.disabled = false;
        button.textContent = "刷新";
      }
      await loadAll().catch(() => {});
    }
  }

  async function refreshAll() {
    els.refreshAllBtn.disabled = true;
    els.refreshAllBtn.textContent = "正在刷新…";
    addLog("正在刷新全部账号…");
    try {
      const payload = await api("/api/refresh", { method: "POST", body: {} });
      const results = payload.results || [];
      const ok = results.filter((item) => item.ok).length;
      addLog(`全部账号刷新完成：${ok}/${results.length} 成功。`, "success");
      for (const item of results.filter((entry) => !entry.ok)) {
        addLog(`账号 ${item.accountId} 刷新失败：${item.message || "未知错误"}`, "error");
      }
    } catch (error) {
      if (error.status !== 401) {
        addLog(`刷新全部账号失败：${error.message}`, "error");
        showToast(error.message, "error");
      }
    } finally {
      els.refreshAllBtn.disabled = false;
      els.refreshAllBtn.textContent = "刷新全部摄像头";
      await loadAll().catch(() => {});
    }
  }

  function openCameraDialog() {
    const camera = selectedCamera();
    if (!camera) {
      return;
    }
    els.cameraEditingKey.value = cameraKey(camera);
    els.cameraDialogIdentity.textContent = `${camera.accountLabel} · ${camera.macId} · 上游名称：${camera.upstreamName}`;
    els.cameraNameInput.value = camera.name;
    els.cameraEnabledInput.checked = camera.enabled;
    els.cameraResetBtn.disabled = !camera.customName && camera.enabled;
    els.cameraFormError.hidden = true;
    els.cameraFormError.textContent = "";
    els.cameraSubmitBtn.disabled = false;
    els.cameraSubmitBtn.textContent = "保存";
    els.cameraDialog.showModal();
    window.setTimeout(() => els.cameraNameInput.focus(), 20);
  }

  function closeCameraDialog() {
    if (els.cameraDialog.open) {
      els.cameraDialog.close();
    }
  }

  function dialogCamera() {
    const key = els.cameraEditingKey.value;
    return state.cameras.find((camera) => cameraKey(camera) === key) || null;
  }

  async function submitCameraForm(event) {
    event.preventDefault();
    if (!els.cameraForm.reportValidity()) {
      return;
    }
    const camera = dialogCamera();
    if (!camera) {
      closeCameraDialog();
      return;
    }
    const enabled = els.cameraEnabledInput.checked;
    if (!enabled && state.selectedKey === cameraKey(camera) && state.ptzActiveDirection) {
      await finishPtz("停用摄像头", { forceFallback: true });
    }
    els.cameraSubmitBtn.disabled = true;
    els.cameraSubmitBtn.textContent = "保存中…";
    try {
      await api(cameraApiPath(camera, ""), {
        method: "PATCH",
        body: {
          name: els.cameraNameInput.value.trim(),
          enabled,
        },
      });
      if (!enabled && state.selectedKey === cameraKey(camera)) {
        state.streamStoppedKeys.add(state.selectedKey);
        cancelPlaybackRetry();
        destroyPlayer();
      }
      closeCameraDialog();
      addLog(`摄像头“${els.cameraNameInput.value.trim()}”设置已保存。`, "success");
      await loadAll();
    } catch (error) {
      if (error.status !== 401) {
        els.cameraFormError.textContent = error.message;
        els.cameraFormError.hidden = false;
      }
    } finally {
      els.cameraSubmitBtn.disabled = false;
      els.cameraSubmitBtn.textContent = "保存";
    }
  }

  async function resetCameraOverride() {
    const camera = dialogCamera();
    if (!camera) {
      return;
    }
    if (!window.confirm("恢复该摄像头的默认名称和启用状态？")) {
      return;
    }
    els.cameraResetBtn.disabled = true;
    try {
      await api(cameraApiPath(camera, ""), {
        method: "PATCH",
        body: { reset: true },
      });
      closeCameraDialog();
      addLog(`摄像头 ${camera.macId} 已恢复默认设置。`);
      await loadAll();
    } catch (error) {
      if (error.status !== 401) {
        els.cameraFormError.textContent = error.message;
        els.cameraFormError.hidden = false;
      }
    } finally {
      els.cameraResetBtn.disabled = false;
    }
  }

  function beginPtz(direction, pointerId = null) {
    if (state.ptzActiveDirection || state.ptzBusy || state.ptzStopPromise) {
      return;
    }
    const camera = selectedCamera();
    if (!canPtz(camera)) {
      showToast(ptzBlockedReason(camera) || "当前无法控制云台", "error");
      return;
    }
    const speed = Number(els.ptzSpeed.value) || 5;
    state.ptzActiveDirection = direction;
    state.ptzPointerId = pointerId;
    state.ptzLastDirection = direction;
    state.ptzBusy = true;
    if (state.ptzAutoTimer) {
      window.clearTimeout(state.ptzAutoTimer);
    }
    state.ptzAutoTimer = window.setTimeout(() => {
      state.ptzAutoTimer = null;
      if (state.ptzActiveDirection === direction) {
        finishPtz("达到单次 3 秒上限");
      }
    }, 3050);
    updatePtzUi();
    addLog(`云台向 ${directionLabel(direction)} 移动（速度 ${speed}）…`);

    const request = api(cameraApiPath(camera, "/ptz/start"), {
      method: "POST",
      body: { direction, speed, durationMs: 3000 },
    });
    const settled = request
      .then((payload) => {
        if (state.ptzActiveDirection === direction) {
          addLog(
            `云台启动成功：${payload.move?.direction || direction} · 速度 ${payload.move?.speed || speed}，最长 ${payload.move?.maxHoldMs || 3000} ms。`,
            "success",
          );
        }
      })
      .catch((error) => {
        if (error.status !== 401) {
          addLog(`云台启动失败：${error.message}`, "error");
          showToast(error.message, "error");
        }
        if (state.ptzActiveDirection === direction) {
          state.ptzActiveDirection = null;
          state.ptzPointerId = null;
          if (state.ptzAutoTimer) {
            window.clearTimeout(state.ptzAutoTimer);
            state.ptzAutoTimer = null;
          }
        }
      })
      .finally(() => {
        if (!state.ptzStopPromise) {
          state.ptzBusy = false;
          updatePtzUi();
        }
      });
    state.ptzStartPromise = settled;
  }

  function directionLabel(direction) {
    return { up: "上", down: "下", left: "左", right: "右" }[direction] || direction;
  }

  function finishPtz(reason, options = {}) {
    const activeDirection = state.ptzActiveDirection;
    const forceFallback = Boolean(options.forceFallback);
    if (!activeDirection && !forceFallback) {
      return Promise.resolve();
    }
    if (state.ptzStopPromise) {
      return state.ptzStopPromise;
    }
    const camera = selectedCamera();
    if (!camera) {
      state.ptzActiveDirection = null;
      state.ptzPointerId = null;
      state.ptzBusy = false;
      updatePtzUi();
      return Promise.resolve();
    }
    const direction = activeDirection || state.ptzLastDirection || "up";
    const speed = Number(els.ptzSpeed.value) || 5;
    if (state.ptzAutoTimer) {
      window.clearTimeout(state.ptzAutoTimer);
      state.ptzAutoTimer = null;
    }
    const startPromise = state.ptzStartPromise || Promise.resolve();
    state.ptzBusy = true;
    updatePtzUi();

    const run = async () => {
      try {
        await startPromise;
      } catch (_error) {
        // The start request handles its own UI error; still send the stop below.
      }
      if (
        activeDirection &&
        state.ptzActiveDirection &&
        state.ptzActiveDirection !== activeDirection
      ) {
        state.ptzStopPromise = null;
        state.ptzBusy = false;
        updatePtzUi();
        return;
      }
      try {
        await api(cameraApiPath(camera, "/ptz/stop"), {
          method: "POST",
          body: { direction, speed },
          keepalive: Boolean(options.keepalive),
        });
        addLog(`云台已停止（${reason}）。`, "success");
      } catch (error) {
        if (error.status !== 401) {
          addLog(`云台停止请求失败：${error.message}`, "error");
          showToast("云台停止请求失败，服务端将自动重试保护性停止", "error");
        }
      } finally {
        state.ptzActiveDirection = null;
        state.ptzPointerId = null;
        state.ptzLastDirection = direction;
        state.ptzBusy = false;
        state.ptzStartPromise = null;
        state.ptzStopPromise = null;
        updatePtzUi();
      }
    };
    state.ptzStopPromise = run();
    updatePtzUi();
    return state.ptzStopPromise;
  }

  function sendPtzStopBeacon() {
    if (!state.ptzActiveDirection) {
      return;
    }
    const camera = selectedCamera();
    if (!camera) {
      return;
    }
    const payload = JSON.stringify({
      direction: state.ptzActiveDirection,
      speed: Number(els.ptzSpeed.value) || 5,
    });
    const blob = new Blob([payload], { type: "application/json" });
    try {
      navigator.sendBeacon(cameraApiPath(camera, "/ptz/stop"), blob);
    } catch (_error) {
      fetch(cameraApiPath(camera, "/ptz/stop"), {
        method: "POST",
        credentials: "same-origin",
        keepalive: true,
        headers: { "Content-Type": "application/json" },
        body: payload,
      }).catch(() => {});
    }
    state.ptzActiveDirection = null;
    state.ptzPointerId = null;
    if (state.ptzAutoTimer) {
      window.clearTimeout(state.ptzAutoTimer);
      state.ptzAutoTimer = null;
    }
  }

  async function pollSelectedStatus() {
    const camera = selectedCamera();
    if (!camera) {
      return;
    }
    refreshGatewayStatus(camera, { silent: true });
    try {
      const payload = await api(cameraApiPath(camera, "/status"));
      const current = selectedCamera();
      if (!current || cameraKey(current) !== cameraKey(camera)) {
        return;
      }
      current.relay = payload.relay || null;
      current.ptzMoving = Boolean(payload.ptzMoving);
      if (!state.ptzActiveDirection && !state.ptzStopPromise) {
        updatePtzUi();
      }
    } catch (_error) {
      // Status polling is best-effort; explicit actions surface errors.
    }
  }

  async function login(event) {
    event.preventDefault();
    if (!els.loginForm.reportValidity()) {
      return;
    }
    els.loginError.hidden = true;
    els.loginSubmitBtn.disabled = true;
    els.loginSubmitBtn.textContent = "正在登录…";
    try {
      await api("/api/auth/login", {
        method: "POST",
        body: { password: els.loginPasswordInput.value },
        skipAuthRedirect: true,
      });
    } catch (error) {
      els.loginError.textContent =
        error.status === 401 ? "密码不正确，请重试。" : error.message;
      els.loginError.hidden = false;
      els.loginSubmitBtn.disabled = false;
      els.loginSubmitBtn.textContent = "登录控制台";
      return;
    }
    els.loginPasswordInput.value = "";
    showApp();
    startPolling();
    els.loginSubmitBtn.disabled = false;
    els.loginSubmitBtn.textContent = "登录控制台";
    try {
      await loadAll();
      addLog("已登录 CMCamara 本机控制台。", "success");
    } catch (error) {
      if (error.status !== 401) {
        addLog(`加载账号与摄像头失败：${error.message}`, "error");
        showToast(error.message, "error");
      }
    }
  }

  async function logout() {
    if (state.ptzActiveDirection) {
      await finishPtz("退出登录", { forceFallback: true });
    }
    cancelPlaybackRetry();
    destroyPlayer();
    state.playbackInProgress = false;
    stopPolling();
    try {
      await api("/api/auth/logout", {
        method: "POST",
        body: {},
        skipAuthRedirect: true,
      });
    } catch (_error) {
      // Local session state is cleared regardless.
    }
    state.accounts = [];
    state.cameras = [];
    state.status = null;
    state.selectedKey = null;
    resetGatewayState(null);
    updateGatewayUi();
    showLogin();
  }

  function bindEvents() {
    els.loginForm.addEventListener("submit", login);
    els.logoutBtn.addEventListener("click", logout);
    els.addAccountBtn.addEventListener("click", () => openAccountDialog(null));
    els.accountForm.addEventListener("submit", submitAccountForm);
    els.accountCloseBtn.addEventListener("click", closeAccountDialog);
    els.accountCancelBtn.addEventListener("click", closeAccountDialog);
    els.accountCopyScriptBtn.addEventListener("click", copyAccountFetchScript);
    els.accountClipboardImportBtn.addEventListener("click", importAccountFromClipboard);
    els.accountParseImportBtn.addEventListener("click", parseAccountImport);
    els.accountImportInput.addEventListener("paste", () => {
      window.setTimeout(() => {
        if (els.accountImportInput.value.trim()) {
          parseAccountImport();
        }
      }, 0);
    });
    els.accountImportInput.addEventListener("input", () => {
      if (!els.accountImportInput.value.trim()) {
        setAccountImportStatus();
      }
    });
    els.accountDialog.addEventListener("click", (event) => {
      if (event.target === els.accountDialog) {
        closeAccountDialog();
      }
    });
    els.accountDialog.addEventListener("close", () => {
      resetAccountImportState(true);
    });

    els.cameraSearch.addEventListener("input", renderCameras);
    els.accountFilter.addEventListener("change", renderCameras);
    els.refreshAllBtn.addEventListener("click", refreshAll);
    els.editCameraBtn.addEventListener("click", openCameraDialog);
    els.cameraForm.addEventListener("submit", submitCameraForm);
    els.cameraCloseBtn.addEventListener("click", closeCameraDialog);
    els.cameraCancelBtn.addEventListener("click", closeCameraDialog);
    els.cameraResetBtn.addEventListener("click", resetCameraOverride);
    els.cameraDialog.addEventListener("click", (event) => {
      if (event.target === els.cameraDialog) {
        closeCameraDialog();
      }
    });

    els.reconnectBtn.addEventListener("click", reconnectStream);
    els.stopStreamBtn.addEventListener("click", stopStream);
    els.fullscreenBtn.addEventListener("click", toggleFullscreen);
    els.copyStreamPathBtn.addEventListener("click", copyStreamPath);
    els.gatewayStartBtn.addEventListener("click", startGateway);
    els.gatewayStopBtn.addEventListener("click", stopGateway);
    els.gatewayCopyRtmpBtn.addEventListener("click", () => copyGatewayAddress("rtmp"));
    els.gatewayCopyRtspBtn.addEventListener("click", () => copyGatewayAddress("rtsp"));
    els.muteBtn.addEventListener("click", () => {
      els.liveVideo.muted = !els.liveVideo.muted;
      if (!els.liveVideo.muted && els.liveVideo.volume === 0) {
        els.liveVideo.volume = 0.7;
        els.volumeRange.value = "70";
      }
      syncMuteButton();
    });
    els.volumeRange.addEventListener("input", () => {
      const volume = Number(els.volumeRange.value) / 100;
      els.liveVideo.volume = volume;
      els.liveVideo.muted = volume === 0;
      syncMuteButton();
    });
    document.addEventListener("fullscreenchange", () => {
      els.fullscreenBtn.textContent = document.fullscreenElement ? "退出全屏" : "全屏";
    });

    for (const eventName of ["loadedmetadata", "canplay", "playing"]) {
      els.liveVideo.addEventListener(eventName, markPlayerLive);
    }
    els.liveVideo.addEventListener("waiting", () => {
      if (state.player && state.playerLive) {
        setStreamPhase("缓冲中", "warn");
        setPlaybackState("画面缓冲中，本地中继正在持续供流…");
      }
    });
    els.liveVideo.addEventListener("error", () => {
      if (state.player && state.selectedKey === state.playerKey) {
        addLog("浏览器视频元素报告播放错误。", "error");
        schedulePlaybackRetry("视频元素错误");
      }
    });

    els.ptzSpeed.addEventListener("input", () => {
      els.ptzSpeedValue.textContent = els.ptzSpeed.value;
    });
    els.ptzStopBtn.addEventListener("click", () => {
      finishPtz("手动停止", { forceFallback: true });
    });
    for (const button of els.dpadButtons) {
      button.addEventListener("pointerdown", (event) => {
        if (event.button !== undefined && event.button !== 0) {
          return;
        }
        event.preventDefault();
        const direction = button.dataset.direction;
        beginPtz(direction, event.pointerId);
        try {
          button.setPointerCapture(event.pointerId);
        } catch (_error) {
          // Pointer capture is best-effort.
        }
      });
      const release = (event) => {
        if (state.ptzPointerId === null || state.ptzPointerId === event.pointerId) {
          finishPtz("松开按钮");
        }
      };
      button.addEventListener("pointerup", release);
      button.addEventListener("pointercancel", release);
      button.addEventListener("lostpointercapture", release);
      button.addEventListener("contextmenu", (event) => event.preventDefault());
    }
    window.addEventListener("pointerup", (event) => {
      if (state.ptzPointerId !== null && state.ptzPointerId === event.pointerId) {
        finishPtz("松开按钮");
      }
    });
    window.addEventListener("pointercancel", (event) => {
      if (state.ptzPointerId !== null && state.ptzPointerId === event.pointerId) {
        finishPtz("指针取消");
      }
    });

    document.addEventListener("keydown", (event) => {
      if (!state.authenticated || state.showingLogin || event.repeat) {
        return;
      }
      if (isEditableTarget(event.target) || document.querySelector("dialog[open]")) {
        return;
      }
      const direction = {
        ArrowUp: "up",
        ArrowDown: "down",
        ArrowLeft: "left",
        ArrowRight: "right",
      }[event.key];
      if (!direction) {
        return;
      }
      event.preventDefault();
      beginPtz(direction, null);
    });
    document.addEventListener("keyup", (event) => {
      if (!state.authenticated || state.showingLogin || isEditableTarget(event.target)) {
        return;
      }
      const direction = {
        ArrowUp: "up",
        ArrowDown: "down",
        ArrowLeft: "left",
        ArrowRight: "right",
      }[event.key];
      if (direction && state.ptzActiveDirection === direction) {
        event.preventDefault();
        finishPtz("松开方向键");
      }
    });

    window.addEventListener("blur", () => {
      if (state.ptzActiveDirection) {
        finishPtz("窗口失焦");
      }
    });
    document.addEventListener("visibilitychange", () => {
      if (document.hidden && state.ptzActiveDirection) {
        finishPtz("页面隐藏", { keepalive: true });
      }
    });
    window.addEventListener("pagehide", sendPtzStopBeacon);
    window.addEventListener("beforeunload", sendPtzStopBeacon);

    els.clearLogBtn.addEventListener("click", () => {
      els.logList.replaceChildren();
      state.logCount = 0;
    });
  }

  async function init() {
    cacheElements();
    bindEvents();
    els.accountFetchScript.textContent = ACCOUNT_FETCH_SCRIPT;
    syncMuteButton();
    updateGatewayUi();
    els.liveVideo.volume = 0.7;
    els.liveVideo.muted = true;
    showBoot();
    try {
      const session = await api("/api/auth/session", { skipAuthRedirect: true });
      if (session.authenticated) {
        showApp();
        startPolling();
        try {
          await loadAll();
          addLog("已恢复本机会话。", "success");
        } catch (error) {
          if (error.status !== 401) {
            addLog(`恢复会话后加载数据失败：${error.message}`, "error");
            showToast(error.message, "error");
          }
        }
      } else {
        showLogin();
      }
    } catch (error) {
      showLogin("无法连接本机服务，请确认 CMCamara 已启动并检查地址。");
    }
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", init, { once: true });
  } else {
    init();
  }
})();
