# CMCamara API 文档

本文档描述 CMCamara 内置 HTTP 服务对外提供的全部接口、鉴权方式、请求/响应结构、错误码以及直播流与 RTMP/RTSP 网关的访问方式。所有内容均以当前源码实现为准（`src/web.rs`、`src/auth.rs`、`src/state.rs`、`src/gateway.rs`、`src/ptz.rs`、`src/relay.rs`、`src/error.rs`）。

---

## 1. 概述

- **基础地址**：默认 `http://127.0.0.1:9092`（配置项 `server.bind`，默认值 `127.0.0.1:9092`）。
- **数据格式**：所有 JSON 接口使用 UTF-8 编码，字段名统一为 `camelCase`。
- **时间格式**：除特别注明外，时间戳均为 RFC 3339 字符串（`chrono::DateTime::to_rfc3339()`，例如 `"2027-01-01T23:00:00+00:00"`）；`CameraView.liveExpiresAt` 例外，为 Unix 秒级整数。
- **成功状态码**：所有成功响应统一返回 `200 OK`（创建账号、删除账号亦为 200，不是 201/204）。
- **请求体大小限制**：所有路由请求体上限 **64 KiB**，超出返回 `413 Payload Too Large`。
- **JSON 请求体要求**：需要 JSON 请求体的接口必须携带 `Content-Type: application/json`。除登录接口外，JSON 解析失败（缺 Content-Type、语法错误、字段类型错误或缺失必填字段）都会被统一转换为：

```json
{"error": "bad_request", "message": "请求正文必须是有效的 JSON"}
```

  例外：`POST /api/auth/login` 直接使用框架 JSON 提取器，非法 JSON 返回框架默认的纯文本 `400`/`415`/`422` 响应（不是上述 JSON 格式）。

---

## 2. 鉴权

配置中存在三种凭据（位于 `config.toml` 的 `[auth]`）：

| 凭据 | 用途 | 传递方式 |
|---|---|---|
| `auth.password` | 换取网页会话 Cookie | `POST /api/auth/login` |
| `auth.admin_token` | 管理接口（`/api/*`）及全部只读流接口 | `Authorization: Bearer <admin_token>` |
| `auth.media_token` | 只读直播流（`/stream/*`）及网关分享地址 | `?token=`、`Authorization: Bearer`、`Authorization: Basic`（密码为 media_token，用户名任意） |

### 2.1 会话 Cookie

- 登录成功后服务端返回 `Set-Cookie: cmcamara_session=<token>; Path=/; HttpOnly; SameSite=Strict; Max-Age=<server.session_ttl_minutes × 60>`；当 `server.secure_cookies = true` 时追加 `; Secure`。
- 会话保存在**进程内存**中（默认有效期 `server.session_ttl_minutes = 720` 分钟），服务重启后全部失效。
- 登出时销毁服务端会话并下发清除 Cookie（`Max-Age=0`）。

### 2.2 管理接口鉴权（`authenticate_admin`）

所有 `/api/*` 接口（除 `/api/auth/session`、`/api/auth/login`、`/api/auth/logout` 无需鉴权外）按以下顺序校验：

1. `Cookie: cmcamara_session=<合法且未过期>` → 通过（`authType = "session"`）。无效或过期 Cookie 会被忽略并继续尝试下一项。
2. `Authorization: Bearer <token>`：
   - 等于 `admin_token` → 通过（`authType = "admin_token"`）；
   - 等于 `media_token` → **403** `{"error":"forbidden","message":"媒体 Token 只能访问只读直播地址"}`；
   - 其他 → **401**。
3. 以上都没有 → **401** `{"error":"unauthorized","message":"需要登录密码或有效 Token"}`。

### 2.3 直播流鉴权（`authenticate_media`，仅 `/stream/*`）

按以下顺序校验，命中即返回，**不会回退**到后续凭据：

1. 合法会话 Cookie → 通过。
2. `Authorization: Bearer <token>`：等于 `admin_token` 或 `media_token` → 通过，否则 **401**。
3. `Authorization: Basic <base64>`：解码后的密码部分等于 `media_token` → 通过（用户名任意），否则 **401**；无法解析的 Basic 头会被忽略并继续。
4. 查询参数 `?token=<token>`：
   - 等于 `media_token` → 通过；
   - 等于 `admin_token` → **403** `{"error":"forbidden","message":"管理 Token 不应放在 URL 中"}`；
   - 其他 → **401**。
5. 均未提供 → **401**。

`/stream/*` 的 401 响应额外带有响应头 `WWW-Authenticate: Basic realm="CMCamara"`。

> 媒体 Token 与多个凭据同时出现时以先命中的为准（例如：同时带错误的 `Authorization: Bearer` 和正确的 `?token=` 会得到 401，不会回退到查询参数）。

---

## 3. 全局中间件行为

所有路由（包括静态资源与未匹配路径）都会经过统一中间件：

### 3.1 服务关闭保护

服务进入关闭流程后，除 `GET /healthz` 外，任何请求返回：

- **503** `{"error":"service_unavailable","message":"服务正在关闭"}`

### 3.2 回环 Host 校验

当 `server.bind` 的 IP 为回环地址（`127.0.0.1` 或 `::1`）时，请求 `Host` 头（忽略端口、大小写不敏感）必须是以下之一，否则返回 **403** `{"error":"forbidden","message":"仅允许通过本机回环地址访问"}`：

- `127.0.0.1`
- `localhost`
- `[::1]`
- `::1`

> 注意：`127.0.0.2` 等其他回环地址不在白名单内。缺少 `Host` 头同样会被拒绝。

### 3.3 跨源写请求校验

对路径以 `/api/` 开头且方法为 `POST`/`PUT`/`PATCH`/`DELETE` 的请求：若携带 `Origin` 头，其主机和端口必须与 `Host` 头一致（不比较协议），否则返回 **403** `{"error":"forbidden","message":"拒绝跨源请求"}`。未携带 `Origin` 头（如 curl、脚本调用）直接放行。

### 3.4 通用响应头

所有响应默认带上：

- `X-Content-Type-Options: nosniff`
- `Referrer-Policy: no-referrer`
- `Permissions-Policy: camera=(), microphone=(), geolocation=()`
- `Cache-Control: no-store`（接口与页面默认；带哈希的静态资源与 `/stream/*` 有各自覆盖值）
- `X-Frame-Options: DENY`、`Content-Security-Policy`（默认严格策略）、`Cross-Origin-Resource-Policy: same-origin`

