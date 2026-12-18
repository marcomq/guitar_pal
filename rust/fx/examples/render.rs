//! Runs a recording through the effect, to listen to it on the desktop.
//!
//! ```text
//! cargo run -p fx --example render -- [in.wav] out.wav [--knob value ...]
//! cargo run -p fx --example render -- out.wav --reverb_mix 0.4 --room 0.8 --echo_mix 0.3
//! ```
//! Without `in.wav` it strums synthetic chords. Knobs: see `fx::params::KNOBS`.

#[path = "../tests/common/mod.rs"]
mod common;

use std::sync::Arc;

use fx::params::KNOBS;
use fx::{Chain, Params};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let files: Vec<&String> = args.iter().take_while(|a| !a.starts_with("--")).collect();
    let (input, output) = match files.as_slice() {
        [out] => (None, *out),
        [inp, out] => (Some(*inp), *out),
        _ => return Err("usage: render [in.wav] out.wav [--knob value ...]".into()),
    };
    let params = Arc::new(Params::default());
    params.set("output_gain_db", 0.0);
    for pair in args[files.len()..].chunks(2) {
        let [name, value] = pair else { return Err(format!("{pair:?} has no value").into()) };
        let name = name.trim_start_matches("--");
        if !params.set(name, value.parse()?) {
            let names: Vec<_> = KNOBS.iter().map(|k| k.0).collect();
            return Err(format!("unknown knob {name}; knobs: {}", names.join(", ")).into());
        }
    }

    let (mut mono, rate) = match input {
        Some(path) => read_mono(path)?,
        None => (common::guitar(&common::CHORDS, 1.2, 8.0, 0.25), common::SR as u32),
    };
    mono.resize(mono.len() + rate as usize * 4, 0.0);

    let mut chain = Chain::new(rate as f32, params);
    let (mut left, mut right) = (vec![0.0; mono.len()], vec![0.0; mono.len()]);
    for ((x, l), r) in mono.chunks(256).zip(left.chunks_mut(256)).zip(right.chunks_mut(256)) {
        chain.process(x, l, r);
    }

    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(output, spec)?;
    for (l, r) in left.iter().zip(&right) {
        writer.write_sample(*l)?;
        writer.write_sample(*r)?;
    }
    writer.finalize()?;
    println!("{output}: {:.1} s at {rate} Hz", left.len() as f32 / rate as f32);
    Ok(())
}

fn read_mono(path: &str) -> Result<(Vec<f32>, u32), Box<dyn std::error::Error>> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            reader.samples::<i32>().map(|s| s.map(|s| s as f32 * scale)).collect::<Result<_, _>>()?
        }
    };
    let ch = spec.channels.max(1) as usize;
    let mono = samples.chunks(ch).map(|f| f.iter().sum::<f32>() / ch as f32).collect();
    Ok((mono, spec.sample_rate))
}
