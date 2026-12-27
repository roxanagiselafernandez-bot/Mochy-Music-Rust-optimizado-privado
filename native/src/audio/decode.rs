// one long-lived thread that turns the current song into samples at the speaker's rate, fades into the next one, and keeps the ring topped up

use super::stream::{Reader, StreamBuffer};
use super::Shared;
use rtrb::Producer;
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};
use std::f32::consts::FRAC_PI_2;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::common::Tier;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::Time;

// the resampler takes the song this many frames at a time
const CHUNK: usize = 1024;

// the next song only opens once this much of it has arrived, so opening it never stalls the one still playing
const NEXT_READY_BYTES: usize = 192 * 1024;

pub(crate) enum Command {
    Load { buffer: Arc<StreamBuffer>, gain: f32, duration: f64 },
    // the song to fade into (or follow with no gap) once this one nears its end
    Queue { buffer: Arc<StreamBuffer>, gain: f32, duration: f64 },
    Unqueue,
    Seek(f64),
    Stop,
}

// the song being decoded, its demuxer, its decoder and the resampler between its rate and the speaker's
struct Session {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    meta: super::DecodedMeta,
    resampler: Option<Fft<f32>>,
    // decoded stereo waiting to fill a resampler chunk
    pending: Vec<f32>,
    // how many frames one tick of the file's clock lasts, webm counts in milliseconds and m4a in frames
    tick_frames: f64,
    in_rate: f64,
    // frames to throw away after a seek, which lands a little before where it was asked to
    skip: u64,
    scratch: Vec<f32>,
}

// a song with what it needs around its session, its bytes, its loudness evening, its length and how far it has been decoded
struct Track {
    session: Session,
    buffer: Arc<StreamBuffer>,
    gain: f32,
    duration: f64,
    // output frames made from it so far, which says where in the song the decoder is
    frames: u64,
}

// a song waiting its turn, not opened yet
struct Queued {
    buffer: Arc<StreamBuffer>,
    gain: f32,
    duration: f64,
}

// two songs overlapping, the outgoing one fading down while the next one comes up
struct Fade {
    next: Track,
    done: u64,
    total: u64,
    out: Vec<f32>,
    inc: Vec<f32>,
    out_ended: bool,
}

struct Decoder {
    shared: Arc<Shared>,
    rate: u32,
    channels: usize,
    current: Option<Track>,
    // the song that just ran out, kept so going back to its start (repeat does) has something to play
    finished: Option<Track>,
    queued: Option<Queued>,
    fade: Option<Fade>,
    // samples ready for the ring, and the frames written into it so far
    ready: Vec<f32>,
    written: u64,
}

pub(crate) fn run(commands: Receiver<Command>, mut ring: Producer<f32>, shared: Arc<Shared>, out_rate: u32, out_channels: usize) {
    let mut d = Decoder { shared, rate: out_rate, channels: out_channels, current: None, finished: None, queued: None, fade: None, ready: Vec::new(), written: 0 };
    loop {
        // when idle it sleeps until told to do something, and when busy it only glances at the mailbox between chunks
        let command = if d.current.is_none() && d.ready.is_empty() {
            match commands.recv() {
                Ok(c) => Some(c),
                Err(_) => return,
            }
        } else {
            match commands.recv_timeout(Duration::ZERO) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };
        if let Some(command) = command {
            d.obey(command);
            continue;
        }

        // samples go into the ring in whole frames, as many as fit, and the rest waits for the speaker to make room
        if !d.ready.is_empty() {
            let fits = (ring.slots() / d.channels) * d.channels;
            let n = fits.min(d.ready.len());
            if n == 0 {
                // the ring holds half a second: no need to look often, and a command wakes it at once
                match commands.recv_timeout(Duration::from_millis(20)) {
                    Ok(command) => d.obey(command),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                }
                continue;
            }
            if let Ok(chunk) = ring.write_chunk_uninit(n) {
                chunk.fill_from_iter(d.ready.drain(..n));
                d.written += (n / d.channels) as u64;
            }
            continue;
        }
        d.produce();
    }
}

