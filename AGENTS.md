# Repository Guidelines

## Project Structure & Module Organization

CMCamara is a single Rust 2024 binary/library that relays authenticated YDKJ/CM camera streams.

- `src/main.rs` defines the CLI (`serve`, `check-config`, `init-config`); `src/lib.rs` exports the service modules.
- `src/web.rs` and `src/auth.rs` handle routes and authentication. `src/upstream.rs`, `src/relay.rs`, and `src/ts.rs` handle device APIs, MPEG-TS proxying, and packet parsing. `src/ptz.rs` and `src/gateway.rs` implement camera control and the RTMP/RTSP gateway (stream copy by default, transcode fallback). `src/config.rs`, `src/secret.rs`, `src/state.rs`, and `src/error.rs` provide shared infrastructure.
- `static/` contains the packaged NSH web console (`static/console/`, embedded into the binary by `build.rs`), the WebView player page (`static/player.html` + `static/player.js`) and vendored `mpegts.js`. Regenerate `static/console/` with `frontend/sync-dist.sh` after changing the frontend.
- `frontend/` is the NSH TSX app (entry `frontend/App.tsx`, design tokens in `nsh.json`, `DESIGN.md` holds its motion inventory); build and verify it with `nsh check`, `nsh build`, `nsh test`, `nsh test --target windows`, and package the web target with `nsh package --target web`.
- `tests/integration.rs` contains end-to-end tests. `config.example.toml` documents configuration; `config.toml` is local and ignored.

## Build, Test, and Development Commands

Run from the repository root in PowerShell:

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
cargo run --release -- --config config.toml init-config
cargo run --release -- --config config.toml check-config
cargo run --release -- --config config.toml serve
```

`cargo test` runs unit tests plus mock-upstream and FFmpeg RTMP/RTSP integration tests. The FFmpeg test skips itself when `ffmpeg` is unavailable.

## Coding Style & Naming Conventions

Use standard `rustfmt` formatting (4 spaces, edition 2024) and standard Clippy; no custom configuration exists. Use `snake_case` for modules/functions, `PascalCase` for types, and `SCREAMING_SNAKE_CASE` for constants. JSON API fields use `camelCase`. Keep upstream access behind Rust endpoints; do not add a frontend framework or bundler.

## Testing Guidelines

Place focused unit tests in module-local `#[cfg(test)]` blocks and end-to-end tests in `tests/integration.rs`, using behavior-first names such as `authenticated_multi_account_proxy_and_ptz_end_to_end`. Tests must use fake credentials, local mock upstreams, and synthetic media—never real cameras or tokens. Add tests for changed behavior and run `cargo test`; there is no coverage threshold.

## Commit & Pull Request Guidelines

History contains only a short `v1` commit, so no detailed convention is established. Prefer concise imperative subjects such as `gateway: preserve audio track`, with a body for protocol or security changes. Pull requests should explain behavior and configuration/API changes, list validation commands, link issues, and include screenshots for `static/` changes. Never include credentials or `config.toml`.

## Security & Configuration

Keep all local secrets and upstream credentials in `config.toml` and process memory; never log or persist device JWTs, signed URLs, or session IDs. Preserve authentication boundaries, loopback defaults, same-origin checks, and response redaction. Set `secure_cookies = true` only behind HTTPS; keep it `false` for direct HTTP loopback use. RTMP/RTSP gateway support requires FFmpeg; the default path copies source streams (`-c copy`), with `libx264`/`aac` needed only for the fallback transcode.