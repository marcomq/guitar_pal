# Notices

Guitar Pal, Copyright (c) 2026 Marco Mengelkoch, is licensed under MIT OR Apache-2.0 (see `LICENSE-MIT`,
`LICENSE-APACHE`).

## Origin of reused code

| Part | From | Note |
|---|---|---|
| `rust/guitar_pal/src/audio/` (duplex setup, mic ring, device choice) | glo-mobile `rust/glo-core/src/audio.rs` | Written by the same author, who licenses it here under MIT OR Apache-2.0. glo-mobile as a whole is GPL-3.0 because of its firmware; no firmware or port code is used here. |
| `rust/fx/src/display.rs` (spectrum bands, triggered waveform), `godot/flower.gdshader` (flower and loudspeaker) | glo-mobile (flono) `rust/glo-core/src/spectrum.rs`, `godot/glo.gdshader` | Same author, licensed here under MIT OR Apache-2.0. The shader's water caustic (after a Shadertoy original) is replaced by own noise. |
| `rust/guitar_pal/src/platform/` (JavaVM/Context lookup, logcat) | llm_pal (MIT OR Apache-2.0) | Same author. |
| `rust/guitar_pal/src/listen.rs` (`Resampler16k`), the 16 kHz chunk format of `music::pcm_message` | llm_pal `rust/pal/src/hear/resample.rs`, `hear/event.rs` | Same author. |
| `rust/guitar_pal/src/vad.rs` (Silero VAD, segmenter), `rust/guitar_pal/src/downloader.rs`, the Parakeet caller in `rust/guitar_pal/src/speech.rs` | llm_pal `rust/pal/src/hear/vad.rs`, `hear/segmenter.rs`, `hear/stt.rs`, `downloader.rs` | Same author. |
| `build.sh`, `godot/export_presets.cfg`, `.github/workflows/release.yml` | llm_pal, trippy-synth | Same author. |

The DSP in `rust/fx` (reverb, echo, notch filters, feedback detection) is written for this project. The
feedback detection follows the criteria described by T. van Waterschoot and M. Moonen, "Comparative evaluation
of howling detection criteria in notch-filter-based howling suppression", AES 2010; no code is taken from it.
The listening and the song analysis (`rust/song_parts`) follow published methods, without code from them: YIN (A. de Cheveigné, H. Kawahara, JASA
2002), chord templates with harmonics (E. Gómez, PhD thesis, UPF 2006), the tempo prior (D. Ellis, "Beat
tracking by dynamic programming", JNMR 2007).

## Dependencies

| Component | License |
|---|---|
| Godot Engine and its third-party components (APK runtime) | MIT and others (`Engine.get_copyright_info()`) |
| godot-rust (gdext) | MPL-2.0 |
| cpal | Apache-2.0 |
| symphonia (MP3 decoder) | MPL-2.0 |
| omq-tokio, omq-proto, omq-shm (only with the feature `share`) | ISC |
| qrcode (only with `share`) | MIT OR Apache-2.0 |
| rqrr (only with `share`) | (MIT OR Apache-2.0) AND ISC |
| mq-bridge, mq-bridge-onnx, ort, parakeet-rs, tokio, serde, rtrb, realfft/rustfft, rubato, ureq, sha2, async-trait, thiserror and other crates | MIT and/or Apache-2.0 |
| ONNX Runtime (downloaded by `ort` at build time) | MIT |
| ring, rustls-webpki, untrusted (TLS for the model download) | ISC and others |
| webpki-roots (the CA certificates) | CDLA-Permissive-2.0 |
| onig / Oniguruma (through `tokenizers`, for Parakeet) | BSD-2-Clause |

`cargo deny check licenses bans sources` (config in `rust/deny.toml`) checks that no GPL dependency comes in.

## Models (downloaded by the app, not part of the repository)

| Model | Source | License |
|---|---|---|
| Silero VAD v5 (`silero_vad.onnx`) | github.com/snakers4/silero-vad | MIT |
| Parakeet TDT 0.6B v3, int8 ONNX | NVIDIA (huggingface.co/nvidia/parakeet-tdt-0.6b-v3), ONNX export by istupakov (huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx) | CC-BY-4.0 |
