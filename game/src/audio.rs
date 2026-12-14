//! Sound: looping music + one-shot effects, decoded from the game's own `.xopus` (2.9.x pure-Rust Opus via `mousiki`)
//! and `.mp3` (1.0.x pure-Rust symphonia via `rodio`) files.
//!
//! Sounds are played by the names used in the original `sound.xml` (see `soundbank`): the atom decides the file variant,
//! the gain (master x mix group x atom volume), the pitch range and looping. A key that is not an atom name is treated as
//! a plain path relative to the assets folder (used only by the placeholder race).
use crate::soundbank::SoundBank;
use mousiki::{Channels, Decoder as OpusDecoder};
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, Source};
use std::collections::HashSet;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Streaming pure-Rust decoder for Angry Birds Go 2.9.x `.xopus` (`"XOpu"`) audio containers.
///
/// Format:
/// - `[0..4]`   magic `"XOpu"`
/// - `[4]`      version (`1`)
/// - `[5]`      channels (`1` = mono, `2` = stereo)
/// - `[6..8]`   u16 LE sample rate in kHz (e.g. `48` -> `48_000` Hz)
/// - `[8..12]`  u32 LE frame duration in tenths of a ms (e.g. `200` = 20 ms)
/// - `[12..16]` u32 LE total PCM frames per channel
/// - `[16..20]` u32 LE pre-skip PCM frames per channel (typically `312`)
/// - `[20..24]` u32 LE packet count
/// - `[24..28]` u32 LE payload byte length
/// - `[28..32]` u32 LE flags / reserved
/// - `[32 .. 32 + 2*N]` u16 LE packet length table
/// - `[32 + 2*N ..]`    raw Opus packets back-to-back
pub struct XopusSource {
    bytes: Vec<u8>,
    channels: u16,
    sample_rate: u32,
    total_frames: usize,
    pre_skip: usize,
    packet_count: usize,
    data_start: usize,
    looping: bool,
    decoder: OpusDecoder,
    packet_idx: usize,
    data_offset: usize,
    skip_left: usize,
    emitted_frames: usize,
    pcm_i16: Vec<i16>,
    out_buf: Vec<f32>,
    out_pos: usize,
}

