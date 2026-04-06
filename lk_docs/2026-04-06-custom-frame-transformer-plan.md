# Custom FrameTransformer (Insertable Streams) — Native only

**Date:** 2026-04-06
**Focus Area:** libwebrtc / E2EE / FrameTransformer

## Approach: External Crate + Minimal Upstream Accessor

Instead of modifying 14 files in `webrtc-sys` and `libwebrtc` (old plan), the new approach splits into:
- **Upstream (rust-sdks):** Add `pub fn sys_handle()` accessor to `RtpSender`/`RtpReceiver` — 4 files, ~14 lines, 0 breaking changes
- **External crate (lk-frame-transformer):** Contains all C++, cxx bridge, safe Rust API — separate directory/repo

### Why not entirely external?

`libwebrtc::RtpSender` has field `pub(crate) handle` → `pub(crate) sys_handle` — cannot access `SharedPtr<webrtc_sys::rtp_sender::ffi::RtpSender>` from an external crate. A minimal accessor is required.

**Precedent in the codebase:** Many types already have `pub fn sys_handle()`:
- `native/video_track.rs:30`, `native/audio_track.rs:30`
- `native/video_source.rs:91`, `native/audio_source.rs:68`
- `native/video_frame.rs` (7 instances)

Only `RtpSender`, `RtpReceiver`, `MediaStreamTrack` use `pub(crate)` — an inconsistent pattern. Adding an accessor fixes this for consistency.

## Objectives

- [x] Understand the `webrtc-sys` (unsafe FFI) vs `libwebrtc` (safe wrapper) architecture
- [x] Confirm `FrameTransformerInterface` is not yet exposed to Rust (TODO `rtp_sender.h:36`, `rtp_receiver.h:38`)
- [x] Confirm `FrameCryptor` uses `SetEncoderToPacketizerFrameTransformer` / `SetDepacketizerToDecoderFrameTransformer` — the API that needs to be exposed
- [x] Analyze visibility: `pub(crate)` on `sys_handle` blocks access from external crates
- [x] Confirm C++ header `rtp_sender.h` exposes `rtc_sender()` → can call `SetEncoderToPacketizerFrameTransformer()` from new C++
- [x] Confirm cxx supports cross-crate type references (pattern from `frame_cryptor.rs` referencing `RtpSender`/`RtpReceiver`)
- [x] Create plan for Option A: external crate + minimal upstream accessor
- [x] Implement

## Decisions Made

| Decision | Rationale |
|---|---|
| Native only, no wasm32 support | wasm32 web module currently uses `unimplemented!()` |
| Sync transform first, async in phase 2 | Simpler; most use cases (ChaCha20) are sync |
| `Arc<dyn FrameTransform>` trait pattern | Consistent with `RtcFrameCryptorObserver` in the codebase |
| External crate instead of modifying upstream | Minimizes upstream changes; standalone crate is reusable |
| Free functions `attach_to_sender/receiver` instead of methods on RtpSender | No need to modify `RtpSender`/`RtpReceiver` class, follows the `new_frame_cryptor_for_rtp_sender()` pattern |
| Accessor `pub fn sys_handle()` instead of `pub` field | Safer, consistent with `video_track.rs`, `audio_track.rs`... |

## Issues & Constraints

