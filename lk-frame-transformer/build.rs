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
    // OUT_DIR is like target/debug/build/<crate>-<hash>/out
    // Navigate up to target/ and then into cxxbridge/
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