impl XopusSource {
    pub fn from_bytes(bytes: Vec<u8>, looping: bool) -> Result<Self, String> {
        if bytes.len() < 32 || &bytes[0..4] != b"XOpu" {
            return Err("not an XOpu container".into());
        }
        let ch_u8 = bytes[5];
        let opus_ch = match ch_u8 {
            1 => Channels::Mono,
            2 => Channels::Stereo,
            other => return Err(format!("unsupported XOpu channel count: {other}")),
        };
        let raw_sr = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
        let sample_rate = if raw_sr == 0 {
            48_000
        } else if raw_sr < 1000 {
            raw_sr * 1000
        } else {
            raw_sr
        };
        let total_frames = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
        let pre_skip = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) as usize;
        let packet_count = u32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]) as usize;
        let data_start = 32usize
            .checked_add(packet_count.saturating_mul(2))
            .ok_or("XOpu packet table overflow")?;
        if data_start > bytes.len() || packet_count == 0 {
            return Err("truncated XOpu packet table".into());
        }
        let decoder =
            OpusDecoder::new(sample_rate, opus_ch).map_err(|e| format!("opus init: {e:?}"))?;
        // Max Opus frame size at 48 kHz is 120 ms = 5760 frames per channel.
        let max_samples = 5760 * ch_u8 as usize;
        Ok(Self {
            bytes,
            channels: ch_u8 as u16,
            sample_rate,
            total_frames,
            pre_skip,
            packet_count,
            data_start,
            looping,
            decoder,
            packet_idx: 0,
            data_offset: data_start,
            skip_left: pre_skip,
            emitted_frames: 0,
            pcm_i16: vec![0i16; max_samples],
            out_buf: Vec::with_capacity(max_samples),
            out_pos: 0,
        })
    }

    fn reset_stream(&mut self) -> bool {
        let opus_ch = if self.channels == 2 {
            Channels::Stereo
        } else {
            Channels::Mono
        };
        let Ok(dec) = OpusDecoder::new(self.sample_rate, opus_ch) else {
            return false;
        };
        self.decoder = dec;
        self.packet_idx = 0;
        self.data_offset = self.data_start;
        self.skip_left = self.pre_skip;
        self.emitted_frames = 0;
        self.out_buf.clear();
        self.out_pos = 0;
        true
    }

    fn refill(&mut self) -> bool {
        let ch = self.channels as usize;
        loop {
            if self.packet_idx >= self.packet_count
                || (self.total_frames > 0 && self.emitted_frames >= self.total_frames)
            {
                if self.looping && self.reset_stream() {
                    continue;
                }
                return false;
            }
            let len_off = 32 + self.packet_idx * 2;
            let pkt_len =
                u16::from_le_bytes([self.bytes[len_off], self.bytes[len_off + 1]]) as usize;
            let pkt_end = self.data_offset.saturating_add(pkt_len);
            if pkt_end > self.bytes.len() {
                if self.looping && self.reset_stream() {
                    continue;
                }
                return false;
            }
            let pkt = &self.bytes[self.data_offset..pkt_end];
            self.data_offset = pkt_end;
            self.packet_idx += 1;

            let decoded_frames = match self.decoder.decode(pkt, &mut self.pcm_i16, false) {
                Ok(n) => n,
                Err(_) => continue,
            };
            if decoded_frames == 0 {
                continue;
            }
            let skip = self.skip_left.min(decoded_frames);
            self.skip_left -= skip;
            let mut keep = decoded_frames - skip;
            if self.total_frames > 0 {
                let rem = self.total_frames.saturating_sub(self.emitted_frames);
                keep = keep.min(rem);
            }
            if keep == 0 {
                continue;
            }
            self.emitted_frames += keep;
            self.out_buf.clear();
            let start = skip * ch;
            let end = start + keep * ch;
            self.out_buf
                .extend(self.pcm_i16[start..end].iter().map(|&s| s as f32 / 32768.0));
            self.out_pos = 0;
            return true;
        }
    }
}

impl Iterator for XopusSource {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        if self.out_pos >= self.out_buf.len() && !self.refill() {
            return None;
        }
        let s = self.out_buf[self.out_pos];
        self.out_pos += 1;
        Some(s)
    }
}

impl Source for XopusSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        std::num::NonZero::new(self.channels).unwrap()
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        std::num::NonZero::new(self.sample_rate).unwrap()
    }

    fn total_duration(&self) -> Option<Duration> {
        if self.looping || self.total_frames == 0 || self.sample_rate == 0 {
            None
        } else {
            Some(Duration::from_secs_f64(
                self.total_frames as f64 / self.sample_rate as f64,
            ))
        }
    }
}

enum DecodedSource {
    Mp3(Decoder<Cursor<Vec<u8>>>),
    Xopus(XopusSource),
}

impl Iterator for DecodedSource {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        match self {
            Self::Mp3(d) => d.next(),
            Self::Xopus(x) => x.next(),
        }
    }
}

impl Source for DecodedSource {
    fn current_span_len(&self) -> Option<usize> {
        match self {
            Self::Mp3(d) => d.current_span_len(),
            Self::Xopus(x) => x.current_span_len(),
        }
    }

    fn channels(&self) -> rodio::ChannelCount {
        match self {
            Self::Mp3(d) => d.channels(),
            Self::Xopus(x) => x.channels(),
        }
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        match self {
            Self::Mp3(d) => d.sample_rate(),
            Self::Xopus(x) => x.sample_rate(),
        }
    }

    fn total_duration(&self) -> Option<Duration> {
        match self {
            Self::Mp3(d) => d.total_duration(),
            Self::Xopus(x) => x.total_duration(),
        }
    }
}

pub struct Audio {
    sink: MixerDeviceSink,
    music: Player,
    engine: Player,
    engine_loaded: bool,
    assets: PathBuf,
    bank: Option<SoundBank>,
    current_music: Option<String>,
    rng: u32,
    /// Files that failed to open or decode so we report once and skip retries.
    missing: HashSet<PathBuf>,
    /// The settings screen's sound switch is off: music and the engine loop are paused, effects are dropped.
    muted: bool,
}

