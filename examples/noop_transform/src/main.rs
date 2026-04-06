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

//! Noop FrameTransformer example — loopback PeerConnection test.
//!
//! Creates two PeerConnections in the same process, publishes a video track
//! from one to the other, and attaches a no-op FrameTransformer on both the
//! sender and receiver sides.
//!
//! This verifies that `lk-frame-transformer` compiles, links, and the
//! Transform() callback fires at runtime — all without a LiveKit server.
//!
//! Usage:
//!     cargo run -p noop_transform
//!     RUST_LOG=info cargo run -p noop_transform

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::time::Duration;

use libwebrtc::ice_candidate::IceCandidate;
use libwebrtc::peer_connection::{AnswerOptions, OfferOptions, TrackEvent};
use libwebrtc::peer_connection_factory::{
    ContinualGatheringPolicy, IceServer, IceTransportsType, PeerConnectionFactory,
    RtcConfiguration,
};
use libwebrtc::peer_connection_factory::native::PeerConnectionFactoryExt;
use libwebrtc::prelude::{I420Buffer, VideoFrame, VideoResolution, VideoRotation};
use libwebrtc::video_source::native::NativeVideoSource;
use lk_frame_transformer::{EncodedFrame, FrameTransform, FrameTransformer};
use tokio::sync::mpsc;

// ---------------------------------------------------------------------------
// NoopTransform — logs frame metadata, passes through unchanged
// ---------------------------------------------------------------------------

struct NoopTransform {
    label: &'static str,
    count: AtomicUsize,
}

impl NoopTransform {
    fn new(label: &'static str) -> Self {
        Self { label, count: AtomicUsize::new(0) }
    }
}

impl FrameTransform for NoopTransform {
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
// main
// ---------------------------------------------------------------------------

#[tokio::main]
async fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    log::info!("=== Noop FrameTransformer loopback test ===");

    // --- Create factory & config ---
    let factory = PeerConnectionFactory::default();
    let config = RtcConfiguration {
        ice_servers: vec![IceServer {
            urls: vec!["stun:stun1.l.google.com:19302".to_string()],
            username: String::new(),
            password: String::new(),
        }],
        continual_gathering_policy: ContinualGatheringPolicy::GatherOnce,
        ice_transport_type: IceTransportsType::All,
    };

    // --- Create two PeerConnections ---
    let publisher = factory.create_peer_connection(config.clone()).unwrap();
    let subscriber = factory.create_peer_connection(config).unwrap();

    // --- ICE candidate exchange channels ---
    let (pub_ice_tx, mut pub_ice_rx) = mpsc::unbounded_channel::<IceCandidate>();
    let (sub_ice_tx, mut sub_ice_rx) = mpsc::unbounded_channel::<IceCandidate>();

    publisher.on_ice_candidate(Some(Box::new(move |candidate| {
        let _ = pub_ice_tx.send(candidate);
    })));
    subscriber.on_ice_candidate(Some(Box::new(move |candidate| {
        let _ = sub_ice_tx.send(candidate);
    })));

    // --- Track arrival channel (subscriber side) ---
    let (track_tx, mut track_rx) = mpsc::unbounded_channel::<TrackEvent>();
    subscriber.on_track(Some(Box::new(move |event| {
        let _ = track_tx.send(event);
    })));

    // --- Connection state logging ---
    publisher.on_connection_state_change(Some(Box::new(|state| {
        log::info!("[publisher] connection state: {:?}", state);
    })));
    subscriber.on_connection_state_change(Some(Box::new(|state| {
        log::info!("[subscriber] connection state: {:?}", state);
    })));

    // --- Create video source + track ---
    let resolution = VideoResolution { width: 320, height: 240 };
    let video_source = NativeVideoSource::new(resolution, false);
    let video_track = factory.create_video_track("noop-video", video_source.clone());

    // --- Add track to publisher → get RtpSender ---
    let sender = publisher
        .add_track(video_track.into(), &["noop-stream"])
        .expect("add_track failed");

    // --- Attach sender-side transformer BEFORE SDP exchange ---
    let sender_transformer = FrameTransformer::new(Arc::new(NoopTransform::new("sender")));
    sender_transformer.attach_to_sender(&sender);
    log::info!("Attached sender-side FrameTransformer");

    // --- SDP offer/answer ---
    let offer = publisher.create_offer(OfferOptions::default()).await.unwrap();
    publisher.set_local_description(offer.clone()).await.unwrap();
    subscriber.set_remote_description(offer).await.unwrap();

    let answer = subscriber.create_answer(AnswerOptions::default()).await.unwrap();
    subscriber.set_local_description(answer.clone()).await.unwrap();
    publisher.set_remote_description(answer).await.unwrap();

    // --- ICE candidate exchange ---
    // Drain all candidates from both sides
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
        .expect("timeout waiting for track")
        .expect("track channel closed");

    log::info!(
        "Subscriber received track: id={}",
        event.track.id()
    );

    // --- Attach receiver-side transformer ---
    let receiver_transformer = FrameTransformer::new(Arc::new(NoopTransform::new("receiver")));
    receiver_transformer.attach_to_receiver(&event.receiver);
    log::info!("Attached receiver-side FrameTransformer");

    // --- Wait for connection to be established ---
    tokio::time::sleep(Duration::from_millis(500)).await;
    log::info!("Publisher state: {:?}", publisher.connection_state());
    log::info!("Subscriber state: {:?}", subscriber.connection_state());

    // --- Push dummy I420 frames ---
    let num_frames = 30;
    log::info!("Pushing {} I420 frames at ~30fps...", num_frames);

    for i in 0..num_frames {
        let mut buffer = I420Buffer::new(320, 240);
        let (y, u, v) = buffer.data_mut();
        // Fill with a simple pattern — Y changes per frame, U/V neutral
        y.fill(((i * 8) % 256) as u8);
        u.fill(128);
        v.fill(128);

        let frame = VideoFrame {
            rotation: VideoRotation::VideoRotation0,
            timestamp_us: (i as i64) * 33_333, // ~30fps
            buffer,
        };
        video_source.capture_frame(&frame);
        tokio::time::sleep(Duration::from_millis(33)).await;
    }

    // --- Give time for last frames to propagate ---
    tokio::time::sleep(Duration::from_secs(1)).await;

    log::info!("=== Done! FrameTransformer loopback test complete ===");

    publisher.close();
    subscriber.close();
}

