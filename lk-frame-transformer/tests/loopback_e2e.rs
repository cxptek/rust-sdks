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

//! E2E loopback test — two local PeerConnections with noop FrameTransformers.
//!
//! Verifies that:
//! 1. `FrameTransformer` compiles, links, and attaches without error
//! 2. `Transform()` callback fires on the sender side (encode path)
//! 3. `Transform()` callback fires on the receiver side (decode path)
//! 4. Video frames flow through the pipeline end-to-end
//!
//! No LiveKit server required — pure libwebrtc PeerConnection loopback.
//!
//! Run:
//!     cargo test -p lk-frame-transformer --test loopback_e2e -- --nocapture

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use libwebrtc::ice_candidate::IceCandidate;
use libwebrtc::peer_connection::{
    AnswerOptions, OfferOptions, PeerConnectionState, TrackEvent,
};
use libwebrtc::peer_connection_factory::native::PeerConnectionFactoryExt;
use libwebrtc::peer_connection_factory::{
    ContinualGatheringPolicy, IceServer, IceTransportsType, PeerConnectionFactory,
    RtcConfiguration,
};
use libwebrtc::prelude::{I420Buffer, VideoFrame, VideoResolution, VideoRotation};
use libwebrtc::video_source::native::NativeVideoSource;
use lk_frame_transformer::{EncodedFrame, FrameTransform, FrameTransformer};
use lk_frame_transformer::{AsyncFrameTransform, AsyncFrameTransformer, OwnedEncodedFrame};
use tokio::sync::mpsc;

// ---------------------------------------------------------------------------
// CountingNoopTransform — passes frames through unchanged, counts invocations
// ---------------------------------------------------------------------------

struct CountingNoopTransform {
    label: &'static str,
    count: Arc<AtomicUsize>,
}

impl CountingNoopTransform {
    fn new(label: &'static str, counter: Arc<AtomicUsize>) -> Self {
        Self { label, count: counter }
    }
}

impl FrameTransform for CountingNoopTransform {
    fn transform(&self, frame: &mut EncodedFrame) {
        let n = self.count.fetch_add(1, Ordering::Relaxed) + 1;
        log::info!(
            "[{}] frame #{}: ssrc={} ts={} pt={} size={} bytes",
            self.label,
            n,
            frame.ssrc(),
            frame.timestamp(),
            frame.payload_type(),
            frame.data().len(),
        );
        // No modification — frame passes through as-is
    }
}

// ---------------------------------------------------------------------------
// Helper: RTC config with a public STUN server
// ---------------------------------------------------------------------------

fn rtc_config() -> RtcConfiguration {
    RtcConfiguration {
        ice_servers: vec![IceServer {
            urls: vec!["stun:stun1.l.google.com:19302".to_string()],
            username: String::new(),
            password: String::new(),
        }],
        continual_gathering_policy: ContinualGatheringPolicy::GatherOnce,
        ice_transport_type: IceTransportsType::All,
    }
}

