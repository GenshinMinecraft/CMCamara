# CMCamara

**CMCamara** 用于 移动爱家 / 和家亲 监控摄像头视频流逆向

## 核心特性

- **易于管理**：具备管理、监看网页，提供 API、RTMP / RTSP / TS 原始流，易于与其他服务结合 (HA 等)
- **多账号、多摄像头**：可一次性登录多个账号，一个账号下同时管理多个摄像头，均可处理
- **全部走服务器代理**：由于上游限制，只能实现由服务器后端代理请求
- **调节云台**：支持云台调节，同样逆向自官方 API
- **不携带电池**: 只使用 HTTP MPEG-TS 中继时不需要 FFmpeg

## 配置

参见 [`config.example.toml`](https://github.com/GenshinMinecraft/CMCamara/blob/main/config.example.toml)，或者直接不携带配置文件启动即可自动创建

## Docker

镜像：`genshinminecraft/cmcamara`（`linux/amd64` / `linux/arm64`，内置 FFmpeg）

```sh
docker run -d --name cmcamara \
  -p 9092:9092 -p 1935:1935 -p 8554:8554 \
  -v cmcamara-config:/config \
  genshinminecraft/cmcamara
```

首次启动且 `/config/config.toml` 不存在时，会自动生成随机登录密码与 Token 并打印到容器日志（`docker logs cmcamara`），监听地址自动调整为 `0.0.0.0`。控制台地址：`http://<主机>:9092/`。挂载已有配置文件时，需自行设置 `server.bind = "0.0.0.0:9092"`、`server.allow_remote = true`（以及需要网关时的 `gateway.bind = "0.0.0.0"`）。

## 网页控制台

控制台是 NSH（Native Shell）TSX 应用，源码在 [`frontend/`](./frontend)，产物以 WebAssembly 版本打包后由本服务从根路径直接提供（`build.rs` 内嵌 `static/console/`）。播放器页面位于 `/player`，由服务端提供、内嵌 mpegts.js，通过 WebView 与控制台双向通信。修改前端后执行：

```sh
cd frontend && bash sync-dist.sh && cd ..
cargo build --release
```

## 播放地址

### MPEG-TS 视频流

```text
http://[HOST]:[PORT]/stream/<account_id>/<mac_id>.ts?token=<media_token>
```

也支持 HTTP Basic，密码为 `media_token`，用户名任意（未带凭据时返回标准 `WWW-Authenticate: Basic` 挑战）；或 `Authorization: Bearer <media_token>`。查询参数只接受媒体 Token，管理 Token 放在 URL 中会被拒绝。

### 网关与 RTMP/RTSP 播放（源流直通）

**若需要 RTMP/RTSP 播放，必须配置 FFmpeg 以及在配置文件中打开网关开关。网关默认直接复制源流（`-c copy`），不重编码；遇到不兼容编码时自动兜底转码。**

```text
rtmp://[HOST]:[PORT]/cmcamara/<opaque-slug>?token=<media_token>
rtsp://[HOST]:[PORT]/cmcamara/<opaque-slug>?token=<media_token>
```