| Issue | Resolution | Status |
|---|---|---|
| `sys_handle` is `pub(crate)` on `RtpSender`/`RtpReceiver` | Add `pub fn sys_handle()` accessor — 4 files, ~14 lines | ✅ Done |
| `FrameTransformerInterface` not yet exposed to Rust | Create C++ wrapper + cxx bridge in a new crate | ✅ Done |
| `FrameCryptor` and custom `FrameTransformer` share the same slot | Clearly documented: only 1 active at a time | ✅ Documented |
| New crate needs include path to `webrtc-sys/include/` | Use `CARGO_MANIFEST_DIR` + relative path to webrtc-sys headers | ✅ Done |
| C++ linking — both crates link the same `libwebrtc.a` | Separate namespace `lk_ext`, no symbol conflicts | ✅ Done |
| `NativeFrameTransformer` inherits `RefCountInterface` → cannot use `std::shared_ptr` directly | Added `FrameTransformerHandle` wrapper class, uses `webrtc::make_ref_counted<>` internally | ✅ Done |
| cxx requires `Pin<&mut>` for mutable C++ references | Use `Pin<&mut TransformableFrameWrapper>` instead of `&mut` | ✅ Done |
| cxx bridge namespace must match C++ namespace of cross-crate types | Bridge namespace = `livekit_ffi` (for RtpSender/RtpReceiver), `#[namespace = "lk_ext"]` per item for new types | ✅ Done |

---

## Implementation Plan

### Part 1: Upstream Changes (rust-sdks) — 4 files, ~14 lines ✅

Add `pub fn sys_handle()` accessor, consistent with the pattern in `native/video_track.rs:30`.

#### File 1: `libwebrtc/src/native/rtp_sender.rs`

```rust
// Add to impl RtpSender (after line 30)
pub fn sys_handle(&self) -> SharedPtr<sys_rs::ffi::RtpSender> {
    self.sys_handle.clone()
}
```

#### File 2: `libwebrtc/src/rtp_sender.rs`

```rust
// Add to impl RtpSender (after line 46)
#[cfg(not(target_arch = "wasm32"))]
pub fn sys_handle(&self) -> cxx::SharedPtr<webrtc_sys::rtp_sender::ffi::RtpSender> {
    self.handle.sys_handle()
}
```

#### File 3: `libwebrtc/src/native/rtp_receiver.rs`

```rust
// Add to impl RtpReceiver (after line 29)
pub fn sys_handle(&self) -> SharedPtr<sys_rr::ffi::RtpReceiver> {
    self.sys_handle.clone()
}
```

#### File 4: `libwebrtc/src/rtp_receiver.rs`

```rust
// Add to impl RtpReceiver (after line 38)
#[cfg(not(target_arch = "wasm32"))]
pub fn sys_handle(&self) -> cxx::SharedPtr<webrtc_sys::rtp_receiver::ffi::RtpReceiver> {
    self.handle.sys_handle()
}
```

---

### Part 2: External Crate — `lk-frame-transformer` ✅

#### Directory Structure

```
lk-frame-transformer/
├── Cargo.toml
├── build.rs
├── include/
│   └── lk_ext/
│       └── frame_transformer.h
├── src/
│   ├── lib.rs
│   ├── sys.rs                      ← #[cxx::bridge]
│   ├── frame_transformer.cpp       ← C++ implementation
│   └── api.rs                      ← Safe Rust public API
└── examples/
    └── noop_transform.rs
```

#### Step 1: `Cargo.toml` ✅

```toml
[package]
name = "lk-frame-transformer"
version = "0.1.0"
edition = "2021"
license = "Apache-2.0"
description = "Custom FrameTransformer (Insertable Streams) for LiveKit Rust SDK"
repository = "https://github.com/livekit/rust-sdks"

[dependencies]
webrtc-sys = { path = "../webrtc-sys" }
libwebrtc = { path = "../libwebrtc" }
cxx = "1.0"
thiserror = "2"

[build-dependencies]
webrtc-sys-build = { path = "../webrtc-sys/build" }
cxx-build = "1.0"
```

#### Step 2: `build.rs` ✅

