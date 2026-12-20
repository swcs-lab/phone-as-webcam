//! Opus decoding (48 kHz mono) via `audiopus`/libopus.

use audiopus::{
    coder::{
        Decoder,
        GenericCtl,
    },
    packet::Packet,
    Channels,
    MutSignals,
    SampleRate,
};

use crate::error::MediaError;

/// Maximum samples in one Opus packet at 48 kHz mono (120 ms = 5760).
pub const MAX_OPUS_SAMPLES_48K_MONO: usize = 5760;

/// 48 kHz mono Opus decoder producing signed 16-bit PCM.
pub struct OpusDecoder {
    inner: Decoder,
    scratch: Vec<i16>,
}

impl OpusDecoder {
    /// Create a 48 kHz mono Opus decoder.
    pub fn new() -> Result<Self, MediaError> {
        let inner = Decoder::new(SampleRate::Hz48000, Channels::Mono)
            .map_err(|e| MediaError::AudioInit(e.to_string()))?;
        Ok(Self {
            inner,
            scratch: vec![0i16; MAX_OPUS_SAMPLES_48K_MONO],
        })
    }

    /// Decode one Opus packet, returning interleaved (mono) int16 PCM at 48 kHz.
    pub fn decode(&mut self, opus: &[u8]) -> Result<Vec<i16>, MediaError> {
        let packet = Packet::try_from(opus)
            .map_err(|e| MediaError::AudioDecode(format!("invalid packet: {e}")))?;
        let signals = MutSignals::try_from(self.scratch.as_mut_slice())
            .map_err(|e| MediaError::AudioDecode(format!("buffer error: {e}")))?;
        let frames = self
            .inner
            .decode(Some(packet), signals, false)
            .map_err(|e| MediaError::AudioDecode(e.to_string()))?;
        if frames > self.scratch.len() {
            return Err(MediaError::AudioDecode(format!(
                "decoder returned {frames} samples > capacity {}",
                self.scratch.len()
            )));
        }
        Ok(self.scratch[..frames].to_vec())
    }

    /// Reset Opus decoder state. `reset_state` errors are ignored because the
    /// host decoder trait reset is infallible; a failed reset leaves the decoder
    /// usable for subsequent packets.
    pub fn reset(&mut self) {
        let _ = self.inner.reset_state();
    }
}

#[cfg(test)]
mod tests {
    use audiopus::{
        coder::Encoder,
        Application,
    };

    use super::*;

    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    fn encode_sine(freq_hz: f32, amplitude: f32) -> Vec<u8> {
        let encoder = Encoder::new(SampleRate::Hz48000, Channels::Mono, Application::Audio)
            .expect("opus encoder");
        let pcm: Vec<i16> = (0..960)
            .map(|i| {
                let t = i as f32 / 48_000.0;
                (amplitude * (2.0 * std::f32::consts::PI * freq_hz * t).sin()) as i16
            })
            .collect();
        let mut out = vec![0u8; 4000];
        let n = encoder.encode(&pcm, &mut out).expect("opus encode");
        out.truncate(n);
        out
    }

    #[test]
    fn decodes_synthetic_opus_frames() {
        let packet = encode_sine(440.0, 8000.0);
        let mut dec = OpusDecoder::new().unwrap();
        let pcm = dec.decode(&packet).unwrap();
        assert_eq!(pcm.len(), 960);
        assert!(pcm.iter().any(|&s| s != 0));
        // Decode a second time to confirm state continuity and non-zero audio.
        let pcm2 = dec.decode(&packet).unwrap();
        assert_eq!(pcm2.len(), 960);
        assert!(pcm2.iter().any(|&s| s != 0));
        dec.reset();
        let pcm3 = dec.decode(&packet).unwrap();
        assert_eq!(pcm3.len(), 960);
        assert!(pcm3.iter().any(|&s| s != 0));
    }

    #[test]
    fn rejects_empty_and_truncated_packets_and_recovers() {
        let mut dec = OpusDecoder::new().unwrap();
        assert!(matches!(dec.decode(&[]), Err(MediaError::AudioDecode(_))));
        // Code 3 packets require a length byte; [0x03] alone must not panic.
        assert!(matches!(
            dec.decode(&[0x03]),
            Err(MediaError::AudioDecode(_))
        ));
        let packet = encode_sine(440.0, 8000.0);
        let pcm = dec.decode(&packet).unwrap();
        assert_eq!(pcm.len(), 960);
        assert!(pcm.iter().any(|&s| s != 0));
    }
}