例外：

- `/player`：不发送 `X-Frame-Options`；CSP 的 `frame-ancestors` 仅允许 `http://127.0.0.1:* http://localhost:*`；`Cross-Origin-Resource-Policy: cross-origin`。
- `/player.js`、`/player.css`、`/vendor/mpegts.min.js`：`Cross-Origin-Resource-Policy: cross-origin`。
- `/stream/*`：`Cross-Origin-Resource-Policy: cross-origin`，并附加 CORS 头（见第 8 节）。

---

## 4. 错误响应格式

错误统一返回 JSON：

```json
{"error": "<code>", "message": "<中文说明>"}
```

| HTTP 状态码 | `error` 字段 | 典型场景 |
|---|---|---|
| `400` | `bad_request` | 请求体不是有效 JSON；参数/字段校验失败；摄像头不可播放或尚未刷新；当前设备不支持 V2 取流；摄像头当前不在线；该摄像头不支持云台控制 |
| `401` | `unauthorized` | 未登录、凭据缺失/无效/过期、密码错误 |
| `403` | `forbidden` | 账号已停用；摄像头已停用；媒体 Token 访问管理接口；管理 Token 放在 URL 查询参数中；跨源写请求；非回环 Host |
| `404` | `not_found` | 账号不存在；摄像头不存在；直播地址未以 `.ts` 结尾 |
| `409` | `conflict` | 账号 ID 已存在；转码网关未启用；同时转码的摄像头数量达到上限 |
| `502` | `upstream_error` | 上游设备接口失败（网络错误、超时、鉴权失败、业务拒绝等） |
| `503` | `relay_stopped` | 中继已停止，需要重新打开直播 |
| `503` | `service_unavailable` | 服务正在关闭；网关未启动/启动失败 |
| `500` | `internal_error` | 服务器内部错误（响应不会泄露内部细节） |

非 JSON 的框架级状态响应：

- `405 Method Not Allowed`：路径存在但方法不支持（响应体为空）。
- `413 Payload Too Large`：请求体超过 64 KiB。
- `404`（空响应体）：未匹配的 `GET` 路径会落入静态资源回退查找（包括不存在的 `/api/xxx`），找不到资源时返回空 404，而非错误 JSON。
- 登录接口的框架 JSON 解析失败：`400` / `415` / `422` 纯文本响应。

`/api/status` 等接口返回的 `lastError` / `message` 均为经过脱敏与截断的中文说明，不包含上游令牌、签名 URL 或内部凭据。

---

## 5. 数据结构

### 5.1 `AccountView`

```json
{
  "id": "acc1",
  "label": "家里",
  "phoneMasked": "138****8000",
  "enabled": true,
  "hasToken": true,
  "hasCookie": false,
  "loadedOnce": true,
  "refreshing": false,
  "lastRefreshAt": "2027-01-01T12:00:00+00:00",
  "lastError": null,
  "deviceCount": 1,
  "onlineCount": 1,
  "supportedCount": 1,
  "activeStreams": 0
}
```

| 字段 | 类型 | 说明 |
|---|---|---|
| `id` | string | 账号 ID |
| `label` | string | 显示名称 |
| `phoneMasked` | string | 脱敏手机号（长度 ≤ 7 时为首字符 + `***`；否则前 3 位 + `****` + 后 4 位；空串返回空串） |
| `enabled` | boolean | 账号是否启用 |
| `hasToken` | boolean | 是否已配置网页 Token |
| `hasCookie` | boolean | 是否已配置 Cookie |
| `loadedOnce` | boolean | 是否成功完成过至少一次上游刷新 |
| `refreshing` | boolean | 是否正在刷新 |
| `lastRefreshAt` | string \| null | 最近一次成功刷新时间（RFC 3339） |
| `lastError` | string \| null | 最近一次刷新失败原因（脱敏） |
| `deviceCount` | number | 上游返回的设备数 |
| `onlineCount` | number | 在线设备数 |
| `supportedCount` | number | 支持 V2 取流的设备数 |
| `activeStreams` | number | 该账号当前活跃的中继数（有客户端或上游已连接） |

### 5.2 `CameraView`

```json
{
  "accountId": "acc1",
  "accountLabel": "家里",
  "accountEnabled": true,
  "macId": "4650682000165196",
  "name": "客厅摄像头",
  "upstreamName": "智能摄像头-1",
  "customName": true,
  "model": "xxx",
  "online": true,
  "ptzSupport": true,
  "supported": true,
  "enabled": true,
  "cloudStatus": null,
  "baseUrlHost": "video.komect.com",
  "deviceType": 0,
  "accessType": 0,
  "jwtExpiresAt": "2027-01-01T13:00:00+00:00",
  "liveExpiresAt": 1767290000,
  "streamPath": "/stream/acc1/4650682000165196.ts",
  "relay": null,
  "ptzMoving": false
}
```

| 字段 | 类型 | 说明 |
|---|---|---|
| `accountId` / `accountLabel` | string | 所属账号 ID / 显示名称 |
| `accountEnabled` | boolean | 所属账号是否启用 |
| `macId` | string | 摄像头设备 ID（MAC / 序列号） |
| `name` | string | 显示名称（优先使用本地自定义名称） |
| `upstreamName` | string | 上游设备名称 |
| `customName` | boolean | 是否设置了本地自定义名称 |
| `model` | string | 设备型号 |
| `online` | boolean | 上游是否在线 |
| `ptzSupport` | boolean | 上游是否声明支持云台 |
| `supported` | boolean | 是否支持 V2 取流（`deviceType == 0 && accessType == 0` 且 `baseUrl` 合法） |
| `enabled` | boolean | 本地覆盖配置中的启用状态（默认 `true`） |
| `cloudStatus` | any \| null | 上游返回的原始云状态 JSON |
| `baseUrlHost` | string | 上游直播基址的主机名 |
| `deviceType` | number \| null | 上游设备类型 |
| `accessType` | number \| null | 上游接入类型 |
| `jwtExpiresAt` | string \| null | 设备 JWT 过期时间（RFC 3339） |
| `liveExpiresAt` | number \| null | 直播地址过期时间（**Unix 秒整数**；未获取时为 `null`） |
| `streamPath` | string \| null | 本地代理流路径 `/stream/{accountId}/{macId}.ts`（仅当 `supported` 且摄像头运行时存在；**不含 Token**） |
| `relay` | `RelayStatus` \| null | 中继状态；仅当该摄像头已创建中继后非 `null` |
| `ptzMoving` | boolean | 当前是否有进行中的云台动作 |