// ---------------------------------------------------------------------------
// Test: video loopback with noop transform on both sender and receiver
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_video_loopback_noop_transform() {
    let _ = env_logger::builder().is_test(true).try_init();

    let sender_count = Arc::new(AtomicUsize::new(0));
    let receiver_count = Arc::new(AtomicUsize::new(0));

    // --- Create factory & PeerConnections ---
    let factory = PeerConnectionFactory::default();
    let publisher = factory.create_peer_connection(rtc_config()).unwrap();
    let subscriber = factory.create_peer_connection(rtc_config()).unwrap();

    // --- ICE candidate exchange ---
    let (pub_ice_tx, mut pub_ice_rx) = mpsc::unbounded_channel::<IceCandidate>();
    let (sub_ice_tx, mut sub_ice_rx) = mpsc::unbounded_channel::<IceCandidate>();

    publisher.on_ice_candidate(Some(Box::new(move |candidate| {
        let _ = pub_ice_tx.send(candidate);
    })));
    subscriber.on_ice_candidate(Some(Box::new(move |candidate| {
        let _ = sub_ice_tx.send(candidate);
    })));

    // --- Track arrival channel ---
    let (track_tx, mut track_rx) = mpsc::unbounded_channel::<TrackEvent>();
    subscriber.on_track(Some(Box::new(move |event| {
        let _ = track_tx.send(event);
    })));

    // --- Connection state channels (for waiting on Connected) ---
    let (pub_connected_tx, pub_connected_rx) = mpsc::unbounded_channel::<PeerConnectionState>();
    let (sub_connected_tx, sub_connected_rx) = mpsc::unbounded_channel::<PeerConnectionState>();

    publisher.on_connection_state_change(Some(Box::new(move |state| {
        log::info!("[publisher] connection state: {:?}", state);
        let _ = pub_connected_tx.send(state);
    })));
    subscriber.on_connection_state_change(Some(Box::new(move |state| {
        log::info!("[subscriber] connection state: {:?}", state);
        let _ = sub_connected_tx.send(state);
    })));

    // --- Create video source + track ---
    let resolution = VideoResolution { width: 320, height: 240 };
    let video_source = NativeVideoSource::new(resolution, false);
    let video_track = factory.create_video_track("test-video", video_source.clone());

    // --- Add track to publisher → RtpSender ---
    let sender = publisher.add_track(video_track.into(), &["test-stream"]).unwrap();

    // --- Attach sender-side transformer ---
    let sender_transformer = FrameTransformer::new(Arc::new(CountingNoopTransform::new(
        "sender",
        sender_count.clone(),
    )));
    sender_transformer.attach_to_sender(&sender);
    log::info!("Attached sender-side FrameTransformer");

    // --- SDP offer/answer ---
    let offer = publisher.create_offer(OfferOptions::default()).await.unwrap();
    publisher.set_local_description(offer.clone()).await.unwrap();
    subscriber.set_remote_description(offer).await.unwrap();

    let answer = subscriber.create_answer(AnswerOptions::default()).await.unwrap();
    subscriber.set_local_description(answer.clone()).await.unwrap();
    publisher.set_remote_description(answer).await.unwrap();

    // --- ICE candidate exchange (background tasks) ---
    let pub_pc = publisher.clone();
    let sub_pc = subscriber.clone();
    tokio::spawn(async move {
        while let Some(candidate) = pub_ice_rx.recv().await {
            let _ = sub_pc.add_ice_candidate(candidate).await;
        }
    });
    tokio::spawn(async move {
        while let Some(candidate) = sub_ice_rx.recv().await {
            let _ = pub_pc.add_ice_candidate(candidate).await;
        }
    });

    // --- Wait for subscriber to receive the track ---
    let event = tokio::time::timeout(Duration::from_secs(10), track_rx.recv())
        .await
        .expect("timeout waiting for track event")
        .expect("track channel closed");

    log::info!("Subscriber received track: id={}", event.track.id());

    // --- Attach receiver-side transformer ---
    let receiver_transformer = FrameTransformer::new(Arc::new(CountingNoopTransform::new(
        "receiver",
        receiver_count.clone(),
    )));
    receiver_transformer.attach_to_receiver(&event.receiver);
    log::info!("Attached receiver-side FrameTransformer");

    // --- Wait for both PeerConnections to reach Connected state ---
    let wait_connected = |mut rx: mpsc::UnboundedReceiver<PeerConnectionState>| async move {
        while let Some(state) = rx.recv().await {
            if state == PeerConnectionState::Connected {
                return;
            }
        }
    };

    tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(
            wait_connected(pub_connected_rx),
            wait_connected(sub_connected_rx)
        );
    })
    .await
    .expect("timeout waiting for PeerConnections to connect");

    log::info!("Both PeerConnections connected");

    // --- Push I420 frames ---
    let num_frames: usize = 60;
    log::info!("Pushing {} I420 frames at ~30fps...", num_frames);

    for i in 0..num_frames {
        let mut buffer = I420Buffer::new(320, 240);
        let (y, u, v) = buffer.data_mut();
        y.fill(((i * 8) % 256) as u8);
        u.fill(128);
        v.fill(128);

        let frame = VideoFrame {
            rotation: VideoRotation::VideoRotation0,
            timestamp_us: (i as i64) * 33_333,
            buffer,
        };
        video_source.capture_frame(&frame);
        tokio::time::sleep(Duration::from_millis(33)).await;
    }

    // --- Wait for frames to propagate through the pipeline ---
    tokio::time::sleep(Duration::from_secs(2)).await;

    // --- Assertions ---
    let s = sender_count.load(Ordering::Relaxed);
    let r = receiver_count.load(Ordering::Relaxed);

    log::info!("Sender transform count:   {}", s);
    log::info!("Receiver transform count: {}", r);

    assert!(s > 0, "Sender-side transform was never called (count=0)");
    assert!(r > 0, "Receiver-side transform was never called (count=0)");

    // Sanity: we pushed `num_frames` raw frames; the encoder may produce
    // fewer encoded frames, but we expect at least a few to have gone through.
    let min_expected = 3;
    assert!(
        s >= min_expected,
        "Sender transform count too low: {} (expected >= {})",
        s,
        min_expected
    );
    assert!(
        r >= min_expected,
        "Receiver transform count too low: {} (expected >= {})",
        r,
        min_expected
    );

    log::info!("=== E2E loopback test PASSED ===");

    publisher.close();
    subscriber.close();
}

