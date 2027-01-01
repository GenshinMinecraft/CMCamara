# CMCamara

CMCamara 是原 Node 版移动看家控制台的 Rust 重写版本：一个本地单二进制服务，负责多账号设备发现、HTTP MPEG-TS 直播中继、鉴权、网页管理、云台控制、可选内置转码网关和外部 API 代理。

## 核心特性

- **单配置鉴权**：所有入站密码/Token 与上游账号登录态只放在一个 `config.toml`；设备 JWT、签名直播 URL、网页会话只保存在进程内存，不写数据库、日志或运行期文件。
- **多账号、多摄像头**：设备身份为 `(account_id, mac_id)`，不同账号下相同的 MAC 不会串流或串云台。
- **全部走服务器代理**：浏览器只访问同源 `/api/*` 与 `/stream/*`；Rust 服务负责所有上游请求、JWT 刷新、直播地址续期和 30 秒保活。
- **网页播放**：固定版本 `mpegts.js` 已内嵌到服务，无 CDN 依赖，CSP 仅允许 `'self'`。
- **内置 RTMP/RTSP 转码网关**：可选启用内置 `rtflow` 服务；Rust 调用本机 FFmpeg 将现有 MPEG-TS 转为 H.264 视频 + AAC 音频，并发布为 RTMP/RTSP 流，供 VLC、PotPlayer、FFmpeg 等播放器使用。
- **云台安全**：支持上下左右、速度 `1..10`、自动停止、切换前先停、失败重试与退出兜底。
- **三类入站身份**：
  - 网页密码：登录后签发内存会话 Cookie；
  - 管理 Bearer Token：管理 API、网关管理接口与云台 API；
  - 只读媒体 Token：仅供 VLC、PotPlayer 等打开 HTTP/RTMP/RTSP 直播地址。

## 构建与启动

```powershell
cd D:\Agent\CMCamara
cargo test
cargo build --release
```

首次创建配置（会生成随机本地密码与 Token，并打印一次）：

```powershell
cargo run --release -- --config config.toml init-config
```

也可以复制 `config.example.toml` 为 `config.toml` 后手工填写。校验配置：

```powershell
cargo run --release -- --config config.toml check-config
```

启动：

```powershell
cargo run --release -- --config config.toml serve
```

默认地址为 `http://127.0.0.1:18082/`。停止服务时先向设备发送云台停止，再关闭所有中继。

### 运行依赖

- Rust 二进制已包含 `rtflow` RTMP/RTSP 服务，无需另装外部流媒体服务器。
- 启用转码网关时，本机需安装带 `libx264` 与 `aac` 编码器的 FFmpeg，并确保 `ffmpeg` 位于 `PATH`，或在 `[gateway].ffmpeg` 中填写可执行文件绝对路径；可先运行 `ffmpeg -version` 验证。
- 只使用 HTTP MPEG-TS 中继时不需要 FFmpeg。

## 配置

`config.example.toml` 包含完整字段说明。最小结构如下：

```toml
version = 1

[server]
bind = "127.0.0.1:18082"
allow_remote = false
session_ttl_minutes = 720
secure_cookies = false

[auth]
password = "网页登录密码"
admin_token = "管理 API Bearer Token"
media_token = "外部播放器只读 Token"

[gateway]
enabled = true
bind = "127.0.0.1"
advertise_host = "127.0.0.1"
rtmp_port = 1935
rtsp_port = 8554
ffmpeg = "ffmpeg"
max_streams = 4
max_width = 1920
fps = 25
video_bitrate_kbps = 2500
preset = "veryfast"

[[accounts]]
id = "home"
label = "家里"
phone = "13800138000"
device_id = "原网页 sessionStorage.deviceId"
token = "原网页 sessionStorage.token"
cookie = ""
enabled = true
```

账号的 `token` 是移动看家网页登录态；`device_id` 必须沿用原网页的 `sessionStorage.deviceId`。网页支持新增/编辑/删除账号、启停、刷新设备、摄像头别名/启停；秘密字段只写不读，编辑时留空表示保持原值。

真实 `config.toml` 已被 `.gitignore` 忽略。建议放在仅当前用户可读写的位置，不要放进共享目录或代码仓库。服务只把显式配置的值写回该文件；上游返回的 `jwtoken`、带签名的 `liveFlv` 地址和网页会话不会落盘。

### 默认值与 `secure_cookies`

`[server]`、`[upstream]` 与 `[gateway]` 都实现了 Serde 默认值，可以整段省略；配置保存时会把当前生效值完整写回。