### 5.3 `RelayStatus`

```json
{
  "accountId": "acc1",
  "macId": "4650682000165196",
  "phase": "ready",
  "upstreamConnected": true,
  "keyframeAligned": true,
  "clients": 1,
  "videoCodec": "hevc",
  "bytesFromUpstream": 123456,
  "lastChunkAt": "2027-01-01T12:00:00+00:00",
  "lastError": null,
  "lastKeepaliveAt": "2027-01-01T12:00:00+00:00",
  "lastKeepaliveError": null
}
```

| 字段 | 类型 | 说明 |
|---|---|---|
| `phase` | string | `"idle"` \| `"connecting"` \| `"ready"` \| `"failed"` |
| `upstreamConnected` | boolean | 上游直播流是否已连接 |
| `keyframeAligned` | boolean | 是否已对齐关键帧并生成起始缓存 |
| `clients` | number | 当前订阅该中继的客户端数 |
| `videoCodec` | string | 视频编码标识（当前实现固定为 `"hevc"`） |
| `bytesFromUpstream` | number | 从上游累计接收字节数 |
| `lastChunkAt` | string \| null | 最近收到上游数据的时间（RFC 3339） |
| `lastError` | string \| null | 中继最近错误（脱敏） |
| `lastKeepaliveAt` | string \| null | 最近一次直播地址保活时间（RFC 3339） |
| `lastKeepaliveError` | string \| null | 最近一次保活失败原因 |

### 5.4 `GatewayStatus`

```json
{
  "available": true,
  "enabled": true,
  "running": true,
  "phase": "running",
  "rtmpReady": true,
  "rtspReady": true,
  "clients": 1,
  "lastError": null
}
```

| 字段 | 类型 | 说明 |
|---|---|---|
| `available` | boolean | 网关功能是否可用（网关启动失败/服务异常时为 `false`） |
| `enabled` | boolean | 配置中是否启用网关（`gateway.enabled`） |
| `running` | boolean | 当前摄像头是否有活动的输出任务（含正在启动阶段） |
| `phase` | string | `"stopped"` \| `"starting"` \| `"running"` \| `"failed"` |
| `rtmpReady` | boolean | 是否已收到轨道并可经 RTMP/RTSP 播放 |
| `rtspReady` | boolean | 同上（当前实现与 `rtmpReady` 取值一致） |
| `clients` | number | 播放该输出的客户端数 |
| `lastError` | string \| null | 最近错误（脱敏） |

说明：

- `gateway.enabled = false`：`{available: true, enabled: false, running: false, phase: "stopped", rtmpReady: false, rtspReady: false, clients: 0, lastError: null}`。
- 网关已启用但 FFmpeg/端口启动失败：`{available: false, enabled: true, running: false, phase: "failed", lastError: <启动错误或默认提示>}`。
- 任务处于启动阶段（尚未收到可播放帧）时 `running = true`、`phase = "starting"`；收到轨道帧后 `phase = "running"` 且 `rtmpReady = rtspReady = true`。

### 5.5 `AppStatus`

```json
{
  "version": "0.2.1",
  "accounts": 1,
  "enabledAccounts": 1,
  "devices": 2,
  "cameras": 2,
  "onlineCameras": 1,
  "activeStreams": 1,
  "ptzMoving": 0,
  "bind": "127.0.0.1:9092",
  "allowRemote": false
}
```

`accounts` 为配置中的账号总数；`enabledAccounts` 为启用数；`devices` 为已刷新到的设备总数；`cameras` 为支持 V2 取流的设备数；`onlineCameras` 为其中在线的数量；`activeStreams` 为有客户端或上游已连接的中继数；`ptzMoving` 为当前进行中的云台动作数。

### 5.6 `PtzActionResult`

```json
{
  "accountId": "acc1",
  "macId": "4650682000165196",
  "action": "start",
  "direction": "up",
  "directionCode": 1,
  "speed": 5,
  "maxHoldMs": 3000,
  "stoppedAt": "2027-01-01T12:00:03+00:00"
}
```

| 字段 | 类型 | 说明 |
|---|---|---|
| `action` | string | `"start"` 或 `"stop"` |
| `direction` | string | 规范化方向：`"up"` / `"down"` / `"left"` / `"right"` |
| `directionCode` | number | 方向代码：`1`=up、`2`=down、`3`=left、`4`=right |
| `speed` | number | 生效速度（1–10） |
| `maxHoldMs` | number | 本次持续时长上限（`start` 时为生效的 `durationMs`；`stop` 时为 `0`） |
| `stoppedAt` | string | **仅 `action = "stop"` 时出现**，停止完成时间（RFC 3339） |

---

## 6. 认证接口

### 6.1 `GET /api/auth/session`

无需鉴权。查询当前请求的认证状态。可识别：会话 Cookie、`Authorization: Bearer <admin_token>`；媒体 Token 不被识别为登录态。

**响应 200**

```json
{"authenticated": true, "authType": "session", "expiresAt": "2027-01-01T23:00:00+00:00"}
```

- 未认证：`{"authenticated": false, "authType": null, "expiresAt": null}`
- 管理 Token 认证：`{"authenticated": true, "authType": "admin_token", "expiresAt": null}`

### 6.2 `POST /api/auth/login`

无需鉴权。使用服务密码登录并创建会话。

**请求体**

```json
{"password": "..."}
```

**校验与错误**

- 密码长度超过 16384 字节：**400** `{"error":"bad_request","message":"密码长度无效"}`
- 密码错误：服务端延迟约 250ms 后返回 **401** `{"error":"unauthorized","message":"需要登录密码或有效 Token"}`
- 请求体非法 JSON / 缺少 `password`：框架默认 `400` / `415` / `422` 纯文本响应（非统一错误 JSON）

**成功响应 200**