```rust
use std::{env, path};

fn main() {
    if env::var("DOCS_RS").is_ok() {
        return;
    }

    let webrtc_dir = webrtc_sys_build::webrtc_dir();
    if !webrtc_dir.exists() {
        webrtc_sys_build::download_webrtc().unwrap();
    }

    let webrtc_include = webrtc_dir.join("include");

    // Path to webrtc-sys headers (livekit/rtp_sender.h etc.)
    let manifest_dir = env::var("CARGO_MANIFEST_DIR").unwrap();
    let webrtc_sys_include = path::PathBuf::from(&manifest_dir).join("../webrtc-sys/include");

    // Path to cxx-generated headers from webrtc-sys (webrtc-sys/src/*.rs.h).
    // cxx-build places these in `target/cxxbridge/` at the workspace root.
    let out_dir = path::PathBuf::from(env::var("OUT_DIR").unwrap());
    let target_dir = out_dir
        .ancestors()
        .find(|p| p.file_name().map_or(false, |n| n == "debug" || n == "release"))
        .expect("could not find target/debug or target/release")
        .parent()
        .expect("could not find target dir");
    let cxxbridge_dir = target_dir.join("cxxbridge");

    let mut builder = cxx_build::bridge("src/sys.rs");
    builder.file("src/frame_transformer.cpp");
    builder.includes(&[
        path::PathBuf::from("include"),
        webrtc_sys_include,
        cxxbridge_dir,
        webrtc_include.clone(),
        webrtc_include.join("third_party/abseil-cpp/"),
    ]);

    for (key, value) in webrtc_sys_build::webrtc_defines() {
        builder.define(key.as_str(), value.as_deref());
    }

    builder.std("c++20");
    builder.warnings(false);
    builder.compile("lk_frame_transformer");

    println!("cargo:rerun-if-changed=src/frame_transformer.cpp");
    println!("cargo:rerun-if-changed=include/lk_ext/frame_transformer.h");
}
```

**Differences from the original plan:**
- Uses `CARGO_MANIFEST_DIR` + relative path instead of `DEP_WEBRTC_SYS_INCLUDE`
- Added `cxxbridge_dir` (resolved from `OUT_DIR`) — needed for cross-crate cxx header includes
- Added `rerun-if-changed` directives
- Added `warnings(false)` for clean build output

#### Step 3: C++ Header — `include/lk_ext/frame_transformer.h` ✅

```cpp
/*
 * Copyright 2026 LiveKit, Inc.
 * Apache-2.0 License
 */

#pragma once

#include <memory>

#include "api/frame_transformer_interface.h"
#include "api/make_ref_counted.h"
#include "api/scoped_refptr.h"
#include "livekit/rtp_sender.h"
#include "livekit/rtp_receiver.h"
#include "rust/cxx.h"

namespace lk_ext {

class RustFrameTransformHandler;
class TransformableFrameWrapper;

// Implements webrtc::FrameTransformerInterface, delegates Transform()
// to a Rust callback via cxx.
// Must be created via webrtc::make_ref_counted<> since it inherits from
// RefCountInterface (through FrameTransformerInterface).
class NativeFrameTransformer : public webrtc::FrameTransformerInterface {
 public:
  explicit NativeFrameTransformer(
      rust::Box<RustFrameTransformHandler> handler);
  ~NativeFrameTransformer() override;

  void Transform(
      std::unique_ptr<webrtc::TransformableFrameInterface> frame) override;
  void RegisterTransformedFrameCallback(
      webrtc::scoped_refptr<webrtc::TransformedFrameCallback> cb) override;
  void RegisterTransformedFrameSinkCallback(
      webrtc::scoped_refptr<webrtc::TransformedFrameCallback> cb,
      uint32_t ssrc) override;
  void UnregisterTransformedFrameCallback() override;
  void UnregisterTransformedFrameSinkCallback(uint32_t ssrc) override;

 private:
  rust::Box<RustFrameTransformHandler> handler_;
  webrtc::scoped_refptr<webrtc::TransformedFrameCallback> callback_;
};

// Safe wrapper around webrtc::TransformableFrameInterface.
// Exposes frame metadata and payload to Rust.
class TransformableFrameWrapper {
 public:
  explicit TransformableFrameWrapper(
      std::unique_ptr<webrtc::TransformableFrameInterface> frame);

  rust::Slice<const uint8_t> get_data() const;
  void set_data(rust::Slice<const uint8_t> data);
  uint32_t get_ssrc() const;
  uint32_t get_timestamp() const;
  uint8_t get_payload_type() const;
  rust::String get_mime_type() const;
  bool is_sender_frame() const;

  std::unique_ptr<webrtc::TransformableFrameInterface> release();

 private:
  std::unique_ptr<webrtc::TransformableFrameInterface> frame_;
};

// Handle class exposed to Rust via cxx (std::shared_ptr-compatible).
// Owns a ref-counted NativeFrameTransformer internally.
// Needed because NativeFrameTransformer inherits RefCountInterface
// and cannot be used with std::shared_ptr directly.
class FrameTransformerHandle {
 public:
  explicit FrameTransformerHandle(
      rust::Box<RustFrameTransformHandler> handler);

  webrtc::scoped_refptr<NativeFrameTransformer> transformer() const {
    return transformer_;
  }

 private:
  webrtc::scoped_refptr<NativeFrameTransformer> transformer_;
};

// --- Free functions exposed to Rust via cxx ---

std::shared_ptr<FrameTransformerHandle> new_frame_transformer(
    rust::Box<RustFrameTransformHandler> handler);

void attach_to_sender(
    std::shared_ptr<livekit_ffi::RtpSender> sender,
    std::shared_ptr<FrameTransformerHandle> handle);

void attach_to_receiver(
    std::shared_ptr<livekit_ffi::RtpReceiver> receiver,
    std::shared_ptr<FrameTransformerHandle> handle);

}  // namespace lk_ext
```

