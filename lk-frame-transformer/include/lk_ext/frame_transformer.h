/*
 * Copyright 2026 LiveKit, Inc.
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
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
class RustAsyncFrameTransformHandler;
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

// Calls sender->rtc_sender()->SetEncoderToPacketizerFrameTransformer().
// Same pattern as frame_cryptor.cpp:257.
void attach_to_sender(
    std::shared_ptr<livekit_ffi::RtpSender> sender,
    std::shared_ptr<FrameTransformerHandle> handle);

// Calls receiver->rtc_receiver()->SetDepacketizerToDecoderFrameTransformer().
// Same pattern as frame_cryptor.cpp:270.
void attach_to_receiver(
    std::shared_ptr<livekit_ffi::RtpReceiver> receiver,
    std::shared_ptr<FrameTransformerHandle> handle);

// =====================================================================
// Async transform support
// =====================================================================

// Wraps webrtc::TransformedFrameCallback for cross-thread forwarding
// from Rust async tasks back into the WebRTC pipeline.
class FrameCallbackHandle {
 public:
  explicit FrameCallbackHandle(
      webrtc::scoped_refptr<webrtc::TransformedFrameCallback> cb);

  void forward(std::unique_ptr<webrtc::TransformableFrameInterface> frame);

 private:
  webrtc::scoped_refptr<webrtc::TransformedFrameCallback> callback_;
};

// Async variant of NativeFrameTransformer.
// Transform() moves frame ownership to Rust and returns immediately.
// The Rust side is responsible for forwarding the frame back via
// forward_frame() after async processing completes.
class NativeAsyncFrameTransformer : public webrtc::FrameTransformerInterface {
 public:
  explicit NativeAsyncFrameTransformer(
      rust::Box<RustAsyncFrameTransformHandler> handler);
  ~NativeAsyncFrameTransformer() override;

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
  rust::Box<RustAsyncFrameTransformHandler> handler_;
  std::shared_ptr<FrameCallbackHandle> callback_;
};

// Handle class for NativeAsyncFrameTransformer (same pattern as
// FrameTransformerHandle for the sync variant).
class AsyncFrameTransformerHandle {
 public:
  explicit AsyncFrameTransformerHandle(
      rust::Box<RustAsyncFrameTransformHandler> handler);

  webrtc::scoped_refptr<NativeAsyncFrameTransformer> transformer() const {
    return transformer_;
  }

 private:
  webrtc::scoped_refptr<NativeAsyncFrameTransformer> transformer_;
};

// --- Async free functions exposed to Rust via cxx ---

std::shared_ptr<AsyncFrameTransformerHandle> new_async_frame_transformer(
    rust::Box<RustAsyncFrameTransformHandler> handler);

// Forward a transformed frame back into the WebRTC pipeline.
// Called from a Rust async task after processing completes.
void forward_frame(
    std::shared_ptr<FrameCallbackHandle> callback,
    std::unique_ptr<TransformableFrameWrapper> wrapper);

void attach_async_to_sender(
    std::shared_ptr<livekit_ffi::RtpSender> sender,
    std::shared_ptr<AsyncFrameTransformerHandle> handle);

void attach_async_to_receiver(
    std::shared_ptr<livekit_ffi::RtpReceiver> receiver,
    std::shared_ptr<AsyncFrameTransformerHandle> handle);

}  // namespace lk_ext