impl Decoder {
    fn obey(&mut self, command: Command) {
        match command {
            Command::Load { buffer, gain, duration } => {
                self.ready.clear();
                self.finished = None;
                self.fade = None;
                self.queued = None;
                self.flush(0.0);
                self.shared.decoded_all.store(false, Ordering::Release);
                self.shared.ended.store(false, Ordering::Release);
                self.current = match open(buffer.clone(), self.rate) {
                    Ok(session) => {
                        if let Ok(mut slot) = self.shared.decoded.lock() {
                            *slot = session.meta.clone();
                        }
                        Some(Track { session, buffer, gain, duration, frames: 0 })
                    }
                    // a song skipped while it was still opening goes quietly, or its error would land on the next one
                    Err(e) => {
                        if !buffer.dropped() {
                            self.shared.fail(e);
                        }
                        None
                    }
                };
            }
            Command::Queue { buffer, gain, duration } => {
                if self.fade.is_none() {
                    self.queued = Some(Queued { buffer, gain, duration });
                }
            }
            Command::Unqueue => {
                if self.fade.is_none() {
                    self.queued = None;
                }
            }
            Command::Seek(seconds) => {
                // a switch the speaker hasn't reached yet happens now, so the ui and the sound agree on which song this seek is in
                if self.shared.switch_at.swap(u64::MAX, Ordering::AcqRel) != u64::MAX {
                    self.shared.switched.store(true, Ordering::Release);
                }
                // a fade in progress is called off, and the next song goes back to waiting
                if let Some(fade) = self.fade.take() {
                    self.queued = Some(Queued { buffer: fade.next.buffer, gain: fade.next.gain, duration: fade.next.duration });
                }
                if self.current.is_none() {
                    // opened afresh, a reader that got to the end of an m4a or webm gives nothing more after a seek
                    self.current = self.finished.take().and_then(|t| Some(Track { session: open(t.buffer.clone(), self.rate).ok()?, ..t }));
                }
                if let Some(track) = &mut self.current {
                    self.ready.clear();
                    track.session.seek(seconds);
                    track.frames = (seconds * self.rate as f64) as u64;
                    self.flush(seconds);
                    self.shared.decoded_all.store(false, Ordering::Release);
                    self.shared.ended.store(false, Ordering::Release);
                }
            }
            Command::Stop => {
                self.current = None;
                self.finished = None;
                self.queued = None;
                self.fade = None;
                self.ready.clear();
                self.flush(0.0);
            }
        }
    }