```json
{"authenticated": true, "authType": "session", "expiresAt": "2027-01-01T23:00:00+00:00"}
```

响应头包含：

```http
Set-Cookie: cmcamara_session=<token>; Path=/; HttpOnly; SameSite=Strict; Max-Age=43200
```

（当 `server.secure_cookies = true` 时末尾追加 `; Secure`；`Max-Age = session_ttl_minutes × 60`）

### 6.3 `POST /api/auth/logout`

无需鉴权、无需请求体。若请求携带的会话 Cookie 对应有效会话则从服务端删除；无论是否携带都返回：

**响应 200**

```json
{"authenticated": false}
```

响应头：`Set-Cookie: cmcamara_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0`（`secure_cookies = true` 时追加 `; Secure`）。

---

## 7. 状态与健康检查

### 7.1 `GET /healthz`

无需鉴权，且在服务关闭期间依然可用（但回环 Host 校验仍生效）。

**响应 200**

```json
{"status": "ok"}
```

### 7.2 `GET /api/status`

需要管理鉴权（会话 Cookie 或 admin Bearer）。

**响应 200**

```json
{
  "data": {
    "version": "0.2.1",
    "accounts": 1,
    "enabledAccounts": 1,
    "devices": 1,
    "cameras": 1,
    "onlineCameras": 1,
    "activeStreams": 0,
    "ptzMoving": 0,
    "bind": "127.0.0.1:9092",
    "allowRemote": false
  },
  "authType": "admin_token",
  "sessionExpiresAt": null
}
```

- `authType`：`"session"` 或 `"admin_token"`。
- `sessionExpiresAt`：会话认证时为 RFC 3339 字符串，`admin_token` 认证时为 `null`。

---

## 8. 账号接口

以下接口均需要管理鉴权。

### 8.1 `GET /api/accounts`

**响应 200**

```json
{"accounts": [/* AccountView[] */]}
```

### 8.2 `POST /api/accounts`

创建账号并写入配置文件。

**请求体**

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `id` | string | 否 | 账号 ID。省略或全空白时自动生成 `acct_<序号>_<随机串>`；提供时必须为 1..=64 位 ASCII 字母/数字/`_`/`-`/`.`，且不能是 `.` 或 `..` |
| `label` | string | 是 | 显示名称，去除首尾空白后非空且不超过 80 字符 |
| `phone` | string | 是 | 手机号，长度 3..=64，仅允许数字及 `+`、`-`、`_`（不允许空白） |
| `deviceId` | string | 是 | 去除首尾空白后非空、不超过 256 字符、不含空白/控制字符 |
| `token` | string | 是 | 去除首尾空白后非空、不超过 8192 字符、不含空白/控制字符 |
| `cookie` | string | 否 | 默认 `""`；trim 后不超过 16384 字符且不能包含换行符 |
| `enabled` | boolean | 否 | 默认 `true` |

**错误**：`400`（校验失败）、`409`（`账号 id 已存在`）。

**响应 200**

```json
{"account": {/* AccountView */}}
```

若 `enabled = true`，会在后台异步触发一次上游刷新；返回时的 `AccountView` 反映当前即时状态（`loadedOnce` 可能为 `false`）。

### 8.3 `PUT /api/accounts/{account_id}`

更新账号配置。所有字段均可选：

| 字段 | 类型 | 说明 |
|---|---|---|
| `label` | string | 若提供，必须非空且 ≤ 80 字符（空字符串会报错） |
| `phone` | string | 若提供且去除空白后非空，则校验并替换；省略或空白保持原值 |
| `deviceId` | string | 同上（保持/替换） |
| `token` | string | 同上（保持/替换） |
| `cookie` | string | 若 `clearCookie` 为 `false` 且提供非空值则替换；省略或空白保持原值 |
| `clearCookie` | boolean | 默认 `false`；为 `true` 时清空已保存的 Cookie（优先于 `cookie` 字段） |
| `enabled` | boolean | 省略时保持原值 |

更新后：会停止该账号相关的所有中继、网关输出与云台动作并重建运行时；若更新后账号为启用状态，会异步触发一次上游刷新。

**错误**：`400`（校验失败）、`404`（`账号不存在`）。

**响应 200**

```json
{"account": {/* AccountView */}}
```

### 8.4 `DELETE /api/accounts/{account_id}`

删除账号，同时删除其摄像头本地覆盖配置，并停止该账号的中继、网关输出与云台动作。

**错误**：`404`（`账号不存在`）。

**响应 200**

```json
{"deleted": true}
```

### 8.5 `POST /api/accounts/{account_id}/refresh`

同步刷新指定账号的设备列表（调用上游）。

**错误**：`404`（`账号不存在`）；上游失败时 **502** `{"error":"upstream_error","message":"<脱敏原因>"}`（例如 `"账号鉴权无效或已过期，请更新该账号的网页令牌和 deviceId"`），同时该账号的 `lastError` 会被更新。

**响应 200**

```json
{"cameras": [/* CameraView[]，仅该账号 */]}
```

### 8.6 `POST /api/refresh`

并行刷新全部账号。单个账号失败不会导致整体报错。

**响应 200**

```json
{
  "results": [
    {"accountId": "acc1", "ok": true},
    {"accountId": "acc2", "ok": false, "message": "账号鉴权无效或已过期，请更新该账号的网页令牌和 deviceId"}
  ]
}
```

- `results` 元素顺序不保证（取决于内部映射遍历顺序）。
- 成功项只有 `accountId`、`ok`；失败项额外有 `message`。

---

## 9. 摄像头与直播中继接口

以下接口均需要管理鉴权。

### 9.1 `GET /api/cameras`

查询已缓存的摄像头列表（不触发上游请求）。

**查询参数**

| 参数 | 说明 |
|---|---|
| `account` | 可选，按账号 ID 精确过滤；账号不存在时返回空数组（不会返回 404） |

**响应 200**

```json
{"cameras": [/* CameraView[] */]}
```

### 9.2 `PATCH /api/cameras/{account_id}/{mac_id}`

修改摄像头本地覆盖配置。

**请求体**

