//! Music playback control on [`AudioContext`].
//!
//! The crossfade logic lives in [`MusicDirector`](crate::music::MusicDirector). Registered tracks
//! (encoded Ogg / MP3 / FLAC / WAV bytes) are streamed from memory through kira in a loop, one
//! voice per track, and [`AudioContext::update_music`] applies the crossfade gains to those voices
//! ([`MusicVoices`](crate::music_apply::MusicVoices)). Without an audio device everything still
//! works as pure logic: no voice is started and the frames are returned as before.

use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;

use kira::Tween;
use kira::sound::FromFileError;
use kira::sound::streaming::{StreamingSoundData, StreamingSoundHandle};
use thiserror::Error;

use crate::context::{AudioContext, gain_to_db};
use crate::music::{MusicDirector, MusicFrame};
use crate::music_apply::MusicVoice;

/// Crossfade time in seconds used until [`AudioContext::set_music_crossfade`] is called.
pub(crate) const DEFAULT_MUSIC_CROSSFADE_SECONDS: f32 = 2.0;

/// Why a music file could not be registered.
#[derive(Debug, Error)]
pub enum MusicError {
    /// The bytes are not a supported audio file.
    #[error("music file could not be decoded: {0}")]
    Decode(String),
    /// The file could not be read from disk.
    #[error("music file could not be read: {0}")]
    Io(String),
}

/// Where the encoded bytes of a music track come from.
pub(crate) enum MusicSource {
    /// The whole file, in memory.
    Memory(Arc<[u8]>),
    /// A file read from disk while the track plays.
    File(PathBuf),
}

/// A streaming kira sound used as a music voice.
pub struct KiraMusicVoice {
    handle: StreamingSoundHandle<FromFileError>,
}

impl MusicVoice for KiraMusicVoice {
    fn set_volume(&mut self, gain: f32) {
        self.handle.set_volume(gain_to_db(gain), Tween::default());
    }

    fn stop(&mut self) {
        self.handle.stop(Tween::default());
    }
}

fn open_stream(bytes: &Arc<[u8]>) -> Result<StreamingSoundData<FromFileError>, FromFileError> {
    StreamingSoundData::from_cursor(Cursor::new(Arc::clone(bytes)))
}

impl AudioContext {
    /// Registers the encoded bytes of a music file under `name` (replacing an earlier one).
    ///
    /// The header is decoded once to reject bad data; the file is streamed from memory when the
    /// track plays.
    pub fn register_music(
        &mut self,
        name: impl Into<String>,
        bytes: Vec<u8>,
    ) -> Result<(), MusicError> {
        let bytes: Arc<[u8]> = bytes.into();
        open_stream(&bytes).map_err(|e| MusicError::Decode(e.to_string()))?;
        self.music_sources
            .insert(name.into(), MusicSource::Memory(bytes));
        Ok(())
    }

    /// Registers a music file by path (Ogg, MP3, FLAC, WAV). The header is checked now; the file
    /// is streamed from disk when the track plays.
    pub fn register_music_file(
        &mut self,
        name: impl Into<String>,
        path: impl Into<PathBuf>,
    ) -> Result<(), MusicError> {
        let path: PathBuf = path.into();
        StreamingSoundData::from_file(&path).map_err(|e| match e {
            FromFileError::IoError(io) => MusicError::Io(io.to_string()),
            other => MusicError::Decode(other.to_string()),
        })?;
        self.music_sources
            .insert(name.into(), MusicSource::File(path));
        Ok(())
    }

    /// Whether a track of that name is registered.
    pub fn has_music(&self, name: &str) -> bool {
        self.music_sources.contains_key(name)
    }

    /// Number of streaming voices that are alive (playing or fading out).
    pub fn playing_music_voices(&self) -> usize {
        self.music_voices.len()
    }

    /// Sets the crossfade time for music changes. Default 2.0 s.
    ///
    /// The director fixes its crossfade at construction, so it is rebuilt here. The current track,
    /// if any, is replayed on the new director. Tracks that were still fading out are dropped.
    /// A negative or NaN value switches instantly.
    pub fn set_music_crossfade(&mut self, seconds: f32) {
        let current = self.music.current().map(str::to_owned);
        self.music = MusicDirector::new(seconds);
        if let Some(track) = current {
            self.music.play(&track);
        }
    }

    /// Starts `track` fading in and fades the other tracks out. Playing the current track again
    /// does nothing. With a device and a registered file the track starts streaming (silent until
    /// [`Self::update_music`] raises it).
    ///
    /// Adaptive music (see [`Self::play_adaptive_music`]) keeps playing: its layers live under
    /// namespaced voice keys the director never addresses (F8-07).
    pub fn play_music(&mut self, track: &str) {
        self.music.play(track);
        self.start_music_voice(track);
    }

    /// Fades the crossfaded director out. Adaptive layers are not affected; use
    /// [`Self::stop_adaptive_music`] for them, or [`Self::stop_all_music`] for both.
    pub fn stop_music(&mut self) {
        self.music.stop();
    }

    /// Fades both the crossfaded director and the adaptive layers out.
    pub fn stop_all_music(&mut self) {
        self.stop_music();
        self.stop_adaptive_music();
    }

    /// The selected music track, if any.
    pub fn current_music(&self) -> Option<&str> {
        self.music.current()
    }

    /// Advances the music fades by `dt` seconds, applies the gains to the streaming voices and
    /// returns the frame: the gains of the audible tracks and the tracks that went silent.
    pub fn update_music(&mut self, dt: f32) -> MusicFrame {
        let frame = self.music.update(dt);
        self.music_voices.apply(&frame);
        self.update_adaptive_music(dt);
        frame
    }

    /// Starts the streaming voice of `track` unless it already has one.
    fn start_music_voice(&mut self, track: &str) {
        if self.music_voices.contains(track) {
            return;
        }
        if let Some(voice) = self.open_music_voice(track) {
            self.music_voices.insert(track, voice);
        }
    }

    /// Opens a silent looping stream of `track` without registering it. `None` without a device,
    /// for an unregistered track, or when the file cannot be opened.
    pub(crate) fn open_music_voice(&mut self, track: &str) -> Option<KiraMusicVoice> {
        if !self.is_available() {
            return None;
        }
        let opened = match self.music_sources.get(track)? {
            MusicSource::Memory(bytes) => open_stream(bytes),
            MusicSource::File(path) => StreamingSoundData::from_file(path),
        };
        let data = match opened {
            Ok(data) => data,
            Err(e) => {
                log::warn!("music track `{track}` could not be opened: {e}");
                return None;
            }
        };
        self.start_music_stream(data)
            .map(|handle| KiraMusicVoice { handle })
    }
}
