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

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use cxx::{SharedPtr, UniquePtr};

use crate::sys::ffi;

/// Direction of the encoded frame in the WebRTC pipeline.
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
    /// Returns the raw encoded payload bytes.
    pub fn data(&self) -> &[u8] {
        self.inner.get_data()
    }

    /// Replace the encoded payload with new data.
    pub fn set_data(&mut self, data: &[u8]) {
        self.inner.as_mut().set_data(data);
    }

    /// The SSRC of the RTP stream this frame belongs to.
    pub fn ssrc(&self) -> u32 {
        self.inner.get_ssrc()
    }

    /// The RTP timestamp of the frame.
    pub fn timestamp(&self) -> u32 {
        self.inner.get_timestamp()
    }

    /// The RTP payload type number.
    pub fn payload_type(&self) -> u8 {
        self.inner.get_payload_type()
    }

    /// The MIME type of the codec (e.g. "video/VP8", "audio/opus").
    pub fn mime_type(&self) -> String {
        self.inner.get_mime_type()
    }

    /// Whether this frame is on the sender (encode) or receiver (decode) side.
    pub fn direction(&self) -> FrameDirection {
        if self.inner.is_sender_frame() {
            FrameDirection::Send
        } else {
            FrameDirection::Receive
        }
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

/// Internal bridge: cxx callback → user trait.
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
/// Wraps a user-provided [`FrameTransform`] implementation and bridges it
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
        Self {
            sys: ffi::new_frame_transformer(handler),
        }
    }

    /// Attach to an RtpSender (encode side).
    ///
    /// Frames will be intercepted after encoding but before packetization.
    pub fn attach_to_sender(&self, sender: &libwebrtc::rtp_sender::RtpSender) {
        ffi::attach_to_sender(sender.sys_handle(), self.sys.clone());
    }

    /// Attach to an RtpReceiver (decode side).
    ///
    /// Frames will be intercepted after depacketization but before decoding.
    pub fn attach_to_receiver(&self, receiver: &libwebrtc::rtp_receiver::RtpReceiver) {
        ffi::attach_to_receiver(receiver.sys_handle(), self.sys.clone());
    }
}

// =====================================================================
// Async transform support
// =====================================================================

/// An owned encoded media frame that can be moved across `await` points.
///
/// Unlike [`EncodedFrame`] which borrows the underlying C++ frame,
/// `OwnedEncodedFrame` takes ownership via `UniquePtr`. This is required
/// for async transforms where the frame must outlive the C++ `Transform()` call.
pub struct OwnedEncodedFrame {
    inner: UniquePtr<ffi::TransformableFrameWrapper>,
}

impl OwnedEncodedFrame {
    /// Returns the raw encoded payload bytes.
    pub fn data(&self) -> &[u8] {
        self.inner.get_data()
    }

    /// Replace the encoded payload with new data.
    pub fn set_data(&mut self, data: &[u8]) {
        self.inner.pin_mut().set_data(data);
    }

    /// The SSRC of the RTP stream this frame belongs to.
    pub fn ssrc(&self) -> u32 {
        self.inner.get_ssrc()
    }

    /// The RTP timestamp of the frame.
    pub fn timestamp(&self) -> u32 {
        self.inner.get_timestamp()
    }

    /// The RTP payload type number.
    pub fn payload_type(&self) -> u8 {
        self.inner.get_payload_type()
    }

    /// The MIME type of the codec (e.g. "video/VP8", "audio/opus").
    pub fn mime_type(&self) -> String {
        self.inner.get_mime_type()
    }

    /// Whether this frame is on the sender (encode) or receiver (decode) side.
    pub fn direction(&self) -> FrameDirection {
        if self.inner.is_sender_frame() {
            FrameDirection::Send
        } else {
            FrameDirection::Receive
        }
    }

    /// Consume the frame and return the inner C++ wrapper.
    pub(crate) fn into_inner(self) -> UniquePtr<ffi::TransformableFrameWrapper> {
        self.inner
    }
}