- `server` 默认：`bind = "127.0.0.1:18082"`、`allow_remote = false`、`session_ttl_minutes = 720`、`secure_cookies = false`。
- `upstream` 默认：`web_base = "https://video.komect.com"`、`referer = "https://video.komect.com/"`、`request_timeout_seconds = 15`、`keepalive_interval_seconds = 30`、`keyframe_timeout_seconds = 9`、`idle_timeout_seconds = 15`。
- `gateway` 默认：`enabled = true`、`bind = "127.0.0.1"`、`advertise_host = "127.0.0.1"`、`rtmp_port = 1935`、`rtsp_port = 8554`、`ffmpeg = "ffmpeg"`、`max_streams = 4`、`max_width = 1920`、`fps = 25`、`video_bitrate_kbps = 2500`、`preset = "veryfast"`。`bind` 是网关监听 IP，`advertise_host` 是分享 URL 中使用的主机名或 IP；修改监听地址/端口或 FFmpeg 路径后需重启服务。
- 网关默认只监听本机回环地址。跨机器播放时，需将 `gateway.bind` 设为可达地址、`gateway.advertise_host` 设为客户端可访问的 IP/主机名，并在 `[server]` 中显式设置 `allow_remote = true`，同时只在防火墙中向可信网络放行对应 TCP 端口。
- `secure_cookies = true` 会给登录会话 Cookie 加上 `Secure` 属性，只允许 HTTPS 浏览器回传。仅在通过 HTTPS 反向代理访问控制台时启用；直接使用 `http://127.0.0.1:18082` 时必须保持 `false`，否则登录成功后浏览器不会发送会话 Cookie，表现为刷新后又回到登录页。

## 网页与鉴权

1. 打开 `http://127.0.0.1:18082/`，输入 `[auth].password`。
2. 服务签发 256 位随机会话 ID，Cookie 为 `HttpOnly; SameSite=Strict; Path=/`；启用 HTTPS 反代后应设置 `secure_cookies = true`。
3. 账号弹窗内置“快速获取 / 导入账号信息”：复制脚本到移动看家网页的浏览器 Console 执行，它会读取当前站点的 `sessionStorage`（兼容 `localStorage`）并输出/复制 JSON；返回控制台后可点“从剪贴板一键导入”，也可以直接粘贴 JSON 或 `key=value` 文本自动回填。脚本只在本机浏览器内运行，不会向外部服务器发送数据。
4. 网页可管理账号、摄像头、播放画面与云台，所有操作均由同源 Rust API 代理。
5. 管理脚本使用：

```http
Authorization: Bearer <admin_token>
```

6. 外部播放器使用只读媒体 Token。它不能调用账号管理、刷新、云台、普通状态或网关管理 API。

默认仅监听回环地址并校验 `Host`；状态变更请求还校验 `Origin`。如果修改为非回环地址，必须显式设置 `allow_remote = true`，并自行使用防火墙/HTTPS 反代保护。

## 播放地址

网页播放器使用登录 Cookie，直接访问同源代理：

```text
http://127.0.0.1:18082/stream/<account_id>/<mac_id>.ts
```

给 VLC、PotPlayer 或其他客户端：

```text
http://127.0.0.1:18082/stream/<account_id>/<mac_id>.ts?token=<media_token>
```

也支持 HTTP Basic，密码为 `media_token`，用户名任意（未带凭据时返回标准 `WWW-Authenticate: Basic` 挑战）；或 `Authorization: Bearer <media_token>`。查询参数只接受媒体 Token，管理 Token 放在 URL 中会被拒绝。

HTTP 中继输出仍是标准 HTTP MPEG-TS（`video/mp2t`，HEVC/H.265 + AAC）。如果外部播放器需要 H.264 的 RTMP/RTSP，可另行启用内置转码网关；浏览器播放无需转码。服务会等待 PAT/PMT 与可解码关键帧，新客户端从最近完整 GOP 起播；同一摄像头的多个播放器共享一条上游连接。最后一条连接断开后，默认 15 秒停止该摄像头上游。

### 网关转码与 RTMP/RTSP 播放

- 启用网关后，Rust 调用本机 FFmpeg，将现有 MPEG-TS 视频转为 H.264、音频转为 AAC-LC（48 kHz 双声道，128 kbps），并发布到内置 `rtflow` RTMP/RTSP 服务；源流没有音轨时自动输出纯视频。VLC、PotPlayer、FFmpeg 可播放。
- 网关管理接口需要网页登录会话或 `Authorization: Bearer <admin_token>`。调用 `gateway/start` 启动转码后，只有 `gateway/share` 才会按需临时返回带 `media_token` 的播放 URL；`gateway/status` 等普通状态响应不含 URL 或 token。
- 分享返回的地址格式如下，其中 `<host>` 为 `gateway.advertise_host`，`<opaque-slug>` 为不透明流标识：