| 字段 | 类型 | 说明 |
|---|---|---|
| `name` | string | 自定义名称。省略保持原值；提供空/纯空白报错；去除空白后不超过 80 字符 |
| `enabled` | boolean | 本地启用状态；省略保持原值 |
| `reset` | boolean | 默认 `false`；为 `true` 时清除该摄像头的全部本地覆盖配置（回到上游默认名称与启用状态），此时 `name` 被忽略 |

当请求中 `enabled` 显式为 `false` 时（即使 `reset = true`），也会停止该摄像头当前的中继、网关输出与云台动作。

**错误**

- `400`：标识符不合法、`摄像头名称不能为空`、`摄像头名称不得超过 80 字符`
- `404`：`账号不存在`、`摄像头不存在，请先刷新账号`

**响应 200**

```json
{"camera": {/* CameraView */}}
```

### 9.3 `GET /api/cameras/{account_id}/{mac_id}/status`

获取指定摄像头的中继与云台状态。

**错误**：`404` `{"error":"not_found","message":"摄像头不存在"}`（账号不存在或摄像头不在该账号已刷新列表中都返回此错误）。

**响应 200**

```json
{"relay": {/* RelayStatus | null */}, "ptzMoving": false}
```

### 9.4 `POST /api/cameras/{account_id}/{mac_id}/live/start`

创建并预启动该摄像头的直播中继（后台连接上游，立即返回；不等待上游真正出流）。幂等：中继已存在且复用。

**校验顺序与错误**

1. 标识符校验失败 → `400`
2. 账号不存在 → `404` `账号不存在`
3. 账号已停用 → `403` `账号已停用`
4. 摄像头本地配置已停用 → `403` `摄像头已停用`
5. 摄像头尚未在缓存中 → `400` `摄像头不可播放或尚未刷新`
6. 不支持 V2 取流 → `400` `当前设备不支持 V2 取流`
7. 摄像头不在线 → `400` `摄像头当前不在线`
8. 服务正在关闭 → `503` `服务正在关闭`

**响应 200**

```json
{"camera": {/* CameraView，含新创建的 relay 状态 */}}
```

### 9.5 `POST /api/cameras/{account_id}/{mac_id}/live/stop`

停止该摄像头的网关输出（若在运行）并停止、移除直播中继。仅要求摄像头存在于缓存中（不校验在线/启用状态）。

**错误**：`404` `账号不存在`；`400` `摄像头不可播放或尚未刷新`；`503` 服务正在关闭。

**响应 200**

```json
{"stopped": true}
```

`stopped` 在“存在网关任务被停止”或“存在中继被移除”时为 `true`，否则为 `false`。

### 9.6 `POST /api/cameras/{account_id}/{mac_id}/stream/share`

生成带媒体 Token 的本地 TS 代理路径（用于复制给外部播放器或播放器 iframe）。仅要求摄像头存在于缓存中。

**响应 200**

```json
{"tsUrl": "/stream/acc1/4650682000165196.ts?token=<media_token>"}
```

- 返回的是**相对路径**，不含协议与主机。
- **返回值明文包含 `media_token`**，请勿在页面展示、写入日志或分享给他人。
- `GET /api/cameras` 返回的 `streamPath` 永远不包含 Token。

**错误**：`400`（标识符不合法 / `摄像头不可播放或尚未刷新`）；`404`（`账号不存在`）。

---

## 10. RTMP / RTSP 网关接口

以下接口均需要管理鉴权。网关默认**直接复制源流（`-c copy`）**，不重新编码，输出码率与源流一致；仅在源流编码无法封装进 FLV/RTMP 时自动按顺序尝试兜底方案（详见 10.6）。

### 10.1 `GET /api/cameras/{account_id}/{mac_id}/gateway/status`

要求摄像头存在于缓存中（不校验在线/启用状态）。

**错误**：`404` `账号不存在`；`400` `摄像头不可播放或尚未刷新`。

**响应 200**

```json
{"gateway": {/* GatewayStatus */}}
```

### 10.2 `POST /api/cameras/{account_id}/{mac_id}/gateway/start`

启动该摄像头的 RTMP/RTSP 输出。若该摄像头输出已在启动/运行中，直接返回当前状态（幂等，不重启）。首次调用会自动创建并启动直播中继。

**错误**

- `503` `服务正在关闭`
- `409` `转码网关未在配置中启用`（`gateway.enabled = false`）
- `503` `<gateway 启动错误>` 或 `转码网关未启动，请检查 FFmpeg 与端口配置`（已启用但实例不可用）
- `409` `同时转码的摄像头数量已达到上限 <gateway.max_streams>`
- 中继/摄像头可用性错误：`403` 账号或摄像头已停用、`404` 账号不存在、`400` 摄像头不存在/不支持 V2/不在线

**响应 200**

```json
{"gateway": {/* GatewayStatus */}}
```

### 10.3 `POST /api/cameras/{account_id}/{mac_id}/gateway/stop`

停止该摄像头的网关输出。要求摄像头存在于缓存中。未启用/网关实例不存在时不会报错，返回 `stopped = false` 及对应的 `GatewayStatus`。

**错误**：`404` `账号不存在`；`400` `摄像头不可播放或尚未刷新`；网关内部错误按第 4 节映射。

**响应 200**

```json
{"stopped": true, "gateway": {/* GatewayStatus */}}
```

`stopped` 为 `true` 表示确实存在被停止的活动任务或条目。

### 10.4 `POST /api/cameras/{account_id}/{mac_id}/gateway/share`

获取该摄像头带 Token 的 RTMP/RTSP 分享地址与当前网关状态。**不会启动**网关输出（`running` 反映实时状态）。

**错误**：`503` `服务正在关闭`；`409` `转码网关未在配置中启用`；`503` 网关实例不可用（同 10.2）；`404` `账号不存在`；`400` `摄像头不可播放或尚未刷新`。

**响应 200**

```json
{
  "rtmpUrl": "rtmp://127.0.0.1:1935/cmcamara/4_acc1_4650682000165196?token=<media_token>",
  "rtspUrl": "rtsp://127.0.0.1:8554/cmcamara/4_acc1_4650682000165196?token=<media_token>",
  "running": true,
  "gateway": {/* GatewayStatus */}
}
```

- 主机取自 `gateway.advertise_host`，端口取自 `gateway.rtmp_port` / `gateway.rtsp_port`。
- 路径 slug 规则为 `{account_id 长度}_{account_id}_{mac_id}`，前缀固定 `/cmcamara/`。
- 返回值明文包含 `media_token`，仅用于复制给播放器，不应展示或记录。