    // empties what's queued for the speaker and starts counting the position again from seconds
    fn flush(&self, seconds: f64) {
        self.shared.switch_at.store(u64::MAX, Ordering::Release);
        self.shared.base_ms.store((seconds * 1000.0) as u64, Ordering::Release);
        self.shared.flush.store(true, Ordering::Release);
        // the speaker drops what's queued on its next pass, which is a few milliseconds away
        for _ in 0..100 {
            if !self.shared.flush.load(Ordering::Acquire) {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    // where in the output the next sample to be made will land
    fn produced(&self) -> u64 {
        self.written + (self.ready.len() / self.channels) as u64
    }

    fn fade_secs(&self) -> f64 {
        self.shared.crossfade_ms.load(Ordering::Acquire) as f64 / 1000.0
    }

    fn produce(&mut self) {
        if self.fade.is_some() {
            self.produce_fade();
            return;
        }
        let Some(track) = &self.current else { return };
        // close enough to the end with the next song in hand, so start fading
        let fade = self.fade_secs();
        let at = track.frames as f64 / self.rate as f64;
        let due = fade > 0.05 && track.duration > fade * 2.0 && at >= track.duration - fade;
        if due && self.queued.as_ref().is_some_and(|q| q.buffer.has_enough(NEXT_READY_BYTES)) {
            if let Some(next) = self.open_queued() {
                let total = (fade * self.rate as f64) as u64;
                self.mark_switch();
                self.fade = Some(Fade { next, done: 0, total: total.max(1), out: Vec::new(), inc: Vec::new(), out_ended: false });
                return;
            }
        }
        let Some(track) = &mut self.current else { return };
        match track.session.next_stereo() {
            Some(mut stereo) => {
                scale(&mut stereo, track.gain);
                track.frames += (stereo.len() / 2) as u64;
                spread(&stereo, self.channels, &mut self.ready);
            }
            None => self.finish_current(),
        }
    }

    // the song ran out, a failed download says so unless the song was skipped, a queued song follows with no gap, otherwise the speaker plays out what's left
    fn finish_current(&mut self) {
        if let Some(track) = self.current.as_ref().filter(|t| t.buffer.failed()) {
            let skipped = track.buffer.dropped();
            self.current = None;
            if !skipped {
                self.shared.fail("The connection dropped partway through this song.".into());
            }
            return;
        }
        if self.queued.is_some() {
            if let Some(next) = self.open_queued() {
                if let Ok(mut slot) = self.shared.decoded.lock() {
                    *slot = next.session.meta.clone();
                }
                self.mark_switch();
                self.current = Some(next);
                return;
            }
        }
        self.finished = self.current.take();
        self.shared.decoded_all.store(true, Ordering::Release);
    }

    fn open_queued(&mut self) -> Option<Track> {
        let q = self.queued.take()?;
        match open(q.buffer.clone(), self.rate) {
            Ok(session) => Some(Track { session, buffer: q.buffer, gain: q.gain, duration: q.duration, frames: 0 }),
            Err(_) => None,
        }
    }

    // the speaker counts the next song from here on
    fn mark_switch(&self) {
        self.shared.switch_at.store(self.produced(), Ordering::Release);
    }

    // both songs, mixed on equal-power curves, one chunk at a time
    fn produce_fade(&mut self) {
        let Some(fade) = &mut self.fade else { return };
        let Some(cur) = &mut self.current else {
            // nothing to fade from any more, the next song simply carries on
            if let Some(f) = self.fade.take() {
                self.current = Some(f.next);
            }
            return;
        };
        let want = CHUNK * 2;
        while fade.out.len() < want && !fade.out_ended {
            match cur.session.next_stereo() {
                Some(mut s) => {
                    scale(&mut s, cur.gain);
                    fade.out.extend_from_slice(&s);
                }
                None => fade.out_ended = true,
            }
        }
        let mut next_ended = false;
        while fade.inc.len() < want {
            match fade.next.session.next_stereo() {
                Some(mut s) => {
                    scale(&mut s, fade.next.gain);
                    fade.inc.extend_from_slice(&s);
                }
                None => {
                    next_ended = true;
                    break;
                }
            }
        }
        let frames = if fade.out_ended { fade.inc.len() / 2 } else { (fade.out.len() / 2).min(fade.inc.len() / 2) };
        let mut mixed = Vec::with_capacity(frames * 2);
        for k in 0..frames {
            let t = ((fade.done + k as u64) as f32 / fade.total as f32).min(1.0);
            let (down, up) = ((t * FRAC_PI_2).cos(), (t * FRAC_PI_2).sin());
            let a = |i: usize| fade.out.get(i).copied().unwrap_or(0.0);
            mixed.push(a(k * 2) * down + fade.inc[k * 2] * up);
            mixed.push(a(k * 2 + 1) * down + fade.inc[k * 2 + 1] * up);
        }
        fade.out.drain(..(frames * 2).min(fade.out.len()));
        fade.inc.drain(..frames * 2);
        fade.done += frames as u64;
        fade.next.frames += frames as u64;
        cur.frames += frames as u64;
        spread(&mixed, self.channels, &mut self.ready);
        let over = fade.done >= fade.total || (fade.out_ended && fade.out.is_empty()) || next_ended;
        if over {
            if let Some(f) = self.fade.take() {
                let mut rest = f.inc;
                if !rest.is_empty() {
                    spread(&std::mem::take(&mut rest), self.channels, &mut self.ready);
                }
                if let Ok(mut slot) = self.shared.decoded.lock() {
                    *slot = f.next.session.meta.clone();
                }
                self.current = Some(f.next);
            }
        }
    }
}

fn scale(stereo: &mut [f32], gain: f32) {
    if (gain - 1.0).abs() > 1e-4 {
        stereo.iter_mut().for_each(|s| *s *= gain);
    }
}

// symphonia's own decoders plus opus, built once, so a phone's opus files and webm downloads play like any other song
fn codecs() -> &'static CodecRegistry {
    static CODECS: OnceLock<CodecRegistry> = OnceLock::new();
    CODECS.get_or_init(|| {
        let mut registry = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut registry);
        registry.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(Tier::Fallback);
        registry
    })
}

fn open(buffer: Arc<StreamBuffer>, out_rate: u32) -> Result<Session, String> {
    let failed = buffer.clone();
    let source = MediaSourceStream::new(Box::new(Reader::new(buffer)), MediaSourceStreamOptions::default());
    let mut hint = Hint::new();
    hint.with_extension("m4a");
    let format = symphonia::default::get_probe().probe(&hint, source, FormatOptions::default(), MetadataOptions::default()).map_err(|_| {
        if failed.failed() {
            "Couldn't download this song. Check your connection and try again.".to_string()
        } else {
            "This song's file looks damaged, so it can't play.".to_string()
        }
    })?;
    let track = format.default_track(TrackType::Audio).ok_or("This song has no sound in it.")?;
    let track_id = track.id;
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or("This song has no sound in it.")?.clone();
    let decoder = codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default())
        .map_err(|_| "This song comes in a format the app can't play yet.".to_string())?;
    let in_rate = params.sample_rate.unwrap_or(44_100);
    let tick_frames = track.time_base.map_or(1.0, |tb| tb.numer.get() as f64 / tb.denom.get() as f64 * in_rate as f64);
    let channels = params.channels.as_ref().map(|c| c.count()).filter(|&n| n > 0);
    let meta = super::DecodedMeta {
        codec: Some(decoder.codec_info().short_name.to_uppercase()),
        sample_rate: params.sample_rate,
        channels,
        bit_depth: params.bits_per_sample,
        resampled_from: (in_rate != out_rate).then_some(in_rate),
        resampled_to: (in_rate != out_rate).then_some(out_rate),
    };
    let resampler = if in_rate == out_rate {
        None
    } else {
        Some(Fft::<f32>::new(in_rate as usize, out_rate as usize, CHUNK, 2, FixedSync::Input).map_err(|_| "Couldn't match the speaker's sample rate.".to_string())?)
    };
    Ok(Session { format, decoder, track: track_id, meta, resampler, pending: Vec::new(), tick_frames, in_rate: in_rate as f64, skip: 0, scratch: Vec::new() })
}

