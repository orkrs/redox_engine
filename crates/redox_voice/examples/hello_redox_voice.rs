//! Hello example for `redox_voice` (F14-01).
//!
//! Run: `cargo run -p redox_voice --example hello_redox_voice --release`

#![allow(clippy::unwrap_used)]

fn main() {
    // libopus is dlopened at runtime: absence is reported, never fatal.
    match redox_voice::OpusEncoder::new() {
        Ok(mut encoder) => {
            let silence = vec![0i16; 960]; // 20 ms at 48 kHz
            match encoder.encode(&silence) {
                Ok(bytes) => println!("encoded silence frame: {} bytes", bytes.len()),
                Err(e) => println!("encode failed: {e}"),
            }
        }
        Err(e) => println!("libopus unavailable on this host ({e}); encoder skipped"),
    }

    let mut jitter = redox_voice::jitter::JitterBuffer::new();
    for seq in 1..=4 {
        jitter.push(seq, vec![seq as u8; 8]);
    }
    match jitter.pop() {
        Some(redox_voice::jitter::Playout::Packet(seq, bytes)) => {
            println!("playout packet seq={seq} ({} bytes)", bytes.len())
        }
        Some(redox_voice::jitter::Playout::Plc(seq)) => println!("playout plc seq={seq}"),
        None => println!("playout: still buffering"),
    }
}