### 10.5 `POST /api/cameras/{account_id}/{mac_id}/gateway/stop` 与 `gateway/status` 的状态取值

见 5.4 `GatewayStatus`。`phase` 与 `running`、`rtmpReady` 的对应关系：

| 场景 | `available` | `enabled` | `running` | `phase` | `rtmpReady` / `rtspReady` |
|---|---|---|---|---|---|
| 网关配置禁用 | `true` | `false` | `false` | `"stopped"` | `false` |
| 网关启用但启动失败/实例不存在 | `false` | `true` | `false` | `"failed"` | `false` |
| 该摄像头未启动输出 | `true` | `true` | `false` | `"stopped"` | `false` |
| 输出已启动、等待首帧/轨道 | `true` | `true` | `true` | `"starting"` | `false` |
| 输出已出帧、可播放 | `true` | `true` | `true` | `"running"` | `true` |
| 该摄像头输出任务失败（FFmpeg 退出/报错） | `true` | `true` | `false` | `"failed"` | `false` |
| 网关底层 RTMP/RTSP 服务异常 | `false` | `true` | `false` | `"failed"` | `false` |

### 10.6 网关输出行为说明

- 内部实现：FFmpeg 从本机中继读取 MPEG-TS 源流（stdin），封装为 FLV 推送到仅监听回环的内部 RTMP 服务，再由 rtflow 的 RTMP/RTSP 服务对外分发。
- 默认方案（`-c copy`）：视频与音频原样复制，不重新编码，输出码率与源流一致。`video_bitrate_kbps`、`preset` 等旧配置项已移除（旧配置文件中的同名项会被忽略）。
- 自动兜底（仅在上一方案发布任何帧之前就失败时依次尝试，每次重试间隔约 400ms）：
  1. 视频复制 + 音频转码为 AAC-LC 64 kbps、48 kHz、双声道；
  2. 视频使用 libx264（`ultrafast`、`zerolatency`、`yuv420p`、CRF 28、每 2 秒强制关键帧）转码 + 音频同方案 1。
- 并发上限：`gateway.max_streams`（默认 4，范围 1..=32），按当前活动（启动中/运行中）的摄像头输出数计算。
- 网关的 RTMP/RTSP 服务监听地址由 `gateway.bind`、`gateway.rtmp_port`（默认 1935）、`gateway.rtsp_port`（默认 8554）决定；`gateway.enabled` 为 `false` 时完全不启动。

---

## 11. 云台接口

以下接口均需要管理鉴权，且目标摄像头必须同时满足：账号已启用、摄像头未被本地停用、在缓存中存在、支持 V2 取流、在线、上游声明支持云台（否则分别返回 `403` 账号/摄像头已停用，`400` 摄像头不可播放或尚未刷新 / 当前设备不支持 V2 取流 / 摄像头当前不在线 / 该摄像头不支持云台控制；账号不存在为 `404`）。

### 11.1 `POST /api/cameras/{account_id}/{mac_id}/ptz/start`

启动一次云台持续移动，服务端会在 `durationMs` 后自动停止（看门狗）。

**请求体**

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `direction` | string | 是 | 方向，大小写不敏感、忽略首尾空白：`up`/`1`/`上`、`down`/`2`/`下`、`left`/`3`/`左`、`right`/`4`/`右` |
| `speed` | number | 否 | 1–10 的整数，默认 `5` |
| `durationMs` | number | 否 | 10–3000 的整数（毫秒），默认 `3000`（服务端上限 `PTZ_MAX_HOLD_MS = 3000`） |

**字段校验错误（400）**

- `direction 必须是 up/down/left/right 或 1/2/3/4`
- `speed 必须是 1 到 10 的整数`
- `duration_ms 必须在 10 到 3000 之间`（注：错误文案使用 `duration_ms`，JSON 字段名为 `durationMs`）

**行为**

- 若当前已有进行中的移动，会先尝试停止旧动作（最多重试 750ms 后开始新动作）。
- 到达 `durationMs` 或启动失败时自动触发停止。
- 上游请求失败映射为 `502 upstream_error`。

**响应 200**

```json
{"move": {/* PtzActionResult，action = "start"，不含 stoppedAt */}}
```

### 11.2 `POST /api/cameras/{account_id}/{mac_id}/ptz/move`

与 `ptz/start` 完全相同，唯一区别：`durationMs` 默认值为 **500**（允许范围仍为 10–3000，校验错误文案相同）。适合方向键“按住移动”场景。

**响应 200**

```json
{"move": {/* PtzActionResult，action = "start" */}}
```

### 11.3 `POST /api/cameras/{account_id}/{mac_id}/ptz/stop`

停止云台移动。**必须发送 JSON 请求体**（至少 `{}`），否则返回 `400 请求正文必须是有效的 JSON`。

**请求体**

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `direction` | string | 否 | 方向；省略、空串或纯空白视为未提供；提供时按 11.1 规则校验 |
| `speed` | number | 否 | 1–10 的整数，默认 `5` |

**行为与响应**

- 若当前存在进行中的移动：停止该动作，返回 `action = "stop"` 的结果（`direction`、`directionCode`、`speed` 为实际移动的参数，`maxHoldMs = 0`，包含 `stoppedAt`）。
- 若当前没有进行中的移动但提供了 `direction`：按提供的方向与速度向上游发送一次停止指令，返回 `action = "stop"` 的结果（含 `stoppedAt`）。
- 若当前没有进行中的移动且未提供 `direction`：**200** `{"move": null}`。
- 校验失败 `400`；摄像头不可用 `403`/`400`；上游错误 `502`。

---

## 12. 直播流接口（`/stream`）

### 12.1 `GET /stream/{account_id}/{file}`

`file` 必须为 `<mac_id>.ts`。返回实时 MPEG-TS 流（`video/mp2t`）。

**鉴权**：见 2.3（媒体 Token / 会话 / 管理 Token）。认证失败：

- 401（带 `WWW-Authenticate: Basic realm="CMCamara"`）：
  ```json
  {"error":"unauthorized","message":"需要登录密码或有效 Token"}
  ```
