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

// =====================================================================
// Async transform support
// =====================================================================

// --- FrameCallbackHandle ---

FrameCallbackHandle::FrameCallbackHandle(
    webrtc::scoped_refptr<webrtc::TransformedFrameCallback> cb)
    : callback_(std::move(cb)) {}

void FrameCallbackHandle::forward(
    std::unique_ptr<webrtc::TransformableFrameInterface> frame) {
  if (callback_) {
    callback_->OnTransformedFrame(std::move(frame));
  }
}

// --- NativeAsyncFrameTransformer ---

NativeAsyncFrameTransformer::NativeAsyncFrameTransformer(
    rust::Box<RustAsyncFrameTransformHandler> handler)
    : handler_(std::move(handler)) {}

NativeAsyncFrameTransformer::~NativeAsyncFrameTransformer() = default;

void NativeAsyncFrameTransformer::Transform(
    std::unique_ptr<webrtc::TransformableFrameInterface> frame) {
  if (!callback_) return;
  auto wrapper = std::make_unique<TransformableFrameWrapper>(std::move(frame));
  // Move frame ownership to Rust — returns immediately.
  // Rust will call forward_frame() after async processing.
  handler_->on_transform_async(std::move(wrapper), callback_);
}

void NativeAsyncFrameTransformer::RegisterTransformedFrameCallback(
    webrtc::scoped_refptr<webrtc::TransformedFrameCallback> cb) {
  callback_ = std::make_shared<FrameCallbackHandle>(std::move(cb));
}

void NativeAsyncFrameTransformer::RegisterTransformedFrameSinkCallback(
    webrtc::scoped_refptr<webrtc::TransformedFrameCallback> cb, uint32_t) {
  callback_ = std::make_shared<FrameCallbackHandle>(std::move(cb));
}

void NativeAsyncFrameTransformer::UnregisterTransformedFrameCallback() {
  callback_ = nullptr;
}

void NativeAsyncFrameTransformer::UnregisterTransformedFrameSinkCallback(
    uint32_t) {
  callback_ = nullptr;
}

// --- AsyncFrameTransformerHandle ---

AsyncFrameTransformerHandle::AsyncFrameTransformerHandle(
    rust::Box<RustAsyncFrameTransformHandler> handler)
    : transformer_(webrtc::make_ref_counted<NativeAsyncFrameTransformer>(
          std::move(handler))) {}

// --- Async free functions ---

std::shared_ptr<AsyncFrameTransformerHandle> new_async_frame_transformer(
    rust::Box<RustAsyncFrameTransformHandler> handler) {
  return std::make_shared<AsyncFrameTransformerHandle>(std::move(handler));
}

void forward_frame(
    std::shared_ptr<FrameCallbackHandle> callback,
    std::unique_ptr<TransformableFrameWrapper> wrapper) {
  if (auto frame = wrapper->release()) {
    callback->forward(std::move(frame));
  }
}

void attach_async_to_sender(
    std::shared_ptr<livekit_ffi::RtpSender> sender,
    std::shared_ptr<AsyncFrameTransformerHandle> handle) {
  sender->rtc_sender()->SetEncoderToPacketizerFrameTransformer(
      handle->transformer());
}

void attach_async_to_receiver(
    std::shared_ptr<livekit_ffi::RtpReceiver> receiver,
    std::shared_ptr<AsyncFrameTransformerHandle> handle) {
  receiver->rtc_receiver()->SetDepacketizerToDecoderFrameTransformer(
      handle->transformer());
}

}  // namespace lk_ext

