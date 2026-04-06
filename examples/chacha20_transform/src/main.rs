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

//! ChaCha20-Poly1305 encrypted FrameTransformer example — loopback test.
//!
//! Creates two PeerConnections in the same process, publishes a video track
//! from one to the other, and attaches:
//! - **Sender:** encrypts each encoded frame with ChaCha20-Poly1305
//! - **Receiver:** decrypts each encoded frame
//!
//! Encrypted payload layout:
//! ```text
//! ┌──────────┬────────────────────────┬──────────┐
//! │ nonce    │ ciphertext             │ auth tag │
//! │ 12 bytes │ len(plaintext) bytes   │ 16 bytes │
//! └──────────┴────────────────────────┴──────────┘
//! Total overhead: 28 bytes per frame
//! ```
//!
//! No LiveKit server required — pure libwebrtc PeerConnection loopback.
//!
//! Usage:
//!     cargo run -p chacha20_transform
//!     RUST_LOG=info cargo run -p chacha20_transform

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::time::Duration;

use chacha20poly1305::aead::{Aead, KeyInit, OsRng};
use chacha20poly1305::{AeadCore, ChaCha20Poly1305, Key, Nonce};
use libwebrtc::ice_candidate::IceCandidate;
use libwebrtc::peer_connection::{AnswerOptions, OfferOptions, TrackEvent};
use libwebrtc::peer_connection_factory::native::PeerConnectionFactoryExt;
use libwebrtc::peer_connection_factory::{
    ContinualGatheringPolicy, IceServer, IceTransportsType, PeerConnectionFactory,
    RtcConfiguration,
};
use libwebrtc::prelude::{I420Buffer, VideoFrame, VideoResolution, VideoRotation};
use libwebrtc::video_source::native::NativeVideoSource;
use lk_frame_transformer::{EncodedFrame, FrameTransform, FrameTransformer};
use tokio::sync::mpsc;

/// Nonce size for ChaCha20-Poly1305 (96 bits = 12 bytes).
const NONCE_SIZE: usize = 12;
/// Poly1305 authentication tag size (128 bits = 16 bytes).
const TAG_SIZE: usize = 16;
/// Total overhead added to each frame: nonce + tag.
const OVERHEAD: usize = NONCE_SIZE + TAG_SIZE;

// ---------------------------------------------------------------------------
// EncryptTransform — encrypts encoded frames on the sender side
// ---------------------------------------------------------------------------

struct EncryptTransform {
    cipher: ChaCha20Poly1305,
    count: AtomicUsize,
}

impl EncryptTransform {
    fn new(key: &Key) -> Self {
        Self {
            cipher: ChaCha20Poly1305::new(key),
            count: AtomicUsize::new(0),
        }
    }
}

impl FrameTransform for EncryptTransform {
    fn transform(&self, frame: &mut EncodedFrame) {
        let plaintext = frame.data();
        let plaintext_len = plaintext.len();

        // Generate a random nonce for each frame
        let nonce = ChaCha20Poly1305::generate_nonce(&mut OsRng);

        match self.cipher.encrypt(&nonce, plaintext) {
            Ok(ciphertext_with_tag) => {
                // Layout: [nonce(12) | ciphertext | tag(16)]
                let mut output = Vec::with_capacity(NONCE_SIZE + ciphertext_with_tag.len());
                output.extend_from_slice(&nonce);
                output.extend_from_slice(&ciphertext_with_tag);
                frame.set_data(&output);

                let n = self.count.fetch_add(1, Ordering::Relaxed) + 1;
                log::info!(
                    "[encrypt] frame #{}: ssrc={} ts={} plaintext={} → encrypted={} bytes (+{})",
                    n,
                    frame.ssrc(),
                    frame.timestamp(),
                    plaintext_len,
                    output.len(),
                    OVERHEAD,
                );
            }
            Err(e) => {
                log::error!("[encrypt] encryption failed: {}", e);
                // Pass frame through unchanged on error
            }
        }
    }
}

// ---------------------------------------------------------------------------
// DecryptTransform — decrypts encoded frames on the receiver side
// ---------------------------------------------------------------------------

struct DecryptTransform {
    cipher: ChaCha20Poly1305,
    count: AtomicUsize,
    errors: AtomicUsize,
}