impl Session {
    fn seek(&mut self, seconds: f64) {
        let wanted = seconds.max(0.0);
        let mut ask = wanted;
        for _ in 0..3 {
            let Some(time) = Time::try_from_secs_f64(ask) else { return };
            let Ok(seeked) = self.format.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(self.track) }) else { break };
            let late = seeked.actual_ts.get().saturating_sub(seeked.required_ts.get()) as f64 * self.tick_frames / self.in_rate + ask - wanted;
            // landing before it leaves frames to throw away, and landing after it leaves none
            self.skip = (-late * self.in_rate).max(0.0) as u64;
            // some webm files land a whole cluster too far, so it's asked for that much earlier
            if late < 0.1 || ask == 0.0 {
                break;
            }
            ask = (ask - late).max(0.0);
            // the packet it stopped at stays in hand and would answer the next try
            let _ = self.format.next_packet();
        }
        self.decoder.reset();
        self.pending.clear();
        if let Some(r) = &mut self.resampler {
            r.reset();
        }
    }

    // the next stretch of the song as interleaved stereo at the speaker's rate, or none at the end
    fn next_stereo(&mut self) -> Option<Vec<f32>> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) | Err(_) => return self.drain(),
            };
            if packet.track_id != self.track {
                continue;
            }
            // a damaged packet is skipped rather than ending the song
            let Ok(decoded) = self.decoder.decode(&packet) else { continue };
            let channels = decoded.spec().channels().count().max(1);
            self.scratch.clear();
            decoded.copy_to_vec_interleaved::<f32>(&mut self.scratch);
            let mut stereo = to_stereo(&self.scratch, channels);
            if self.skip > 0 {
                let drop = (self.skip as usize).min(stereo.len() / 2);
                stereo.drain(..drop * 2);
                self.skip -= drop as u64;
            }
            let out = self.resample(stereo, false);
            if !out.is_empty() {
                return Some(out);
            }
        }
    }

    // whatever the resampler is still holding once the song has run out
    fn drain(&mut self) -> Option<Vec<f32>> {
        if self.resampler.is_none() || self.pending.is_empty() {
            return None;
        }
        let out = self.resample(Vec::new(), true);
        (!out.is_empty()).then_some(out)
    }

    fn resample(&mut self, stereo: Vec<f32>, last: bool) -> Vec<f32> {
        let Some(resampler) = &mut self.resampler else { return stereo };
        self.pending.extend_from_slice(&stereo);
        let mut out = Vec::new();
        let mut chunk_out = vec![0.0f32; resampler.output_frames_max() * 2];
        while self.pending.len() >= CHUNK * 2 || (last && !self.pending.is_empty()) {
            let frames = (self.pending.len() / 2).min(CHUNK);
            let mut input = self.pending[..frames * 2].to_vec();
            // the final short chunk is padded with silence because the resampler only takes whole chunks
            input.resize(CHUNK * 2, 0.0);
            let Ok(input_adapter) = InterleavedSlice::new(&input, 2, CHUNK) else { break };
            let out_frames = resampler.output_frames_max();
            let Ok(mut output_adapter) = InterleavedSlice::new_mut(&mut chunk_out, 2, out_frames) else { break };
            let Ok((_, produced)) = resampler.process_into_buffer(&input_adapter, &mut output_adapter, None) else { break };
            out.extend_from_slice(&chunk_out[..produced * 2]);
            self.pending.drain(..frames * 2);
        }
        out
    }
}