**Differences from the original plan:**
- Added `FrameTransformerHandle` wrapper class — needed because `NativeFrameTransformer` inherits `RefCountInterface` and cannot be used with `std::shared_ptr` directly. The handle uses `webrtc::make_ref_counted<>` internally and is exposed to Rust via `std::shared_ptr<FrameTransformerHandle>`
- Uses `webrtc::scoped_refptr` instead of `rtc::scoped_refptr` (newer API)
- Added `api/make_ref_counted.h`, `api/scoped_refptr.h` includes

#### Step 4: C++ Implementation — `src/frame_transformer.cpp` ✅

```cpp
/*
 * Copyright 2026 LiveKit, Inc.
 * Apache-2.0 License
 */

#include "lk_ext/frame_transformer.h"
#include "lk-frame-transformer/src/sys.rs.h"

namespace lk_ext {

// --- NativeFrameTransformer ---

NativeFrameTransformer::NativeFrameTransformer(
    rust::Box<RustFrameTransformHandler> handler)
    : handler_(std::move(handler)) {}

NativeFrameTransformer::~NativeFrameTransformer() = default;

void NativeFrameTransformer::Transform(
    std::unique_ptr<webrtc::TransformableFrameInterface> frame) {
  auto wrapper = std::make_unique<TransformableFrameWrapper>(std::move(frame));
  // Delegate to Rust handler — user transforms payload in-place
  handler_->on_transform(*wrapper);
  // Forward transformed frame back into the WebRTC pipeline
  if (auto f = wrapper->release()) {
    if (callback_) {
      callback_->OnTransformedFrame(std::move(f));
    }
  }
}

void NativeFrameTransformer::RegisterTransformedFrameCallback(
    webrtc::scoped_refptr<webrtc::TransformedFrameCallback> cb) {
  callback_ = std::move(cb);
}

void NativeFrameTransformer::RegisterTransformedFrameSinkCallback(
    webrtc::scoped_refptr<webrtc::TransformedFrameCallback> cb, uint32_t) {
  callback_ = std::move(cb);
}

void NativeFrameTransformer::UnregisterTransformedFrameCallback() {
  callback_ = nullptr;
}

void NativeFrameTransformer::UnregisterTransformedFrameSinkCallback(uint32_t) {
  callback_ = nullptr;
}

// --- TransformableFrameWrapper ---

TransformableFrameWrapper::TransformableFrameWrapper(
    std::unique_ptr<webrtc::TransformableFrameInterface> frame)
    : frame_(std::move(frame)) {}

rust::Slice<const uint8_t> TransformableFrameWrapper::get_data() const {
  auto data = frame_->GetData();
  return rust::Slice<const uint8_t>(data.data(), data.size());
}

void TransformableFrameWrapper::set_data(rust::Slice<const uint8_t> data) {
  frame_->SetData(webrtc::ArrayView<const uint8_t>(data.data(), data.size()));
}

uint32_t TransformableFrameWrapper::get_ssrc() const {
  return frame_->GetSsrc();
}

uint32_t TransformableFrameWrapper::get_timestamp() const {
  return frame_->GetTimestamp();
}

uint8_t TransformableFrameWrapper::get_payload_type() const {
  return frame_->GetPayloadType();
}

rust::String TransformableFrameWrapper::get_mime_type() const {
  return frame_->GetMimeType();
}

bool TransformableFrameWrapper::is_sender_frame() const {
  return frame_->GetDirection() ==
         webrtc::TransformableFrameInterface::Direction::kSender;
}

std::unique_ptr<webrtc::TransformableFrameInterface>
TransformableFrameWrapper::release() {
  return std::move(frame_);
}

// --- FrameTransformerHandle ---

FrameTransformerHandle::FrameTransformerHandle(
    rust::Box<RustFrameTransformHandler> handler)
    : transformer_(
          webrtc::make_ref_counted<NativeFrameTransformer>(std::move(handler))) {
}

// --- Free functions ---

std::shared_ptr<FrameTransformerHandle> new_frame_transformer(
    rust::Box<RustFrameTransformHandler> handler) {
  return std::make_shared<FrameTransformerHandle>(std::move(handler));
}

void attach_to_sender(
    std::shared_ptr<livekit_ffi::RtpSender> sender,
    std::shared_ptr<FrameTransformerHandle> handle) {
  // Same pattern as frame_cryptor.cpp:93
  sender->rtc_sender()->SetEncoderToPacketizerFrameTransformer(
      handle->transformer());
}

void attach_to_receiver(
    std::shared_ptr<livekit_ffi::RtpReceiver> receiver,
    std::shared_ptr<FrameTransformerHandle> handle) {
  // Same pattern as frame_cryptor.cpp:115
  receiver->rtc_receiver()->SetDepacketizerToDecoderFrameTransformer(
      handle->transformer());
}

}  // namespace lk_ext
```