- 403（URL 中放管理 Token）：
  ```json
  {"error":"forbidden","message":"管理 Token 不应放在 URL 中"}
  ```

**路径与摄像头校验（在鉴权之后）**

| 条件 | 状态码 | 错误码 / 提示 |
|---|---|---|
| 文件名未以 `.ts` 结尾 | `404` | `not_found` / `直播地址必须以 .ts 结尾` |
| `mac_id` 不是合法标识符 | `400` | `bad_request` / `摄像头 id 只能包含字母、数字、下划线、连字符和点，长度为 1..=64` |
| `account_id` 不是合法标识符（进入中继校验后） | `400` | `bad_request` / `账号 id 只能包含字母、数字、下划线、连字符和点，长度为 1..=64` |
| 账号不存在 | `404` | `not_found` / `账号不存在` |
| 账号已停用 | `403` | `forbidden` / `账号已停用` |
| 摄像头本地停用 | `403` | `forbidden` / `摄像头已停用` |
| 摄像头不存在于缓存 | `400` | `bad_request` / `摄像头不可播放或尚未刷新` |
| 不支持 V2 取流 | `400` | `bad_request` / `当前设备不支持 V2 取流` |
| 摄像头不在线 | `400` | `bad_request` / `摄像头当前不在线` |
| 服务正在关闭 | `503` | `service_unavailable` / `服务正在关闭` |
| 等待上游首帧/关键帧超时 | `502` | `upstream_error` / `上游服务响应超时` |
| 上游连接失败 | `502` | `upstream_error` / `<脱敏原因>` |
| 中继已停止 | `503` | `relay_stopped` / `中继已停止，请重新打开直播` |

说明：

- 首次请求会自动创建并启动该摄像头的中继（若尚未启动）。中继在后台连接上游直播地址、等待关键帧对齐，然后把从关键帧开始的缓存数据与新数据持续推送给客户端；等待上游就绪的超时时间为 `upstream.keyframe_timeout_seconds × 2 + 4` 秒。
- 响应在拿到起始关键帧数据后才发送 `200` 并开始流式输出；在此之前失败会返回上述 JSON 错误（而不是 200 空流）。

**成功响应 200**

```
Content-Type: video/mp2t
Cache-Control: no-cache, no-store, must-revalidate
Pragma: no-cache
Expires: 0
x-accel-buffering: no
X-Content-Type-Options: nosniff
Access-Control-Allow-Origin: *
Access-Control-Allow-Methods: GET, HEAD, OPTIONS
Access-Control-Allow-Headers: *
Cross-Origin-Resource-Policy: cross-origin
```

响应体为持续的分块传输（无 `Content-Length`）MPEG-TS 字节流。

### 12.2 `HEAD /stream/{account_id}/{file}`

与 GET 使用相同的鉴权与 `.ts`/标识符校验，但：

- 不订阅、不启动中继，只校验账号与摄像头在缓存中存在（`404 账号不存在` / `400 摄像头不可播放或尚未刷新`），**不检查**账号/摄像头启用状态、在线状态或 V2 支持。
- 成功返回 `200`、`Content-Type: video/mp2t`、`Cache-Control: no-cache, no-store, must-revalidate`、`X-Content-Type-Options: nosniff`，响应体为空。

### 12.3 `OPTIONS /stream/{account_id}/{file}`

CORS 预检请求，在鉴权之前由中间件直接处理，无需任何凭据。返回 `204 No Content`，带 CORS 头（`Access-Control-Allow-Origin: *`、`Access-Control-Allow-Methods: GET, HEAD, OPTIONS`、`Access-Control-Allow-Headers: *`）与 `Cross-Origin-Resource-Policy: cross-origin`。

---

## 13. 网关 RTMP / RTSP 外部地址

由 `POST .../gateway/share` 返回或在 `gateway/stop` 之后按规则生成，供 VLC、FFmpeg 等外部播放器使用：

- **RTMP**：`rtmp://{advertise_host}:{rtmp_port}/cmcamara/{slug}?token={media_token}`
- **RTSP**：`rtsp://{advertise_host}:{rtsp_port}/cmcamara/{slug}?token={media_token}`
- `slug = {account_id 的字符数}_{account_id}_{mac_id}`（例如 `4_acc1_4650682000165196`）。
- **RTMP 鉴权**：app 必须为 `cmcamara`；推流角色被禁止；播放时流名必须为 `{slug}?token={media_token}`，Token 必须是 `media_token`。
- **RTSP 鉴权**：路径必须为 `/cmcamara/<非空 slug>`；仅允许读角色；`OPTIONS` 直接放行；凭据可来自查询参数 `?token=`、`Authorization: Bearer` 或 RTSP 认证字段，必须等于 `media_token`，否则返回认证挑战（realm `CMCamara`）。

---

## 14. 静态资源与控制台页面

这些路由无需鉴权（但受第 3 节中间件约束）：

| 方法与路径 | 说明 |
|---|---|
| `GET /` | 内嵌的 NSH 控制台 `index.html`（`text/html; charset=utf-8`，`Cache-Control: no-store`） |
| `GET /player` | WebView 播放器页面（`text/html; charset=utf-8`，无 `X-Frame-Options`，CSP 允许本机回环页嵌入） |
| `GET /player.js` | 播放器脚本（`text/javascript; charset=utf-8`，`CORP: cross-origin`） |
| `GET /player.css` | 播放器样式（`text/css; charset=utf-8`，`CORP: cross-origin`） |
| `GET /vendor/mpegts.min.js` | 内嵌的 mpegts.js（`text/javascript; charset=utf-8`，`CORP: cross-origin`） |
| `GET /favicon.ico` | 返回 `204 No Content` |
| `GET /healthz` | 健康检查，见 7.1 |
| `GET /*`（回退） | 查找内嵌控制台资源：带哈希的文件（路径含 `.` 且非 `manifest.webmanifest`）返回 `Cache-Control: public, max-age=31536000, immutable`；其余 `no-store`；未找到返回空体 `404` |

---

## 15. 完整路由表

