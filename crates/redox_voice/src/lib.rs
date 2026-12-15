//! Voice over the network (F10-04): minimal libopus FFI (48 kHz mono VoIP,
//! 20 ms frames), a jitter buffer with packet-loss concealment, and the
//! `VoiceFrame` wire message. This crate is the one place allowed to link the
//! system libopus and use `unsafe` FFI; `redox_net` stays `forbid(unsafe_code)`.
//!
//! Live microphone capture is not included (no capture API in `redox_audio`
//! yet); the demo path is synthetic audio through `net_chat --selftest-voice`.

pub mod jitter;

use std::ffi::{c_int, c_uchar, c_void};
use std::ptr::NonNull;

use redox_net::Message;
use serde::{Deserialize, Serialize};

/// Wire id of [`VoiceFrame`] (replication uses 0xE1xx, prediction 0xE2xx).
pub const VOICE_FRAME_MSG_ID: u16 = 0xE301;
/// Sampling rate in Hz (Opus narrowband/wideband/fullband all allowed; we use fullband).
pub const SAMPLE_RATE: i32 = 48_000;
/// Samples per 20 ms frame at 48 kHz, mono.
pub const FRAME_SAMPLES: usize = 960;
/// `OPUS_APPLICATION_VOIP`.
const OPUS_APPLICATION_VOIP: c_int = 2048;
/// Upper bound for one encoded 20 ms frame at VoIP bitrates.
const MAX_PACKET_BYTES: usize = 1500;

/// Encoder/decoder failures.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VoiceError {
    /// libopus returned a negative error code.
    #[error("libopus error {0}")]
    Opus(c_int),
    /// A frame did not have exactly `FRAME_SAMPLES` samples.
    #[error("frame must have {FRAME_SAMPLES} samples, got {0}")]
    BadFrameSize(usize),
}

#[repr(C)]
struct OpusEncoderState {
    _private: [u8; 0],
}
#[repr(C)]
struct OpusDecoderState {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn opus_encoder_create(
        sampling_rate: c_int,
        channels: c_int,
        application: c_int,
        error: *mut c_int,
    ) -> *mut OpusEncoderState;
    fn opus_encode(
        state: *mut OpusEncoderState,
        pcm: *const i16,
        frame_size: c_int,
        data: *mut c_uchar,
        max_data_bytes: c_int,
    ) -> c_int;
    fn opus_encoder_destroy(state: *mut OpusEncoderState);
    fn opus_decoder_create(
        sampling_rate: c_int,
        channels: c_int,
        error: *mut c_int,
    ) -> *mut OpusDecoderState;
    fn opus_decode(
        state: *mut OpusDecoderState,
        data: *const c_uchar,
        len: c_int,
        pcm: *mut i16,
        frame_size: c_int,
        fec: c_int,
    ) -> c_int;
    fn opus_decoder_destroy(state: *mut OpusDecoderState);
}

fn check(code: c_int) -> Result<c_int, VoiceError> {
    if code < 0 {
        Err(VoiceError::Opus(code))
    } else {
        Ok(code)
    }
}

/// Mono 48 kHz Opus encoder for 20 ms frames.
pub struct OpusEncoder {
    state: NonNull<OpusEncoderState>,
}

impl OpusEncoder {
    /// Creates an encoder (VoIP application, system libopus defaults).
    pub fn new() -> Result<Self, VoiceError> {
        let mut error = 0;
        let state =
            unsafe { opus_encoder_create(SAMPLE_RATE, 1, OPUS_APPLICATION_VOIP, &mut error) };
        check(error)?;
        let state = NonNull::new(state).ok_or(VoiceError::Opus(error))?;
        Ok(Self { state })
    }

    /// Encodes exactly one 20 ms frame (`FRAME_SAMPLES` samples).
    pub fn encode(&mut self, pcm: &[i16]) -> Result<Vec<u8>, VoiceError> {
        if pcm.len() != FRAME_SAMPLES {
            return Err(VoiceError::BadFrameSize(pcm.len()));
        }
        let mut out = vec![0u8; MAX_PACKET_BYTES];
        let written = check(unsafe {
            opus_encode(
                self.state.as_ptr(),
                pcm.as_ptr(),
                FRAME_SAMPLES as c_int,
                out.as_mut_ptr(),
                MAX_PACKET_BYTES as c_int,
            )
        })? as usize;
        out.truncate(written);
        Ok(out)
    }
}

impl Drop for OpusEncoder {
    fn drop(&mut self) {
        unsafe { opus_encoder_destroy(self.state.as_ptr()) };
    }
}

/// Mono 48 kHz Opus decoder with packet-loss concealment.
pub struct OpusDecoder {
    state: NonNull<OpusDecoderState>,
}