**Differences from the original plan:**
- Uses `webrtc::scoped_refptr` instead of `rtc::scoped_refptr`
- Uses `webrtc::ArrayView` instead of `rtc::ArrayView`
- Added `FrameTransformerHandle` class — creates `NativeFrameTransformer` via `webrtc::make_ref_counted<>`
- `attach_to_sender`/`attach_to_receiver` receive `FrameTransformerHandle` instead of `NativeFrameTransformer` directly, calling `handle->transformer()` to get the scoped_refptr

#### Step 5: Rust cxx bridge — `src/sys.rs` ✅

```rust
// Copyright 2026 LiveKit, Inc.
// Apache-2.0 License

pub(crate) use crate::api::RustFrameTransformHandler;

#[cxx::bridge(namespace = "livekit_ffi")]
pub(crate) mod ffi {
    extern "C++" {
        include!("livekit/rtp_sender.h");
        include!("livekit/rtp_receiver.h");

        // Cross-crate type reference from webrtc-sys
        type RtpSender = webrtc_sys::rtp_sender::ffi::RtpSender;
        type RtpReceiver = webrtc_sys::rtp_receiver::ffi::RtpReceiver;
    }

    unsafe extern "C++" {
        include!("lk_ext/frame_transformer.h");

        #[namespace = "lk_ext"]
        type FrameTransformerHandle;
        #[namespace = "lk_ext"]
        type TransformableFrameWrapper;

        #[namespace = "lk_ext"]
        fn new_frame_transformer(
            handler: Box<RustFrameTransformHandler>,
        ) -> SharedPtr<FrameTransformerHandle>;

        #[namespace = "lk_ext"]
        fn attach_to_sender(
            sender: SharedPtr<RtpSender>,
            handle: SharedPtr<FrameTransformerHandle>,
        );

        #[namespace = "lk_ext"]
        fn attach_to_receiver(
            receiver: SharedPtr<RtpReceiver>,
            handle: SharedPtr<FrameTransformerHandle>,
        );

        // TransformableFrameWrapper methods
        fn get_data(self: &TransformableFrameWrapper) -> &[u8];
        fn set_data(self: Pin<&mut TransformableFrameWrapper>, data: &[u8]);
        fn get_ssrc(self: &TransformableFrameWrapper) -> u32;
        fn get_timestamp(self: &TransformableFrameWrapper) -> u32;
        fn get_payload_type(self: &TransformableFrameWrapper) -> u8;
        fn get_mime_type(self: &TransformableFrameWrapper) -> String;
        fn is_sender_frame(self: &TransformableFrameWrapper) -> bool;
    }

    extern "Rust" {
        #[namespace = "lk_ext"]
        type RustFrameTransformHandler;

        #[namespace = "lk_ext"]
        fn on_transform(
            self: &RustFrameTransformHandler,
            frame: Pin<&mut TransformableFrameWrapper>,
        );
    }
}
```