/// Trait for asynchronous frame transformation.
///
/// Unlike [`FrameTransform`] which runs synchronously on the WebRTC thread,
/// `AsyncFrameTransform` runs on a tokio task and can `await` I/O or other
/// async operations.
///
/// # Frame ordering
///
/// Async transforms may complete out-of-order — frame N+1 may finish
/// before frame N. The WebRTC jitter buffer handles reordering on the
/// receive side. If strict ordering is required, implement your own
/// queue inside the transform.
///
/// # Example
/// ```ignore
/// struct RemoteKeyTransform { client: HttpClient }
///
/// impl AsyncFrameTransform for RemoteKeyTransform {
///     fn transform<'a>(
///         &'a self,
///         frame: &'a mut OwnedEncodedFrame,
///     ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
///         Box::pin(async move {
///             let key = self.client.fetch_key(frame.ssrc()).await;
///             let encrypted = encrypt(frame.data(), &key);
///             frame.set_data(&encrypted);
///         })
///     }
/// }
/// ```
pub trait AsyncFrameTransform: Send + Sync + 'static {
    fn transform<'a>(
        &'a self,
        frame: &'a mut OwnedEncodedFrame,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
}

/// Internal bridge: cxx async callback → user trait.
pub(crate) struct RustAsyncFrameTransformHandler {
    pub(crate) transform: Arc<dyn AsyncFrameTransform>,
    pub(crate) rt_handle: tokio::runtime::Handle,
}

impl RustAsyncFrameTransformHandler {
    pub(crate) fn on_transform_async(
        &self,
        frame: UniquePtr<ffi::TransformableFrameWrapper>,
        callback: SharedPtr<ffi::FrameCallbackHandle>,
    ) {
        let transform = self.transform.clone();
        self.rt_handle.spawn(async move {
            let mut owned = OwnedEncodedFrame { inner: frame };
            transform.transform(&mut owned).await;
            ffi::forward_frame(callback, owned.into_inner());
        });
    }
}

/// An async FrameTransformer that can be attached to `RtpSender` or `RtpReceiver`.
///
/// Wraps a user-provided [`AsyncFrameTransform`] implementation. Each frame
/// is processed in a spawned tokio task, allowing `await` inside the transform.
///
/// Must be created within a tokio runtime context (captures `Handle::current()`).
///
/// # Warning
/// Attaching a FrameTransformer **replaces** any existing FrameTransformer
/// or FrameCryptor on the same sender/receiver. Only one can be active
/// at a time.
pub struct AsyncFrameTransformer {
    sys: SharedPtr<ffi::AsyncFrameTransformerHandle>,
}

impl AsyncFrameTransformer {
    /// Create a new AsyncFrameTransformer with the given transform implementation.
    ///
    /// # Panics
    /// Panics if called outside of a tokio runtime context.
    pub fn new(transform: Arc<dyn AsyncFrameTransform>) -> Self {
        let rt_handle = tokio::runtime::Handle::current();
        let handler = Box::new(RustAsyncFrameTransformHandler {
            transform,
            rt_handle,
        });
        Self {
            sys: ffi::new_async_frame_transformer(handler),
        }
    }

    /// Attach to an RtpSender (encode side).
    ///
    /// Frames will be intercepted after encoding but before packetization.
    pub fn attach_to_sender(&self, sender: &libwebrtc::rtp_sender::RtpSender) {
        ffi::attach_async_to_sender(sender.sys_handle(), self.sys.clone());
    }

    /// Attach to an RtpReceiver (decode side).
    ///
    /// Frames will be intercepted after depacketization but before decoding.
    pub fn attach_to_receiver(
        &self,
        receiver: &libwebrtc::rtp_receiver::RtpReceiver,
    ) {
        ffi::attach_async_to_receiver(receiver.sys_handle(), self.sys.clone());
    }
}