impl OpusDecoder {
    /// Creates a decoder.
    pub fn new() -> Result<Self, VoiceError> {
        let mut error = 0;
        let state = unsafe { opus_decoder_create(SAMPLE_RATE, 1, &mut error) };
        check(error)?;
        let state = NonNull::new(state).ok_or(VoiceError::Opus(error))?;
        Ok(Self { state })
    }

    /// Decodes one packet into `FRAME_SAMPLES` samples.
    pub fn decode(&mut self, data: &[u8]) -> Result<Vec<i16>, VoiceError> {
        let mut pcm = vec![0i16; FRAME_SAMPLES];
        let decoded = check(unsafe {
            opus_decode(
                self.state.as_ptr(),
                data.as_ptr(),
                data.len() as c_int,
                pcm.as_mut_ptr(),
                FRAME_SAMPLES as c_int,
                0,
            )
        })? as usize;
        pcm.truncate(decoded);
        Ok(pcm)
    }

    /// Packet-loss concealment: synthesizes one frame without input data.
    pub fn decode_plc(&mut self) -> Result<Vec<i16>, VoiceError> {
        let mut pcm = vec![0i16; FRAME_SAMPLES];
        let decoded = check(unsafe {
            opus_decode(
                self.state.as_ptr(),
                std::ptr::null(),
                0,
                pcm.as_mut_ptr(),
                FRAME_SAMPLES as c_int,
                1,
            )
        })? as usize;
        pcm.truncate(decoded);
        Ok(pcm)
    }
}

impl Drop for OpusDecoder {
    fn drop(&mut self) {
        unsafe { opus_decoder_destroy(self.state.as_ptr()) };
    }
}

/// One voice packet on the wire. `sender` is the numeric client id stamped by
/// the relaying server (clients send 0); `seq` counts frames per sender.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VoiceFrame {
    /// Server-stamped sender id (0 until relayed).
    pub sender: u32,
    /// Per-sender frame sequence number.
    pub seq: u32,
    /// Opus-encoded 20 ms frame.
    pub opus: Vec<u8>,
}

impl Message for VoiceFrame {
    const ID: u16 = VOICE_FRAME_MSG_ID;
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn sine_frame() -> Vec<i16> {
        (0..FRAME_SAMPLES)
            .map(|i| {
                let t = i as f32 / SAMPLE_RATE as f32;
                ((std::f32::consts::TAU * 440.0 * t).sin() * 16000.0) as i16
            })
            .collect()
    }

    fn correlation(a: &[i16], b: &[i16]) -> f32 {
        // Best correlation over small lags: the codec's priming delay shifts the signal.
        let mut best = 0.0f32;
        for lag in -240i32..=240 {
            let (mut dot, mut na, mut nb) = (0f64, 0f64, 0f64);
            for (i, x) in a.iter().enumerate() {
                let j = i as i32 + lag;
                if j < 0 || j as usize >= b.len() {
                    continue;
                }
                let y = f64::from(b[j as usize]);
                dot += f64::from(*x) * y;
                na += f64::from(*x) * f64::from(*x);
                nb += y * y;
            }
            if na > 0.0 && nb > 0.0 {
                best = best.max((dot / (na.sqrt() * nb.sqrt())).abs() as f32);
            }
        }
        best
    }

    #[test]
    fn a_sine_frame_round_trips_through_opus() {
        let mut encoder = OpusEncoder::new().unwrap();
        let mut decoder = OpusDecoder::new().unwrap();
        let frame = sine_frame();
        let packet = encoder.encode(&frame).unwrap();
        assert!(
            !packet.is_empty() && packet.len() < 400,
            "packet {} B",
            packet.len()
        );
        let decoded = decoder.decode(&packet).unwrap();
        assert_eq!(decoded.len(), FRAME_SAMPLES);
        assert!(
            correlation(&frame, &decoded) > 0.9,
            "decoded sine correlates with the original"
        );
    }

    #[test]
    fn plc_produces_a_full_frame_after_a_packet() {
        let mut encoder = OpusEncoder::new().unwrap();
        let mut decoder = OpusDecoder::new().unwrap();
        let packet = encoder.encode(&sine_frame()).unwrap();
        let _ = decoder.decode(&packet).unwrap();
        let concealed = decoder.decode_plc().unwrap();
        assert_eq!(concealed.len(), FRAME_SAMPLES);
    }

    #[test]
    fn bad_frame_sizes_are_errors() {
        let mut encoder = OpusEncoder::new().unwrap();
        assert_eq!(
            encoder.encode(&[0i16; 10]),
            Err(VoiceError::BadFrameSize(10))
        );
    }
}