**Differences from the original plan:**
- Bridge namespace = `livekit_ffi` (not `lk_ext`) — because the cross-crate type refs `RtpSender`/`RtpReceiver` live in the C++ namespace `livekit_ffi`
- Uses `#[namespace = "lk_ext"]` per item for new types/functions
- Type changed to `FrameTransformerHandle` instead of `NativeFrameTransformer`
- `set_data` uses `Pin<&mut TransformableFrameWrapper>` — required by cxx for mutable C++ references
- `on_transform` receives `Pin<&mut TransformableFrameWrapper>` instead of `&mut`
- Added `pub(crate) use crate::api::RustFrameTransformHandler;` to expose the type for the cxx bridge

#### Step 6: Safe Rust API — `src/api.rs` ✅

```rust
// Copyright 2026 LiveKit, Inc.
// Apache-2.0 License

use std::pin::Pin;
use std::sync::Arc;
use cxx::SharedPtr;
use crate::sys::ffi;

/// Direction of the encoded frame in the WebRTC pipeline
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameDirection {
    Send,
    Receive,
}

/// An encoded media frame (audio or video) passing through the WebRTC pipeline.
///
/// Provides access to the raw encoded payload and frame metadata.
/// Users can read and modify the payload via `data()` / `set_data()`.
pub struct EncodedFrame<'a> {
    inner: Pin<&'a mut ffi::TransformableFrameWrapper>,
}

impl<'a> EncodedFrame<'a> {
    pub fn data(&self) -> &[u8] { self.inner.get_data() }
    pub fn set_data(&mut self, data: &[u8]) { self.inner.as_mut().set_data(data); }
    pub fn ssrc(&self) -> u32 { self.inner.get_ssrc() }
    pub fn timestamp(&self) -> u32 { self.inner.get_timestamp() }
    pub fn payload_type(&self) -> u8 { self.inner.get_payload_type() }
    pub fn mime_type(&self) -> String { self.inner.get_mime_type() }
    pub fn direction(&self) -> FrameDirection {
        if self.inner.is_sender_frame() { FrameDirection::Send }
        else { FrameDirection::Receive }
    }
}

/// Trait for custom frame transformation.
///
/// Implement this to process encoded frames before they are sent
/// (encode side) or after they are received (decode side).
///
/// # Example: XOR "encryption"
/// ```ignore
/// struct XorTransform { key: u8 }
///
/// impl FrameTransform for XorTransform {
///     fn transform(&self, frame: &mut EncodedFrame) {
///         let data: Vec<u8> = frame.data().iter().map(|b| b ^ self.key).collect();
///         frame.set_data(&data);
///     }
/// }
/// ```
pub trait FrameTransform: Send + Sync {
    fn transform(&self, frame: &mut EncodedFrame);
}