```text
rtmp://<host>:<rtmp_port>/cmcamara/<opaque-slug>?token=<media_token>
rtsp://<host>:<rtsp_port>/cmcamara/<opaque-slug>?token=<media_token>
```

- URL 不包含用户名和密码。外部播放只使用静态 `auth.media_token`；内部 FFmpeg 仅向回环地址上的临时发布端口推流，发布权限绑定当前活动流且只接受本机回环连接，不在 URL 或进程参数中携带额外令牌。播放 URL 的查询参数携带媒体 Token，请勿公开传播或写入共享日志。

## API 速查

所有 JSON 字段使用 camelCase。

| 方法与路径 | 权限 | 用途 |
|---|---|---|
| `GET /healthz` | 公开 | 最小存活检查 |
| `POST /api/auth/login` | 公开 | `{ "password": "..." }`，设置会话 Cookie |
| `POST /api/auth/logout` | 公开 | 清除当前会话 |
| `GET /api/auth/session` | 公开 | 查询当前会话状态 |
| `GET /api/status` | 管理 | 账号、设备、直播、云台汇总 |
| `GET/POST /api/accounts` | 管理 | 列出/新增账号 |
| `PUT/DELETE /api/accounts/{id}` | 管理 | 修改/删除账号 |
| `POST /api/accounts/{id}/refresh` | 管理 | 刷新单账号设备 |
| `POST /api/refresh` | 管理 | 并发刷新全部账号 |
| `GET /api/cameras` | 管理 | 聚合摄像头列表，可加 `?account=id` |
| `PATCH /api/cameras/{account}/{mac}` | 管理 | 别名、启停、`reset: true` 恢复默认 |
| `POST /api/cameras/{account}/{mac}/live/start` | 管理 | 预热中继并返回代理路径 |
| `POST /api/cameras/{account}/{mac}/live/stop` | 管理 | 停止该摄像头中继 |
| `GET /api/cameras/{account}/{mac}/status` | 管理 | 中继与云台状态 |
| `GET /api/cameras/{account_id}/{mac_id}/gateway/status` | 管理 | 网关状态；不含播放 URL 或 token |
| `POST /api/cameras/{account_id}/{mac_id}/gateway/start` | 管理 | 启动该摄像头转码并发布 RTMP/RTSP |
| `POST /api/cameras/{account_id}/{mac_id}/gateway/stop` | 管理 | 停止该摄像头网关流 |
| `POST /api/cameras/{account_id}/{mac_id}/gateway/share` | 管理 | 按需临时返回带 `media_token` 的 RTMP/RTSP URL |
| `POST /api/cameras/{account}/{mac}/ptz/start` | 管理 | 开始移动 |
| `POST /api/cameras/{account}/{mac}/ptz/stop` | 管理 | 立即停止 |
| `POST /api/cameras/{account}/{mac}/ptz/move` | 管理 | 移动指定时长后自动停止 |
| `GET /stream/{account}/{mac}.ts` | 会话/管理/媒体 | HTTP MPEG-TS 代理流 |

网关管理接口同样接受网页登录会话或管理 Bearer Token，只读 `media_token` 不能调用。`gateway/share` 是唯一返回播放 URL（含 `media_token`）的接口；普通状态接口只返回运行状态，不返回 URL 或 token。

### 云台 API 示例

```powershell
$headers = @{ Authorization = "Bearer $env:CM_ADMIN_TOKEN" }
$body = @{ direction = "up"; speed = 5; durationMs = 500 } | ConvertTo-Json

Invoke-RestMethod `
  -Method Post `
  -Uri "http://127.0.0.1:18082/api/cameras/home/4650682000165196/ptz/move" `
  -Headers $headers `
  -ContentType "application/json" `
  -Body $body