impl Audio {
    /// `None` (with a message on stderr) when there is no usable output device; the game then runs silent.
    pub fn new(assets: &Path) -> Option<Audio> {
        let mut sink = match DeviceSinkBuilder::open_default_sink() {
            Ok(sink) => sink,
            Err(e) => {
                eprintln!("audio disabled: {e}");
                return None;
            }
        };
        sink.log_on_drop(false);
        let music = Player::connect_new(&sink.mixer());
        let engine = Player::connect_new(&sink.mixer());
        engine.set_volume(0.0);
        let bank = match SoundBank::load(assets) {
            Ok(bank) => Some(bank),
            Err(e) => {
                eprintln!("sound.xml not loaded, using default volumes: {e}");
                None
            }
        };
        Some(Audio {
            sink,
            music,
            engine,
            engine_loaded: false,
            assets: assets.to_path_buf(),
            bank,
            current_music: None,
            rng: 0x1234_5678,
            missing: HashSet::new(),
            muted: false,
        })
    }

    /// ABKSound::Core::CController::Mute / Unmute, as driven by CSettingsScreen::OnSoundSelected.
    pub fn set_muted(&mut self, muted: bool) {
        if muted == self.muted {
            return;
        }
        self.muted = muted;
        if muted {
            self.music.pause();
            self.engine.pause();
        } else {
            self.music.play();
            self.engine.play();
        }
    }

    fn random(&mut self) -> f32 {
        self.rng = self.rng.wrapping_mul(1664525).wrapping_add(1013904223);
        ((self.rng >> 8) & 0xFFFF) as f32 / 65535.0
    }

    /// The kart's rolling / engine loop. `Some((volume, pitch))` while racing, `None` when silent.
    pub fn set_engine(&mut self, state: Option<(f32, f32)>) {
        match state {
            Some((volume, pitch)) => {
                if !self.engine_loaded {
                    let candidate = [
                        "pak/audio/sounds_core/karts/aby_kart_rolling_wood_upgrade1.xopus",
                        "audio/karts/aby_kart_rolling_wood_upgrade1.mp3",
                    ]
                    .into_iter()
                    .find(|rel| self.assets.join(rel).is_file())
                    .unwrap_or("audio/karts/aby_kart_rolling_wood_upgrade1.mp3");
                    match self.decode_path(candidate, true) {
                        Ok(source) => {
                            match source {
                                DecodedSource::Xopus(x) => self.engine.append(x),
                                DecodedSource::Mp3(d) => self.engine.append(d.repeat_infinite()),
                            }
                            if !self.muted {
                                self.engine.play();
                            }
                            self.engine_loaded = true;
                        }
                        Err(e) => {
                            if !e.is_empty() {
                                eprintln!("engine: {e}");
                            }
                            return;
                        }
                    }
                }
                self.engine.set_volume(volume);
                self.engine.set_speed(pitch);
            }
            None => self.engine.set_volume(0.0),
        }
    }

    /// Decodes `relative` (under the assets folder). Supports both `.xopus` (`"XOpu"`) and `.mp3`.
    fn decode_path(
        &mut self,
        relative: impl AsRef<Path>,
        looping: bool,
    ) -> Result<DecodedSource, String> {
        let path = self.assets.join(relative);
        if self.missing.contains(&path) {
            return Err(String::new());
        }
        let decoded = std::fs::read(&path)
            .map_err(|e| format!("{}: {e}", path.display()))
            .and_then(|bytes| {
                if bytes.len() >= 4 && &bytes[0..4] == b"XOpu" {
                    XopusSource::from_bytes(bytes, looping)
                        .map(DecodedSource::Xopus)
                        .map_err(|e| format!("{}: {e}", path.display()))
                } else {
                    Decoder::new(Cursor::new(bytes))
                        .map(DecodedSource::Mp3)
                        .map_err(|e| format!("{}: {e}", path.display()))
                }
            });
        if decoded.is_err() {
            self.missing.insert(path);
        }
        decoded
    }