/// Internal bridge: cxx callback → user trait
pub(crate) struct RustFrameTransformHandler {
    pub(crate) transform: Arc<dyn FrameTransform>,
}

impl RustFrameTransformHandler {
    pub(crate) fn on_transform(
        &self,
        mut frame: Pin<&mut ffi::TransformableFrameWrapper>,
    ) {
        let mut encoded = EncodedFrame { inner: frame.as_mut() };
        self.transform.transform(&mut encoded);
    }
}

/// A FrameTransformer that can be attached to `RtpSender` or `RtpReceiver`.
///
/// Wraps a user-provided `FrameTransform` implementation and bridges it
/// to the WebRTC `FrameTransformerInterface` via C++.
///
/// # Warning
/// Attaching a FrameTransformer **replaces** any existing FrameTransformer
/// or FrameCryptor on the same sender/receiver. Only one can be active
/// at a time — they share the same C++ slot
/// (`SetEncoderToPacketizerFrameTransformer` /
/// `SetDepacketizerToDecoderFrameTransformer`).
pub struct FrameTransformer {
    sys: SharedPtr<ffi::FrameTransformerHandle>,
}

impl FrameTransformer {
    /// Create a new FrameTransformer with the given transform implementation.
    pub fn new(transform: Arc<dyn FrameTransform>) -> Self {
        let handler = Box::new(RustFrameTransformHandler { transform });
        Self { sys: ffi::new_frame_transformer(handler) }
    }

    /// Attach to an RtpSender (encode side).
    pub fn attach_to_sender(&self, sender: &libwebrtc::rtp_sender::RtpSender) {
        ffi::attach_to_sender(sender.sys_handle(), self.sys.clone());
    }

    /// Attach to an RtpReceiver (decode side).
    pub fn attach_to_receiver(
        &self,
        receiver: &libwebrtc::rtp_receiver::RtpReceiver,
    ) {
        ffi::attach_to_receiver(receiver.sys_handle(), self.sys.clone());
    }
}
```

**Differences from the original plan:**
- `EncodedFrame.inner` uses `Pin<&'a mut ffi::TransformableFrameWrapper>` instead of `&'a mut`
- `set_data` calls `self.inner.as_mut().set_data(data)` — `as_mut()` is needed to reborrow the Pin
- `on_transform` receives `Pin<&mut>` instead of `&mut`, uses `frame.as_mut()` to create `EncodedFrame`
- `FrameTransformer.sys` type changed to `SharedPtr<ffi::FrameTransformerHandle>` instead of `SharedPtr<ffi::NativeFrameTransformer>`
- `RustFrameTransformHandler.transform` field is `pub(crate)` — needed for cxx bridge access

#### Step 7: `src/lib.rs` ✅

```rust
// Copyright 2026 LiveKit, Inc.
// Apache-2.0 License

mod sys;
mod api;