impl DecryptTransform {
    fn new(key: &Key) -> Self {
        Self {
            cipher: ChaCha20Poly1305::new(key),
            count: AtomicUsize::new(0),
            errors: AtomicUsize::new(0),
        }
    }
}

impl FrameTransform for DecryptTransform {
    fn transform(&self, frame: &mut EncodedFrame) {
        let data = frame.data();

        // Need at least nonce + tag bytes
        if data.len() < OVERHEAD {
            let e = self.errors.fetch_add(1, Ordering::Relaxed) + 1;
            log::warn!(
                "[decrypt] frame too small ({} bytes < {} overhead), errors={}",
                data.len(),
                OVERHEAD,
                e,
            );
            return; // Pass through unchanged
        }

        let nonce_bytes: [u8; NONCE_SIZE] = data[..NONCE_SIZE].try_into().unwrap();
        let nonce = Nonce::from(nonce_bytes);
        let ciphertext_with_tag = &data[NONCE_SIZE..];

        match self.cipher.decrypt(&nonce, ciphertext_with_tag) {
            Ok(plaintext) => {
                let encrypted_len = data.len();
                frame.set_data(&plaintext);

                let n = self.count.fetch_add(1, Ordering::Relaxed) + 1;
                log::info!(
                    "[decrypt] frame #{}: ssrc={} ts={} encrypted={} → plaintext={} bytes",
                    n,
                    frame.ssrc(),
                    frame.timestamp(),
                    encrypted_len,
                    plaintext.len(),
                );
            }
            Err(e) => {
                let errs = self.errors.fetch_add(1, Ordering::Relaxed) + 1;
                log::error!(
                    "[decrypt] decryption failed: {} (errors={}). Passing through unchanged.",
                    e,
                    errs,
                );
                // Pass frame through unchanged — decoder will see garbled data
                // but stream won't get stuck
            }
        }
    }
}

// ---------------------------------------------------------------------------
// main
// ---------------------------------------------------------------------------

#[tokio::main]
async fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    log::info!("=== ChaCha20-Poly1305 FrameTransformer loopback test ===");

    // --- Generate shared key ---
    let key = ChaCha20Poly1305::generate_key(&mut OsRng);
    log::info!("Generated 256-bit ChaCha20 key");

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

    // --- Track arrival channel ---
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
    let video_track = factory.create_video_track("chacha20-video", video_source.clone());

    // --- Add track to publisher → get RtpSender ---
    let sender = publisher
        .add_track(video_track.into(), &["chacha20-stream"])
        .expect("add_track failed");

    // --- Attach sender-side ENCRYPT transformer ---
    let encrypt = Arc::new(EncryptTransform::new(&key));
    let sender_transformer = FrameTransformer::new(encrypt.clone());
    sender_transformer.attach_to_sender(&sender);
    log::info!("Attached sender-side ChaCha20 encrypt transformer");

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
        .expect("timeout waiting for track")
        .expect("track channel closed");

    log::info!("Subscriber received track: id={}", event.track.id());

    // --- Attach receiver-side DECRYPT transformer ---
    let decrypt = Arc::new(DecryptTransform::new(&key));
    let receiver_transformer = FrameTransformer::new(decrypt.clone());
    receiver_transformer.attach_to_receiver(&event.receiver);
    log::info!("Attached receiver-side ChaCha20 decrypt transformer");

    // --- Wait for connection ---
    tokio::time::sleep(Duration::from_millis(500)).await;
    log::info!("Publisher state: {:?}", publisher.connection_state());
    log::info!("Subscriber state: {:?}", subscriber.connection_state());

    // --- Push dummy I420 frames ---
    let num_frames = 30;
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

    // --- Give time for last frames to propagate ---
    tokio::time::sleep(Duration::from_secs(1)).await;

    // --- Summary ---
    let enc_count = encrypt.count.load(Ordering::Relaxed);
    let dec_count = decrypt.count.load(Ordering::Relaxed);
    let dec_errors = decrypt.errors.load(Ordering::Relaxed);

    log::info!("=== Summary ===");
    log::info!("  Encrypted frames: {}", enc_count);
    log::info!("  Decrypted frames: {}", dec_count);
    log::info!("  Decrypt errors:   {}", dec_errors);
    log::info!("=== Done! ChaCha20-Poly1305 loopback test complete ===");

    publisher.close();
    subscriber.close();
}

