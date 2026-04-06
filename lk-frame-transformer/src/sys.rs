// Copyright 2026 LiveKit, Inc.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

pub(crate) use crate::api::RustFrameTransformHandler;
pub(crate) use crate::api::RustAsyncFrameTransformHandler;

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

        // --- Sync types (existing) ---
        #[namespace = "lk_ext"]
        type FrameTransformerHandle;
        #[namespace = "lk_ext"]
        type TransformableFrameWrapper;

        // --- Async types ---
        #[namespace = "lk_ext"]
        type FrameCallbackHandle;
        #[namespace = "lk_ext"]
        type AsyncFrameTransformerHandle;

        // --- Sync functions (existing) ---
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

        // --- Async functions ---
        #[namespace = "lk_ext"]
        fn new_async_frame_transformer(
            handler: Box<RustAsyncFrameTransformHandler>,
        ) -> SharedPtr<AsyncFrameTransformerHandle>;

        #[namespace = "lk_ext"]
        fn forward_frame(
            callback: SharedPtr<FrameCallbackHandle>,
            wrapper: UniquePtr<TransformableFrameWrapper>,
        );

        #[namespace = "lk_ext"]
        fn attach_async_to_sender(
            sender: SharedPtr<RtpSender>,
            handle: SharedPtr<AsyncFrameTransformerHandle>,
        );

        #[namespace = "lk_ext"]
        fn attach_async_to_receiver(
            receiver: SharedPtr<RtpReceiver>,
            handle: SharedPtr<AsyncFrameTransformerHandle>,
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

        #[namespace = "lk_ext"]
        type RustAsyncFrameTransformHandler;

        #[namespace = "lk_ext"]
        fn on_transform_async(
            self: &RustAsyncFrameTransformHandler,
            frame: UniquePtr<TransformableFrameWrapper>,
            callback: SharedPtr<FrameCallbackHandle>,
        );
    }
}

// TransformableFrameWrapper is only accessed via UniquePtr (exclusive
// ownership) — safe to Send across the tokio spawn boundary.
unsafe impl Send for ffi::TransformableFrameWrapper {}

// FrameCallbackHandle wraps a thread-safe webrtc::TransformedFrameCallback.
// Safe to share across threads.
unsafe impl Send for ffi::FrameCallbackHandle {}
unsafe impl Sync for ffi::FrameCallbackHandle {}

// FrameTransformerHandle wraps webrtc::scoped_refptr<NativeFrameTransformer>
// which is thread-safe (ref-counted). Safe to send/share across threads.
unsafe impl Send for ffi::FrameTransformerHandle {}
unsafe impl Sync for ffi::FrameTransformerHandle {}

// AsyncFrameTransformerHandle wraps webrtc::scoped_refptr<NativeAsyncFrameTransformer>
// which is thread-safe (ref-counted). Safe to send/share across threads.
unsafe impl Send for ffi::AsyncFrameTransformerHandle {}
unsafe impl Sync for ffi::AsyncFrameTransformerHandle {}