pub use api::{EncodedFrame, FrameDirection, FrameTransform, FrameTransformer};
```

---

## Files Summary

### Upstream (rust-sdks) — 4 files, +14 lines, 0 lines modified/deleted

| File | Change |
|---|---|
| `libwebrtc/src/native/rtp_sender.rs` | +3: `pub fn sys_handle() -> SharedPtr<...>` |
| `libwebrtc/src/rtp_sender.rs` | +4: `pub fn sys_handle()` with `cfg(not(wasm32))` |
| `libwebrtc/src/native/rtp_receiver.rs` | +3: `pub fn sys_handle() -> SharedPtr<...>` |
| `libwebrtc/src/rtp_receiver.rs` | +4: `pub fn sys_handle()` with `cfg(not(wasm32))` |

### External crate (lk-frame-transformer) — 7 files, ~460 lines

| File | Purpose | ~Lines |
|---|---|---|
| `Cargo.toml` | Dependencies on webrtc-sys, libwebrtc, cxx | 19 |
| `build.rs` | cxx-build + webrtc-sys-build include paths + cxxbridge dir | 68 |
| `include/lk_ext/frame_transformer.h` | C++ header: NativeFrameTransformer, FrameTransformerHandle, TransformableFrameWrapper | 113 |
| `src/frame_transformer.cpp` | C++ impl: Transform callback, FrameTransformerHandle, attach functions | 135 |
| `src/sys.rs` | cxx bridge: cross-crate type refs, per-item namespaces, Pin<&mut> | 74 |
| `src/api.rs` | Safe Rust: FrameTransform trait, EncodedFrame (Pin), FrameTransformer | 152 |
| `src/lib.rs` | Module root, re-exports | 20 |

## Key Technical Details

### C++ Pattern — Same as FrameCryptor

The `attach_to_sender` function follows the exact pattern from `frame_cryptor.cpp:247-258`:

```cpp
// frame_cryptor.cpp (existing — line 257)
sender->rtc_sender()  // Public C++ accessor → webrtc::RtpSenderInterface

// frame_transformer.cpp (new — same pattern)
void attach_to_sender(std::shared_ptr<livekit_ffi::RtpSender> sender, ...) {
  sender->rtc_sender()->SetEncoderToPacketizerFrameTransformer(transformer);
}
```

### Cross-crate cxx Type Reference

`src/sys.rs` references types from `webrtc-sys` crate — same pattern as `webrtc-sys/src/frame_cryptor.rs:106-108`:

```rust
extern "C++" {
    type RtpSender = webrtc_sys::rtp_sender::ffi::RtpSender;
    type RtpReceiver = webrtc_sys::rtp_receiver::ffi::RtpReceiver;
}
```

### Linking

The new crate compiles its own C++ but links the same `libwebrtc.a`. There are no symbol conflicts because the new C++ lives in a separate `lk_ext` namespace, distinct from `livekit_ffi`.

### FrameCryptor Conflict

Both `FrameCryptor` and custom `FrameTransformer` use the same C++ slot:
- **Sender:** `RtpSenderInterface::SetEncoderToPacketizerFrameTransformer()`
- **Receiver:** `RtpReceiverInterface::SetDepacketizerToDecoderFrameTransformer()`

Only **one** can be active per sender/receiver. Setting a custom transformer replaces any existing FrameCryptor, and vice versa.

## User Code Example

```rust
use lk_frame_transformer::{FrameTransform, FrameTransformer, EncodedFrame};
use std::sync::Arc;

struct MyChaCha20Transform { /* key material */ }

impl FrameTransform for MyChaCha20Transform {
    fn transform(&self, frame: &mut EncodedFrame) {
        let encrypted = chacha20_encrypt(frame.data(), &self.key);
        frame.set_data(&encrypted);
    }
}

// Attach to sender from Room event:
let transformer = FrameTransformer::new(Arc::new(MyChaCha20Transform { ... }));
let sender = transceiver.sender();
transformer.attach_to_sender(&sender);
```

## Next Steps

1. ~~**High:** Implement Part 1 — upstream accessor (4 files, ~14 lines)~~ ✅ Done
2. ~~**High:** Implement Part 2 Steps 1-7 — C++ + cxx bridge + safe API~~ ✅ Done
3. ~~**Medium:** Noop example, verify build + link~~ ✅ Done
4. ~~**Medium:** E2E test with 2 peers + noop transform~~ ✅ Done
5. ~~**Low:** Phase 2 — async transform support~~ ✅ Done
6. ~~**Low:** ChaCha20-Poly1305 example using `chacha20poly1305` crate~~ ✅ Done

