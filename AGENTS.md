# AGENTS.md

## Project Overview

LiveKit Rust SDKs — a Cargo workspace providing both a standalone Rust client SDK for real-time audio/video/data (`livekit`) and the shared core that powers LiveKit's Python, Node.js, Unity, and other platform SDKs via FFI (`livekit-ffi`).

## Crate Architecture (dependency order, low → high)

| Crate | Role |
|---|---|
| `webrtc-sys` | Unsafe C++/CXX bindings to libwebrtc (auto-downloaded prebuilt binary). `.rs` + `.cpp` pairs in `src/`. |
| `libwebrtc` | Safe Rust wrapper over `webrtc-sys`. Has a `native/` and `web/` backend (wasm32 vs native). |
| `livekit-protocol` | Protobuf-generated types from `protocol/protobufs/` (uses `prost`). Regenerate with `livekit-protocol/generate_proto.sh` (requires `protoc-gen-prost`, `protoc-gen-prost-serde`). |
| `livekit-runtime` | Async runtime abstraction — exactly one of `tokio`, `async`, or `dispatcher` features may be active (compile error otherwise). |
| `livekit-api` | Server-side APIs: access tokens, room/egress/ingress services, signal client, webhooks. |
| `livekit-datatrack` | Internal crate for data track logic; not published for direct use. |
| `livekit` | The main client SDK crate. Core types live in `livekit/src/room/` (Room, Participant, Track, Publication, E2EE, data streams). |
| `livekit-ffi` | FFI layer: protobuf-based request/response protocol (`livekit-ffi/protocol/*.proto`), C ABI entry points in `cabi.rs`, request dispatch in `server/`. Compiled as `staticlib` + `cdylib`. |
| `livekit-uniffi` | Experimental UniFFI-based bindings (Swift, Node). Build with `cargo make swift-package` or `cargo make node-package`. |
| `imgproc`, `soxr-sys`, `yuv-sys` | Image/audio processing helpers and sys crates. |

## Build & Platform Requirements

- **libwebrtc is auto-downloaded** during build (`webrtc-sys-build::download_webrtc()`). No manual fetch needed.
- **macOS/iOS**: `-ObjC` linker flag is required (configured in `.cargo/config.toml` and `build.rs` files). Without it you get `NSInvalidArgumentException` at runtime.
- **Linux aarch64**: requires `lld` linker (configured in `.cargo/config.toml`).
- **Linux**: needs `pkg-config` + `glib-2.0`/`gobject-2.0`/`gio-2.0` dev headers. Optional VAAPI (x86) and CUDA (x86/arm) for hardware codecs.
- **Windows**: uses static CRT (`+crt-static` in `.cargo/config.toml`).
- **Android**: needs NDK toolchain; `jni` crate for JNI integration.
- When adding `livekit` as a dependency in an external project, copy the relevant `rustflags` from `.cargo/config.toml`.

## Key Commands

```sh
# Build the main SDK
cargo build -p livekit

# Build FFI (produces .a / .so / .dylib)
cargo build -p livekit-ffi

# Run unit tests (no server needed)
cargo test -p livekit

# Run E2E integration tests (requires local LiveKit server)
livekit-server --dev
cargo test -p livekit --features "default,__lk-e2e-test" -- --nocapture

# Run peer connection signaling tests (use --test-threads=1 to avoid flakiness)
cargo test -p livekit --features "__lk-e2e-test,native-tls" --test peer_connection_signaling_test -- --nocapture --test-threads=1

# Regenerate livekit-protocol protos
cd livekit-protocol && ./generate_proto.sh

# Format
cargo fmt
```

## Conventions & Patterns

- **Formatting**: `max_width = 100`, edition 2021 (`rustfmt.toml`). Run `cargo fmt` before committing.
- **Error handling**: Crate-local error enums with `thiserror`. Pattern: `RoomError`, `EngineError`, `FfiError`, each with `type XResult<T> = Result<T, XError>`.
- **Feature flags**: Internal-only features are prefixed with `__` (e.g., `__lk-e2e-test`, `__lk-internal`, `__rustls-tls`). Never enable these from external code.
- **Protobuf workflow**: `livekit-protocol` types come from the `protocol/protobufs/` submodule (shared with other LiveKit SDKs). `livekit-ffi` has its own `.proto` files in `livekit-ffi/protocol/` defining the FFI request/response/event protocol, compiled via `prost-build` in its `build.rs`.
- **CXX bridge pattern** (`webrtc-sys`): Each WebRTC concept has a paired `.rs` + `.cpp` file (e.g., `peer_connection.rs` + `peer_connection.cpp`). The `build.rs` enumerates both lists.
- **FFI architecture**: Foreign SDKs call `livekit_ffi_initialize` (C ABI) → send protobuf-encoded `FfiRequest` → get `FfiResponse` + async `FfiEvent` callbacks. The `FfiServer` (singleton via `lazy_static`) manages handle IDs for tracking objects across the FFI boundary.
- **Versioning**: Managed by [Knope](https://knope.tech/) (`knope.toml`). Each crate has its own version, changelog, and scoped conventional commit prefixes (e.g., `ffi:`, `protocol:`, `webrtc-sys:`).
- **Async runtime**: `livekit-runtime` abstracts over tokio/async-std/dispatcher. Default is tokio. The `livekit` crate currently requires tokio.

## Testing

- Unit tests: `cargo test -p <crate>` (no external dependencies).
- E2E tests require `--features __lk-e2e-test` and a running `livekit-server --dev` (default: `ws://localhost:7880`, key `devkey`, secret `secret`).
- V1 signaling tests need a LiveKit Cloud instance — set `LIVEKIT_URL`, `LIVEKIT_API_KEY`, `LIVEKIT_API_SECRET` env vars.
- Test files live in `livekit/tests/` with shared helpers in `livekit/tests/common/`.