    /// (file, gain, semitone shift, looping) for `key`: an atom name from sound.xml, else a plain path.
    fn resolve(&mut self, key: &str) -> (PathBuf, f32, f32, bool) {
        if let Some(bank) = &self.bank {
            if let Some(atom) = bank.atom(key).cloned() {
                let pick = (self.random() * atom.variants.len().max(1) as f32) as usize;
                let semitones = if atom.max_pitch > atom.min_pitch {
                    atom.min_pitch + (atom.max_pitch - atom.min_pitch) * self.random()
                } else {
                    0.0
                };
                if let Some(file) = self.bank.as_ref().unwrap().file(&atom, pick) {
                    return (
                        file.to_path_buf(),
                        self.bank.as_ref().unwrap().gain(&atom),
                        semitones,
                        atom.looping,
                    );
                }
                eprintln!("sound {key}: file not in the APK (downloaded content)");
            }
        }
        (PathBuf::from(key), 0.8, 0.0, false)
    }

    /// Starts music `key` looping, unless it is already the current track.
    pub fn play_music(&mut self, key: &str) {
        if self.current_music.as_deref() == Some(key) {
            return;
        }
        let (file, gain, _, _) = self.resolve(key);
        match self.decode_path(&file, true) {
            Ok(source) => {
                self.music.clear();
                self.music.set_volume(gain);
                match source {
                    DecodedSource::Xopus(x) => self.music.append(x),
                    DecodedSource::Mp3(d) => self.music.append(d.repeat_infinite()),
                }
                if self.muted {
                    self.music.pause();
                } else {
                    self.music.play();
                }
                self.current_music = Some(key.to_string());
            }
            Err(e) if !e.is_empty() => eprintln!("music: {e}"),
            Err(_) => {}
        }
    }

    pub fn stop_music(&mut self) {
        self.music.clear();
        self.current_music = None;
    }

    pub fn play_sfx(&mut self, key: &str) {
        if self.muted {
            return;
        }
        let (file, gain, semitones, _) = self.resolve(key);
        match self.decode_path(&file, false) {
            Ok(source) => {
                let speed = 2f32.powf(semitones / 12.0);
                self.sink.mixer().add(source.speed(speed).amplify(gain));
            }
            Err(e) if !e.is_empty() => eprintln!("sfx: {e}"),
            Err(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_shipped_xopus_sfx_music_and_engine() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets");
        let ui_bytes = std::fs::read(root.join("pak/audio/sounds_core/ui/aby_ui_forward.xopus"))
            .expect("ui forward xopus");
        let ui = XopusSource::from_bytes(ui_bytes, false).expect("decode ui forward");
        assert_eq!(ui.channels().get(), 1);
        assert_eq!(ui.sample_rate().get(), 48_000);
        let samples: Vec<f32> = ui.collect();
        assert_eq!(samples.len(), 12_636);
        assert!(samples.iter().all(|s| s.is_finite()));
        let peak = samples.iter().fold(0.0f32, |m, &s| m.max(s.abs()));
        assert!(peak > 0.05, "decoded UI click should not be silent (peak={peak})");

        let mus_bytes = std::fs::read(root.join("pak/audio/music_core/aby_music_main_menu.xopus"))
            .expect("main menu music xopus");
        let mut mus = XopusSource::from_bytes(mus_bytes, true).expect("decode music");
        assert_eq!(mus.channels().get(), 2);
        assert_eq!(mus.sample_rate().get(), 48_000);
        let chunk: Vec<f32> = mus.by_ref().take(48_000 * 2).collect();
        assert_eq!(chunk.len(), 96_000);
        let mus_peak = chunk.iter().fold(0.0f32, |m, &s| m.max(s.abs()));
        assert!(mus_peak > 0.05, "decoded menu music should not be silent (peak={mus_peak})");

        let eng_path = root.join("pak/audio/sounds_core/karts/aby_kart_rolling_wood_upgrade1.xopus");
        if eng_path.is_file() {
            let eng_bytes = std::fs::read(&eng_path).expect("engine xopus");
            let mut eng = XopusSource::from_bytes(eng_bytes, true).expect("decode engine");
            let eng_chunk: Vec<f32> = eng.by_ref().take(24_000).collect();
            assert_eq!(eng_chunk.len(), 24_000);
        }
    }
}