```

- `direction`：`up/down/left/right`，也接受 `1/2/3/4`；对应上游 `1/2/3/4`。
- `speed`：`1..10`，默认 `5`。
- `durationMs`：`10..3000`；`move` 默认 500 ms，`start` 默认 3000 ms。
- `start` 后服务端必定在最长 3 秒安排自动 `stop`；新方向、显式停止、停用/删除账号或进程退出都会先尝试停止旧动作。

## 网关故障排查

- **FFmpeg 不可用**：在运行服务的同一环境中执行 `ffmpeg -version`、`where.exe ffmpeg`，并检查编码器：

  ```powershell
  ffmpeg -version
  ffmpeg -hide_banner -encoders | Select-String -Pattern "libx264"
  where.exe ffmpeg
  ```

  若找不到命令或未包含 `libx264`，请安装完整版 FFmpeg，或将 `gateway.ffmpeg` 设为绝对路径（TOML 中可使用正斜杠，如 `"C:/ffmpeg/bin/ffmpeg.exe"`），然后重启服务。
- **端口占用**：默认使用 TCP `1935`（RTMP）和 `8554`（RTSP）。检查监听进程：

  ```powershell
  Get-NetTCPConnection -LocalPort 1935,8554 -State Listen -ErrorAction SilentlyContinue |
    Select-Object LocalAddress, LocalPort, OwningProcess
  ```

  若端口冲突，停止占用端口的程序或修改 `gateway.rtmp_port` / `gateway.rtsp_port`，然后重启服务并重新调用 `gateway/share` 获取新地址。
- **跨机器无法播放**：先在服务所在机器用返回的本机地址测试，以区分转码问题和网络问题。跨机器时需同时设置可达的 `gateway.bind`、正确的 `gateway.advertise_host`、显式开启 `allow_remote = true`，并放行防火墙 TCP 端口。管理员 PowerShell 仅向本地子网放行示例：

  ```powershell
  New-NetFirewallRule -DisplayName "CMCamara Gateway" -Direction Inbound -Action Allow -Protocol TCP -LocalPort 1935,8554 -RemoteAddress LocalSubnet
  ```

  仅在可信网络使用，不要把 RTMP/RTSP 端口暴露到公网。
- **没有声音**：先确认上游源流本身包含音轨，并确认 FFmpeg 同时支持 `libx264` 与 `aac` 编码器：

  ```powershell
  ffmpeg -hide_banner -encoders | Select-String -Pattern "libx264", " aac "
  ```

  再检查播放器是否选择了音轨；源流无音轨时网关会按设计输出纯视频。
- **播放器提示鉴权失败**：确认使用的是 `gateway/share` 返回的完整地址，并保留 `?token=<media_token>`；URL 不含用户名和密码，不需要额外填写账号。

## 安全边界

- 不启用通配 CORS；网页只允许同源脚本、样式、连接与媒体。
- 请求正文上限 64 KB；敏感响应 `Cache-Control: no-store`。
- 上游 HTTP 客户端只跟随 scheme、主机和端口完全相同的重定向，不会把网页 Token、Cookie、设备 JWT 等鉴权头转发到其他来源。
- 错误响应只包含固定、脱敏后的上游错误类别，不返回上游 URL、JWT、Cookie 或网页 Token。
- 上游设备控制面仅允许 HTTPS；仅回环测试地址允许 HTTP。
- `SecretString` 的 `Debug` 输出固定为 `<redacted>`；配置序列化只发生在显式落盘路径。
- 加载、新建和替换配置时都会收紧 ACL/`0600` 权限；新文件先在空文件上收紧权限，再写入秘密内容。
- 网关默认仅监听回环地址；跨机器访问必须显式开启 `allow_remote`、限制防火墙来源并位于可信网络。分享 URL 携带静态 `auth.media_token`，应按凭据保护；内部发布端口只绑定 `127.0.0.1` 且不接受播放连接，外部 RTMP 端口不接受发布连接。
- 真实配置中的本地密码/Token 和上游网页 Token 仍是高价值凭证；配置泄露等同于访问权限泄露。

## 测试

`cargo test` 包含：

- MD5 签名固定向量、宽松设备字段解析、方向别名、同源重定向策略、刷新元数据；
- TS 包对齐、PAT/PMT、HEVC/H.264 关键帧识别与关键帧前过滤；
- 多账号配置校验、重复 ID、回环限制、私有配置创建与原子替换；
- 真实 FFmpeg 网关端到端测试：合成带 1 kHz 音轨的 MPEG-TS 经本地 mock 上游与 Rust 代理，验证 RTMP/RTSP 鉴权、视频与音频解码、错误 Token 拒绝、并发上限、停止和端口释放；
- 本地 mock 上游端到端测试：密码登录、HttpOnly Cookie、管理/媒体 Token 隔离、跨源与 Host 校验、Basic 挑战、跨域重定向拒绝、多账号刷新、重复 MAC 隔离、配置保留秘密、账号增删、摄像头停用/重置、两路并发代理流、keepalive、空闲停止与重启、取消云台启动与慢响应超时后的保护停止、关停闸门和会话注销。

集成测试只使用伪凭证、合成媒体与本地 mock 服务，不会访问真实摄像头。