fn to_stereo(samples: &[f32], channels: usize) -> Vec<f32> {
    match channels {
        2 => samples.to_vec(),
        1 => samples.iter().flat_map(|s| [*s, *s]).collect(),
        n => samples.chunks(n).flat_map(|f| [f[0], f[1]]).collect(),
    }
}

// stereo laid out for however many channels the speaker has, left and right first and any others silent
fn spread(stereo: &[f32], channels: usize, out: &mut Vec<f32>) {
    if channels == 2 {
        out.extend_from_slice(stereo);
        return;
    }
    for frame in stereo.chunks(2) {
        match channels {
            1 => out.push((frame[0] + frame[1]) * 0.5),
            _ => {
                out.push(frame[0]);
                out.push(frame[1]);
                out.extend(std::iter::repeat_n(0.0, channels - 2));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // every song saved by the downloads queue opens and decodes to the end with the player's own decoder.
    // MOCHY_DL_DIR is the Downloads folder to check.
    #[test]
    #[ignore]
    fn downloaded_files_decode_whole() {
        let dir = std::env::var("MOCHY_DL_DIR").expect("MOCHY_DL_DIR");
        let mut checked = 0;
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if !matches!(path.extension().and_then(|e| e.to_str()), Some("m4a" | "webm")) {
                continue;
            }
            let buffer = StreamBuffer::from_file(path.clone()).expect("open");
            let mut session = open(buffer, 48_000).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let mut samples = 0usize;
            while let Some(s) = session.next_stereo() {
                samples += s.len();
            }
            let secs = samples as f64 / 2.0 / 48_000.0;
            println!("{} {} {:.0}s", path.file_name().unwrap().to_string_lossy(), session.meta.codec.clone().unwrap_or_default(), secs);
            assert!(secs > 30.0, "{} decoded only {secs:.1}s", path.display());
            checked += 1;
        }
        assert!(checked > 0);
    }

    // a tenth of a second of sound as a wav, played to its end by a decoder with no speaker
    fn played_out() -> Decoder {
        let data: Vec<u8> = (0..4_800i16).flat_map(|i| (i % 100 * 200).to_le_bytes().repeat(2)).collect();
        let mut wav = b"RIFF".to_vec();
        wav.extend((36 + data.len() as u32).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        for (value, size) in [(1u32, 2), (2, 2), (48_000, 4), (192_000, 4), (4, 2), (16, 2)] {
            wav.extend(&value.to_le_bytes()[..size]);
        }
        wav.extend(b"data");
        wav.extend((data.len() as u32).to_le_bytes());
        wav.extend(&data);
        let buffer = StreamBuffer::new();
        buffer.set_total(wav.len() as u64);
        buffer.push(&wav);
        buffer.finish(true);
        let mut d = Decoder { shared: Arc::default(), rate: 48_000, channels: 2, current: None, finished: None, queued: None, fade: None, ready: Vec::new(), written: 0 };
        d.obey(Command::Load { buffer, gain: 1.0, duration: 0.1 });
        while d.current.is_some() {
            d.produce();
        }
        assert_eq!(d.ready.len(), 9_600);
        assert!(d.shared.decoded_all.load(Ordering::Acquire));
        d
    }

    #[test]
    fn a_finished_song_plays_again_when_repeated() {
        let mut d = played_out();
        for _ in 0..2 {
            d.obey(Command::Seek(0.0));
            assert!(!d.shared.decoded_all.load(Ordering::Acquire));
            while d.current.is_some() {
                d.produce();
            }
            assert_eq!(d.ready.len(), 9_600, "the whole song, once more");
        }
    }

    // the kind of file youtube sends, which behaves differently from a wav once it has been read to the end
    #[test]
    fn a_finished_m4a_plays_again_when_repeated() {
        let song = include_bytes!("testdata/tone.m4a");
        let buffer = StreamBuffer::new();
        buffer.set_total(song.len() as u64);
        buffer.push(song);
        buffer.finish(true);
        let mut d = Decoder { shared: Arc::default(), rate: 48_000, channels: 2, current: None, finished: None, queued: None, fade: None, ready: Vec::new(), written: 0 };
        d.obey(Command::Load { buffer, gain: 1.0, duration: 1.0 });
        while d.current.is_some() {
            d.produce();
        }
        let whole = d.ready.len();
        assert!(whole > 80_000, "decoded only {whole} samples");
        for _ in 0..2 {
            d.obey(Command::Seek(0.0));
            while d.current.is_some() {
                d.produce();
            }
            assert_eq!(d.ready.len(), whole, "the whole song, once more");
        }
    }

    #[test]
    fn a_stopped_song_stays_stopped() {
        let mut d = played_out();
        d.obey(Command::Stop);
        d.obey(Command::Seek(0.0));
        assert!(d.current.is_none());
    }

    // youtube's opus comes in webm, whose clock and landing spots are nothing like an m4a's
    #[test]
    fn a_webm_goes_on_from_where_it_jumped() {
        let song = include_bytes!("testdata/tone.webm");
        let buffer = StreamBuffer::new();
        buffer.set_total(song.len() as u64);
        buffer.push(song);
        buffer.finish(true);
        let mut s = open(buffer, 48_000).unwrap();
        s.next_stereo();
        for at in [6.0, 2.0, 9.0, 0.0] {
            s.seek(at);
            let mut frames = 0;
            while let Some(part) = s.next_stereo() {
                frames += part.len() / 2;
            }
            let left = (12.0 - at) * 48_000.0;
            assert!((frames as f64 - left).abs() < 48_000.0 * 0.08, "from {at} s there were {frames} frames, not {left}");
            // the end of the file leaves the reader spent, the player opens it again
            let again = StreamBuffer::new();
            again.push(song);
            again.finish(true);
            s = open(again, 48_000).unwrap();
        }
    }
}