| 方法 | 路径 | 鉴权 | 成功响应 |
|---|---|---|---|
| GET | `/healthz` | 无 | `{status:"ok"}` |
| GET | `/api/auth/session` | 无（识别 Cookie/admin Bearer） | `SessionResponse` |
| POST | `/api/auth/login` | 无（密码） | `SessionResponse` + `Set-Cookie` |
| POST | `/api/auth/logout` | 无 | `{authenticated:false}` + 清除 Cookie |
| GET | `/api/status` | 管理 | `{data, authType, sessionExpiresAt}` |
| GET | `/api/accounts` | 管理 | `{accounts: AccountView[]}` |
| POST | `/api/accounts` | 管理 | `{account: AccountView}` |
| PUT | `/api/accounts/{account_id}` | 管理 | `{account: AccountView}` |
| DELETE | `/api/accounts/{account_id}` | 管理 | `{deleted: true}` |
| POST | `/api/accounts/{account_id}/refresh` | 管理 | `{cameras: CameraView[]}` |
| POST | `/api/refresh` | 管理 | `{results: [...]}` |
| GET | `/api/cameras[?account=]` | 管理 | `{cameras: CameraView[]}` |
| PATCH | `/api/cameras/{account_id}/{mac_id}` | 管理 | `{camera: CameraView}` |
| GET | `/api/cameras/{account_id}/{mac_id}/status` | 管理 | `{relay, ptzMoving}` |
| POST | `/api/cameras/{account_id}/{mac_id}/live/start` | 管理 | `{camera: CameraView}` |
| POST | `/api/cameras/{account_id}/{mac_id}/live/stop` | 管理 | `{stopped: boolean}` |
| POST | `/api/cameras/{account_id}/{mac_id}/stream/share` | 管理 | `{tsUrl: string}` |
| GET | `/api/cameras/{account_id}/{mac_id}/gateway/status` | 管理 | `{gateway: GatewayStatus}` |
| POST | `/api/cameras/{account_id}/{mac_id}/gateway/start` | 管理 | `{gateway: GatewayStatus}` |
| POST | `/api/cameras/{account_id}/{mac_id}/gateway/stop` | 管理 | `{stopped, gateway}` |
| POST | `/api/cameras/{account_id}/{mac_id}/gateway/share` | 管理 | `{rtmpUrl, rtspUrl, running, gateway}` |
| POST | `/api/cameras/{account_id}/{mac_id}/ptz/start` | 管理 | `{move: PtzActionResult}` |
| POST | `/api/cameras/{account_id}/{mac_id}/ptz/move` | 管理 | `{move: PtzActionResult}` |
| POST | `/api/cameras/{account_id}/{mac_id}/ptz/stop` | 管理 | `{move: PtzActionResult \| null}` |
| GET | `/stream/{account_id}/{file}` | 媒体 / 会话 / 管理 | `200` + MPEG-TS 流 |
| HEAD | `/stream/{account_id}/{file}` | 媒体 / 会话 / 管理 | `200` 空响应体 |
| OPTIONS | `/stream/{account_id}/{file}` | 无（CORS 预检） | `204` |
| GET | `/`、`/player`、`/player.js`、`/player.css`、`/vendor/mpegts.min.js`、`/favicon.ico` | 无 | 静态资源 / 204 |

注：`{account_id}`、`{mac_id}` 为 URL 路径参数（URL 解码后参与校验）。

---

## 16. 调用示例（curl）

```bash
BASE=http://127.0.0.1:9092

# 登录并保存 Cookie
curl -i -X POST "$BASE/api/auth/login" \
  -H "Content-Type: application/json" \
  -d '{"password":"<PASSWORD>"}'
# 从响应头取 cmcamara_session=<token>
COOKIE="cmcamara_session=<token>"

# 查看会话
curl -H "Cookie: $COOKIE" "$BASE/api/auth/session"

# 使用管理 Token 调用管理接口
ADMIN="Authorization: Bearer <ADMIN_TOKEN>"
curl -H "$ADMIN" "$BASE/api/status"
curl -H "$ADMIN" "$BASE/api/accounts"
curl -H "$ADMIN" "$BASE/api/cameras"

# 新增账号
curl -X POST "$BASE/api/accounts" -H "$ADMIN" -H "Content-Type: application/json" \
  -d '{"label":"家里","phone":"13800138000","deviceId":"<deviceId>","token":"<web-token>","cookie":""}'

# 同步刷新账号并获取摄像头
curl -X POST "$BASE/api/accounts/<account_id>/refresh" -H "$ADMIN"

# 启动直播并获取带 Token 的本地 TS 地址
curl -X POST "$BASE/api/cameras/<account_id>/<mac_id>/live/start" -H "$ADMIN" -H "Content-Type: application/json" -d '{}'
curl -X POST "$BASE/api/cameras/<account_id>/<mac_id>/stream/share" -H "$ADMIN" -H "Content-Type: application/json" -d '{}'
curl -N "$BASE/stream/<account_id>/<mac_id>.ts?token=<MEDIA_TOKEN>" -o live.ts

# 云台：按住移动 + 停止
curl -X POST "$BASE/api/cameras/<account_id>/<mac_id>/ptz/move" -H "$ADMIN" -H "Content-Type: application/json" \
  -d '{"direction":"up","speed":5}'
curl -X POST "$BASE/api/cameras/<account_id>/<mac_id>/ptz/stop" -H "$ADMIN" -H "Content-Type: application/json" -d '{}'

# RTMP/RTSP 网关
curl -X POST "$BASE/api/cameras/<account_id>/<mac_id>/gateway/start" -H "$ADMIN" -H "Content-Type: application/json" -d '{}'
curl -X POST "$BASE/api/cameras/<account_id>/<mac_id>/gateway/share" -H "$ADMIN" -H "Content-Type: application/json" -d '{}'
curl -H "$ADMIN" "$BASE/api/cameras/<account_id>/<mac_id>/gateway/status"
curl -X POST "$BASE/api/cameras/<account_id>/<mac_id>/gateway/stop" -H "$ADMIN" -H "Content-Type: application/json" -d '{}'

# 登出
curl -X POST "$BASE/api/auth/logout" -H "Cookie: $COOKIE"
```

> 说明：标注需要请求体的接口即使不需要参数也建议发送 `{}` 与 `Content-Type: application/json`；不带请求体的接口（如 `live/start`、`live/stop`、`gateway/start`、`gateway/stop`、`gateway/share`、`stream/share`、`accounts/{id}/refresh`、`refresh`、`auth/logout`）可直接 POST 空体。