// ---------------------------------------------------------------------------
// CountingAsyncNoopTransform — async variant with a small sleep to prove
// that the transform truly runs asynchronously on a tokio task
// ---------------------------------------------------------------------------

struct CountingAsyncNoopTransform {
    label: &'static str,
    count: Arc<AtomicUsize>,
}

impl CountingAsyncNoopTransform {
    fn new(label: &'static str, counter: Arc<AtomicUsize>) -> Self {
        Self { label, count: counter }
    }
}

impl AsyncFrameTransform for CountingAsyncNoopTransform {
    fn transform<'a>(
        &'a self,
        frame: &'a mut OwnedEncodedFrame,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            // Small yield to prove we're truly async — this would deadlock
            // if we were blocking the WebRTC thread.
            tokio::task::yield_now().await;

            let n = self.count.fetch_add(1, Ordering::Relaxed) + 1;
            log::info!(
                "[async-{}] frame #{}: ssrc={} ts={} pt={} size={} bytes",
                self.label,
                n,
                frame.ssrc(),
                frame.timestamp(),
                frame.payload_type(),
                frame.data().len(),
            );
            // No modification — frame passes through as-is
        })
    }
}

// ---------------------------------------------------------------------------
// Test: video loopback with ASYNC noop transform on both sender and receiver
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_video_loopback_async_noop_transform() {
    let _ = env_logger::builder().is_test(true).try_init();

    let sender_count = Arc::new(AtomicUsize::new(0));
    let receiver_count = Arc::new(AtomicUsize::new(0));

    // --- Create factory & PeerConnections ---
    let factory = PeerConnectionFactory::default();
    let publisher = factory.create_peer_connection(rtc_config()).unwrap();
    let subscriber = factory.create_peer_connection(rtc_config()).unwrap();

    // --- ICE candidate exchange ---
    let (pub_ice_tx, mut pub_ice_rx) = mpsc::unbounded_channel::<IceCandidate>();
    let (sub_ice_tx, mut sub_ice_rx) = mpsc::unbounded_channel::<IceCandidate>();

    publisher.on_ice_candidate(Some(Box::new(move |candidate| {
        let _ = pub_ice_tx.send(candidate);
    })));
    subscriber.on_ice_candidate(Some(Box::new(move |candidate| {
        let _ = sub_ice_tx.send(candidate);
    })));

    // --- Track arrival channel ---
    let (track_tx, mut track_rx) = mpsc::unbounded_channel::<TrackEvent>();
    subscriber.on_track(Some(Box::new(move |event| {
        let _ = track_tx.send(event);
    })));

    // --- Connection state channels ---
    let (pub_connected_tx, pub_connected_rx) = mpsc::unbounded_channel::<PeerConnectionState>();
    let (sub_connected_tx, sub_connected_rx) = mpsc::unbounded_channel::<PeerConnectionState>();

    publisher.on_connection_state_change(Some(Box::new(move |state| {
        log::info!("[async-publisher] connection state: {:?}", state);
        let _ = pub_connected_tx.send(state);
    })));
    subscriber.on_connection_state_change(Some(Box::new(move |state| {
        log::info!("[async-subscriber] connection state: {:?}", state);
        let _ = sub_connected_tx.send(state);
    })));

    // --- Create video source + track ---
    let resolution = VideoResolution { width: 320, height: 240 };
    let video_source = NativeVideoSource::new(resolution, false);
    let video_track = factory.create_video_track("async-test-video", video_source.clone());

    // --- Add track to publisher → RtpSender ---
    let sender = publisher.add_track(video_track.into(), &["async-test-stream"]).unwrap();

    // --- Attach sender-side ASYNC transformer ---
    let sender_transformer = AsyncFrameTransformer::new(Arc::new(
        CountingAsyncNoopTransform::new("sender", sender_count.clone()),
    ));
    sender_transformer.attach_to_sender(&sender);
    log::info!("Attached async sender-side FrameTransformer");

    // --- SDP offer/answer ---
    let offer = publisher.create_offer(OfferOptions::default()).await.unwrap();
    publisher.set_local_description(offer.clone()).await.unwrap();
    subscriber.set_remote_description(offer).await.unwrap();

    let answer = subscriber.create_answer(AnswerOptions::default()).await.unwrap();
    subscriber.set_local_description(answer.clone()).await.unwrap();
    publisher.set_remote_description(answer).await.unwrap();

    // --- ICE candidate exchange ---
    let pub_pc = publisher.clone();
    let sub_pc = subscriber.clone();
    tokio::spawn(async move {
        while let Some(candidate) = pub_ice_rx.recv().await {
            let _ = sub_pc.add_ice_candidate(candidate).await;
        }
    });
    tokio::spawn(async move {
        while let Some(candidate) = sub_ice_rx.recv().await {
            let _ = pub_pc.add_ice_candidate(candidate).await;
        }
    });

    // --- Wait for subscriber to receive the track ---
    let event = tokio::time::timeout(Duration::from_secs(10), track_rx.recv())
        .await
        .expect("timeout waiting for track event")
        .expect("track channel closed");

    log::info!("Subscriber received async track: id={}", event.track.id());

    // --- Attach receiver-side ASYNC transformer ---
    let receiver_transformer = AsyncFrameTransformer::new(Arc::new(
        CountingAsyncNoopTransform::new("receiver", receiver_count.clone()),
    ));
    receiver_transformer.attach_to_receiver(&event.receiver);
    log::info!("Attached async receiver-side FrameTransformer");

    // --- Wait for both PeerConnections to reach Connected state ---
    let wait_connected = |mut rx: mpsc::UnboundedReceiver<PeerConnectionState>| async move {
        while let Some(state) = rx.recv().await {
            if state == PeerConnectionState::Connected {
                return;
            }
        }
    };

    tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(
            wait_connected(pub_connected_rx),
            wait_connected(sub_connected_rx)
        );
    })
    .await
    .expect("timeout waiting for PeerConnections to connect");

    log::info!("Both PeerConnections connected (async test)");

    // --- Push I420 frames ---
    let num_frames: usize = 60;
    log::info!("Pushing {} I420 frames at ~30fps (async test)...", num_frames);

    for i in 0..num_frames {
        let mut buffer = I420Buffer::new(320, 240);
        let (y, u, v) = buffer.data_mut();
        y.fill(((i * 8) % 256) as u8);
        u.fill(128);
        v.fill(128);

        let frame = VideoFrame {
            rotation: VideoRotation::VideoRotation0,
            timestamp_us: (i as i64) * 33_333,
            buffer,
        };
        video_source.capture_frame(&frame);
        tokio::time::sleep(Duration::from_millis(33)).await;
    }

    // --- Wait for async tasks to complete ---
    tokio::time::sleep(Duration::from_secs(2)).await;

    // --- Assertions ---
    let s = sender_count.load(Ordering::Relaxed);
    let r = receiver_count.load(Ordering::Relaxed);

    log::info!("Async sender transform count:   {}", s);
    log::info!("Async receiver transform count: {}", r);

    assert!(s > 0, "Async sender-side transform was never called (count=0)");
    assert!(r > 0, "Async receiver-side transform was never called (count=0)");

    let min_expected = 3;
    assert!(
        s >= min_expected,
        "Async sender transform count too low: {} (expected >= {})",
        s,
        min_expected
    );
    assert!(
        r >= min_expected,
        "Async receiver transform count too low: {} (expected >= {})",
        r,
        min_expected
    );

    log::info!("=== Async E2E loopback test PASSED ===");

    publisher.close();
    subscriber.close();
}

