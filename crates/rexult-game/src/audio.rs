//! 音樂播放：`ADLIBMUS.DAT` 的曲目經 [`rexult_audio`] 的 OPL 模擬器合成，再由 cpal 送到喇叭。

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rexult_audio::{opl::RATE, sample, sfx, synth, tvfx, voc, xmidi::Xmidi};
use rexult_data::flex::Flex;
use rexult_data::game::GameKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

/// 無鎖音量設定（存入 `f32::to_bits`，音訊執行緒只讀不搶鎖）。
pub struct Volumes {
    music: AtomicU32,
    sfx: AtomicU32,
    voice: AtomicU32,
}

impl Default for Volumes {
    fn default() -> Self {
        Self { music: AtomicU32::new(1.0f32.to_bits()), sfx: AtomicU32::new(1.0f32.to_bits()), voice: AtomicU32::new(1.0f32.to_bits()) }
    }
}

impl Volumes {
    fn get(a: &AtomicU32) -> f32 {
        let v = f32::from_bits(a.load(Ordering::Relaxed));
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            1.0
        }
    }

    fn set(a: &AtomicU32, v: f32) {
        let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 1.0 };
        a.store(v.to_bits(), Ordering::Relaxed);
    }

    pub fn get_music(&self) -> f32 {
        Self::get(&self.music)
    }

    pub fn get_sfx(&self) -> f32 {
        Self::get(&self.sfx)
    }

    pub fn get_voice(&self) -> f32 {
        Self::get(&self.voice)
    }

    pub fn set_all(&self, music: f32, sfx: f32, voice: f32) {
        Self::set(&self.music, music);
        Self::set(&self.sfx, sfx);
        Self::set(&self.voice, voice);
    }
}

/// 測試與重播不開喇叭。
pub static SILENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const SPEECH_GAIN: f32 = 0.6;
/// 貼著聲源時的主音量（和其他音效相同）。
const AMBIENT_GAIN: f32 = 0.6;
/// 音效包錄音的音量。
const SAMPLE_GAIN: f32 = 0.6;

/// 播放中的錄音（語音，或音效包的音效）：取樣與目前位置。
struct Speaking {
    voice: voc::Voice,
    pos: f64,
    gain: f32,
    looping: bool,
}

/// 一個錄音聲道；`None` 是沒在播。
type Channel = Arc<Mutex<Option<Speaking>>>;

impl Speaking {
    /// 把錄音疊到 `out`（`channels` 聲道、每秒 `rate` 格）；回傳 `(還在播, 最後一格的混音量)`。
    fn mix(&mut self, out: &mut [f32], channels: usize, rate: f64, scale: f32) -> (bool, f32) {
        let step = self.voice.rate as f64 / rate;
        let gain = self.gain * scale;
        let mut last = 0.0f32;
        for frame in out.chunks_mut(channels.max(1)) {
            if self.looping && self.pos as usize >= self.voice.samples.len() {
                self.pos %= self.voice.samples.len().max(1) as f64;
            }
            let i = self.pos as usize;
            let Some(&a) = self.voice.samples.get(i) else { return (false, last) };
            let b = self.voice.samples.get(i + 1).copied().unwrap_or(a);
            let v = (a + (b - a) * (self.pos - i as f64) as f32) * gain;
            for s in frame {
                *s = (*s + v).clamp(-1.0, 1.0);
            }
            last = v;
            self.pos += step;
        }
        (true, last)
    }
}

type Timbres = std::collections::HashMap<(u8, u8), synth::Inst>;

fn find_static(game_dir: &Path, name: &str) -> Option<std::path::PathBuf> {
    std::fs::read_dir(game_dir.join("static")).ok()?.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)))
}

/// Exult 的數位音效包。兩種都裝時和 Exult 一樣先用 Roland MT-32 版。編號就是這款遊戲的音效編號。
fn open_pack(game_dir: &Path, kind: GameKind) -> Option<Flex> {
    let names = match kind {
        GameKind::BlackGate => ["sqsfxbg.flx", "jmsfx.flx"],
        GameKind::SerpentIsle => ["sqsfxsi.flx", "jmsisfx.flx"],
    };
    // Exult 的資料夾和遊戲資料夾放在一起，或在使用者自己的資料夾裡。
    let mut dirs: Vec<PathBuf> = vec![game_dir.to_path_buf(), game_dir.join("static"), game_dir.join("data")];
    dirs.extend(game_dir.parent().map(|d| d.join("data")));
    dirs.extend(crate::paths::exult_user_data_dir());
    let path = find_pack(&dirs, &names)?;
    let pack = Flex::open(&path).ok()?;
    eprintln!("使用音效包 {}", path.display());
    Some(pack)
}

/// 照 `names` 的順序在 `dirs` 裡找檔案（不分大小寫）。
fn find_pack(dirs: &[PathBuf], names: &[&str]) -> Option<PathBuf> {
    names.iter().find_map(|name| dirs.iter().find_map(|d| std::fs::read_dir(d).ok()?.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)))))
}

/// 音效資料：黑門每項直接是 TVFX 音色，蛇島每項是一段序列。
enum Effects {
    Timbres(Flex),
    Sequences { flex: Flex, instruments: Timbres, library: Box<Library> },
}

type Library = std::collections::HashMap<(u8, u8), Arc<tvfx::Timbre>>;

impl Effects {
    fn open(game_dir: &Path) -> Option<Self> {
        let flex = Flex::open(find_static(game_dir, "ADLIBSFX.DAT")?).ok()?;
        if !flex.get(0)?.starts_with(b"FORM") {
            return Some(Effects::Timbres(flex));
        }
        let ad = std::fs::read(find_static(game_dir, "XMIDI.AD")?).ok()?;
        Some(Effects::Sequences { flex, instruments: synth::parse_timbres(&ad), library: Box::new(synth::parse_effects(&ad)) })
    }

    /// 在 `player` 上播第 `num` 號；`looping` 的一直響到被停掉。
    fn play(&self, num: usize, player: &mut synth::Player, looping: bool) {
        player.set_hold(looping);
        match self {
            Effects::Timbres(flex) => {
                if let Some(t) = flex.get(num).and_then(tvfx::Timbre::from_effect_file) {
                    player.play_effect(Arc::new(t));
                }
            }
            Effects::Sequences { flex, .. } => {
                // 循環的保留序列原本的迴圈和音長。
                let parse = if looping { Xmidi::parse } else { sfx::parse };
                if let Some(song) = flex.get(num).and_then(parse) {
                    player.play(song, looping);
                }
            }
        }
    }

    fn player(effects: Option<&Self>) -> synth::Player {
        match effects {
            Some(Effects::Sequences { instruments, library, .. }) => {
                let mut p = synth::Player::new(instruments.clone());
                p.set_effect_library(library.as_ref().clone());
                p
            }
            _ => synth::Player::new(Timbres::new()),
        }
    }
}

pub struct Music {
    player: Arc<Mutex<synth::Player>>,
    songs: Option<Flex>,
    /// 遊戲中的音色庫，與結局配樂用的 `XMIDI.AD`（Exult 播 `ENDSCORE.XMI` 時換成它）。
    timbres: Timbres,
    score_timbres: Timbres,
    /// 兩者各自的 TVFX 音色（黑門遊戲中的音色庫沒有）。
    library: Library,
    score_library: Library,
    speech: Option<Flex>,
    effects: Option<Effects>,
    /// 音效用另一顆合成器，不打斷音樂。和 Exult 一樣同時只有一個。
    effect_player: Arc<Mutex<synth::Player>>,
    /// 環境音再用一顆，才不會和其他音效搶。
    ambient_player: Arc<Mutex<synth::Player>>,
    /// 正在播的是出手聲（可以被下一個出手聲蓋掉）。
    swinging: bool,
    voice: Channel,
    /// 有音效包時，它有的音效改播錄音；沒有的照舊合成。
    pack: Option<Flex>,
    effect_sample: Channel,
    ambient_sample: Channel,
    volumes: Arc<Volumes>,
    _stream: Option<cpal::Stream>,
    pub current: Option<usize>,
    /// 目前這首要不要重複（存檔用）。
    pub repeat: bool,
    pub muted: bool,
    pub status: String,
}

impl Music {
    pub fn new(game_dir: &Path, kind: GameKind) -> Self {
        // 黑門用 U7VOICE.FLX 第 1 項的音色庫（Exult 也是），蛇島用 XMIDI.AD。
        let find = |name: &str| find_static(game_dir, name);
        let u7 = find("U7VOICE.FLX").and_then(|p| Flex::open(p).ok()).and_then(|f| f.get(1).map(synth::parse_u7voice)).filter(|t| !t.is_empty());
        let ad = find("XMIDI.AD").and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
        let score_timbres = synth::parse_timbres(&ad);
        let score_library = synth::parse_effects(&ad);
        let library = if u7.is_some() { Library::new() } else { score_library.clone() };
        let timbres = u7.unwrap_or_else(|| score_timbres.clone());
        let player = Arc::new(Mutex::new(synth::Player::new(timbres.clone())));
        let songs = find("ADLIBMUS.DAT").and_then(|p| Flex::open(p).ok());
        let speech = find("U7SPEECH.SPC").or_else(|| find("SISPEECH.SPC")).and_then(|p| Flex::open(p).ok());
        let voice: Channel = Default::default();
        let (effect_sample, ambient_sample): (Channel, Channel) = Default::default();
        let pack = open_pack(game_dir, kind);
        let effects = Effects::open(game_dir);
        let effect_player = Arc::new(Mutex::new(Effects::player(effects.as_ref())));
        let ambient_player = Arc::new(Mutex::new(Effects::player(effects.as_ref())));
        let volumes = Arc::new(Volumes::default());
        let (stream, status) = match Self::open_stream(player.clone(), [effect_player.clone(), ambient_player.clone()], [voice.clone(), effect_sample.clone(), ambient_sample.clone()], volumes.clone())
        {
            Ok(s) => (Some(s), String::new()),
            Err(e) => (None, format!("沒有音訊輸出：{e}")),
        };
        Music {
            player,
            songs,
            timbres,
            score_timbres,
            library,
            score_library,
            speech,
            effects,
            effect_player,
            ambient_player,
            swinging: false,
            voice,
            pack,
            effect_sample,
            ambient_sample,
            volumes,
            _stream: stream,
            current: None,
            repeat: false,
            muted: false,
            status,
        }
    }

    pub fn set_volumes(&self, music: f32, sfx: f32, voice: f32) {
        self.volumes.set_all(music, sfx, voice);
    }

    pub fn volumes(&self) -> (f32, f32, f32) {
        (self.volumes.get_music(), self.volumes.get_sfx(), self.volumes.get_voice())
    }

    fn open_stream(player: Arc<Mutex<synth::Player>>, effects: [Arc<Mutex<synth::Player>>; 2], recorded: [Channel; 3], volumes: Arc<Volumes>) -> Result<cpal::Stream, String> {
        if SILENT.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("靜音模式".into());
        }
        let host = cpal::default_host();
        let dev = host.default_output_device().ok_or("找不到輸出裝置")?;
        let cfg = dev.default_output_config().map_err(|e| e.to_string())?;
        let channels = cfg.channels() as usize;
        let rate = cfg.sample_rate().0 as f64;
        if channels == 0 || rate <= 0.0 {
            return Err("輸出裝置回報無效的聲道數或取樣率".into());
        }
        let step = RATE as f64 / rate;
        let (mut pos, mut last, mut cur) = (1.0f64, 0f32, 0f32);
        let mut pending: std::collections::VecDeque<f32> = std::collections::VecDeque::new();
        let mut chunk: Vec<i16> = vec![0; 512];
        let mut over: Vec<i16> = vec![0; 512];
        let mut effect_tails: Vec<i16> = vec![0; effects.len()];
        let mut recorded_tails: Vec<f32> = vec![0.0; recorded.len()];
        let err = |e| eprintln!("音訊錯誤：{e}");
        let mut fill = move |out: &mut [f32]| {
            let frames = out.len() / channels;
            for f in 0..frames {
                while pos >= 1.0 {
                    if pending.is_empty() {
                        let music_vol = volumes.get_music();
                        let sfx_vol = volumes.get_sfx();
                        if let Ok(mut p) = player.try_lock() {
                            p.render(&mut chunk);
                            for s in &mut chunk {
                                *s = (*s as f32 * music_vol) as i16;
                            }
                        } else {
                            // 搶不到鎖時從上一段尾端（已乘音樂音量）線性淡出到 0，避免重複縮放或爆音。
                            let start = chunk.last().copied().unwrap_or(0) as f32;
                            let n = chunk.len().max(1) as f32;
                            for (i, s) in chunk.iter_mut().enumerate() {
                                *s = (start * (1.0 - (i + 1) as f32 / n)) as i16;
                            }
                        }
                        for (effect, tail) in effects.iter().zip(&mut effect_tails) {
                            if let Ok(mut p) = effect.try_lock() {
                                p.render(&mut over);
                                for (s, o) in chunk.iter_mut().zip(&mut over) {
                                    *o = (*o as f32 * sfx_vol) as i16;
                                    *s = s.saturating_add(*o);
                                }
                                *tail = over.last().copied().unwrap_or(0);
                            } else if *tail != 0 {
                                // 搶不到鎖時從上一段尾端線性淡出到 0，避免音效硬切爆音。
                                let start = *tail as f32;
                                let n = over.len().max(1) as f32;
                                for (i, s) in chunk.iter_mut().enumerate() {
                                    *s = s.saturating_add((start * (1.0 - (i + 1) as f32 / n)) as i16);
                                }
                                *tail = 0;
                            }
                        }
                        pending.extend(chunk.iter().map(|&s| s as f32 / 32768.0));
                    }
                    last = cur;
                    cur = pending.pop_front().unwrap_or(0.0);
                    pos -= 1.0;
                }
                let v = last + (cur - last) * pos as f32;
                pos += step;
                for c in 0..channels {
                    out[f * channels + c] = v;
                }
            }
            for (idx, (channel, tail)) in recorded.iter().zip(&mut recorded_tails).enumerate() {
                let scale = if idx == 0 { volumes.get_voice() } else { volumes.get_sfx() };
                if let Ok(mut playing) = channel.try_lock() {
                    if let Some(s) = playing.as_mut() {
                        let (keep, last) = s.mix(out, channels, rate, scale);
                        *tail = last;
                        if !keep {
                            *playing = None;
                            *tail = 0.0;
                        }
                    } else {
                        *tail = 0.0;
                    }
                } else if *tail != 0.0 {
                    // 搶不到鎖時從上一段尾端線性淡出到 0，避免語音或錄音音效硬切爆音。
                    let start = *tail;
                    let n = frames.max(1) as f32;
                    for (f, frame) in out.chunks_mut(channels.max(1)).enumerate() {
                        let v = start * (1.0 - (f + 1) as f32 / n);
                        for s in frame {
                            *s = (*s + v).clamp(-1.0, 1.0);
                        }
                    }
                    *tail = 0.0;
                }
            }
        };
        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => {
                // 除錯：REXULT_AUDIO_DUMP=檔名 會把交給喇叭的原始資料與每次回呼的時間記下來。
                let mut dump = std::env::var("REXULT_AUDIO_DUMP").ok().and_then(|p| std::fs::File::create(p).ok()).map(std::io::BufWriter::new);
                let mut log = std::env::var("REXULT_AUDIO_DUMP").ok().and_then(|p| std::fs::File::create(format!("{p}.log")).ok()).map(std::io::BufWriter::new);
                let t0 = std::time::Instant::now();
                dev.build_output_stream(
                    &cfg.config(),
                    move |d: &mut [f32], _| {
                        fill(d);
                        use std::io::Write;
                        if let Some(f) = dump.as_mut() {
                            for x in d.iter() {
                                let _ = f.write_all(&x.to_le_bytes());
                            }
                        }
                        if let Some(l) = log.as_mut() {
                            let _ = writeln!(l, "{:.4} {}", t0.elapsed().as_secs_f64(), d.len());
                        }
                    },
                    err,
                    None,
                )
            }
            cpal::SampleFormat::I16 => {
                let mut tmp: Vec<f32> = Vec::new();
                dev.build_output_stream(
                    &cfg.config(),
                    move |d: &mut [i16], _| {
                        tmp.resize(d.len(), 0.0);
                        fill(&mut tmp);
                        for (o, s) in d.iter_mut().zip(&tmp) {
                            *o = (s * 32767.0) as i16;
                        }
                    },
                    err,
                    None,
                )
            }
            f => return Err(format!("不支援的取樣格式 {f:?}")),
        }
        .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(stream)
    }

    /// 出手聲：打鬥時很密，不蓋掉劇情、爆炸等其他音效。
    pub fn swing(&mut self, num: i64) {
        let busy = self.effect_player.lock().is_ok_and(|p| p.busy()) || self.effect_sample.lock().is_ok_and(|s| s.is_some());
        if !self.swinging && busy {
            return;
        }
        self.sfx(num);
        self.swinging = true;
    }

    /// 播第 `num` 號音效（目前這款遊戲的編號），蓋掉正在播的。
    pub fn sfx(&mut self, num: i64) {
        if self.muted {
            return;
        }
        let Ok(num) = usize::try_from(num) else { return };
        self.swinging = false;
        self.effect(num, false, &self.effect_player, &self.effect_sample, SAMPLE_GAIN);
    }

    /// 在指定的聲道播第 `num` 號：音效包有就播錄音，否則合成。兩邊同時只留一個。
    fn effect(&self, num: usize, looping: bool, player: &Mutex<synth::Player>, channel: &Channel, gain: f32) {
        let recorded = self.pack.as_ref().and_then(|p| p.get(num)).and_then(sample::parse);
        if let Ok(mut p) = player.lock() {
            p.stop();
            if recorded.is_none() {
                if let Some(e) = &self.effects {
                    e.play(num, &mut p, looping);
                }
            }
        }
        if let Ok(mut c) = channel.lock() {
            *c = recorded.map(|voice| Speaking { voice, pos: 0.0, gain, looping });
        }
    }

    /// 調整環境音的音量（0–1）；回傳現在是不是還在播。
    pub fn ambient_busy(&mut self, volume: f32) -> bool {
        let synthesized = self.ambient_player.lock().is_ok_and(|mut p| {
            p.gain = AMBIENT_GAIN * volume;
            p.busy()
        });
        let recorded = self.ambient_sample.lock().is_ok_and(|mut c| c.as_mut().map(|s| s.gain = SAMPLE_GAIN * volume).is_some());
        synthesized || recorded
    }

    /// 播一個環境音；`looping` 的一直響到 [`Self::hush_ambient`]。
    pub fn ambient(&mut self, num: i64, looping: bool) {
        if self.muted {
            return;
        }
        let Ok(num) = usize::try_from(num) else { return };
        self.effect(num, looping, &self.ambient_player, &self.ambient_sample, SAMPLE_GAIN);
    }

    /// 附近沒有聲源了。
    pub fn hush_ambient(&mut self) {
        if let Ok(mut p) = self.ambient_player.lock() {
            if p.busy() {
                p.stop();
            }
        }
        if let Ok(mut c) = self.ambient_sample.lock() {
            *c = None;
        }
    }

    /// 念出第 `num` 段語音（會蓋掉正在念的）；沒有這一段或靜音時不出聲。
    pub fn speak(&mut self, num: usize) {
        if let Some(data) = self.speech.as_ref().and_then(|s| s.get(num)).map(<[u8]>::to_vec) {
            self.speak_voc(&data);
        }
    }

    /// 念出一段 VOC（會蓋掉正在念的）。
    pub fn speak_voc(&mut self, data: &[u8]) {
        if self.muted {
            return;
        }
        let Some(voice) = voc::parse(data) else { return };
        if let Ok(mut v) = self.voice.lock() {
            *v = Some(Speaking { voice, pos: 0.0, gain: SPEECH_GAIN, looping: false });
        }
    }

    /// 停掉正在念的語音。
    pub fn hush(&mut self) {
        if let Ok(mut v) = self.voice.lock() {
            *v = None;
        }
    }

    /// 播放多曲 XMIDI 檔裡的第 `n` 首（不循環）。
    pub fn play_score(&mut self, data: &[u8], n: usize) {
        if self.muted {
            return;
        }
        let Some(song) = Xmidi::parse_nth(data, n) else { return };
        if let Ok(mut p) = self.player.lock() {
            p.set_timbres(self.score_timbres.clone());
            p.set_effect_library(self.score_library.clone());
            p.play(song, false);
        }
        self.current = None;
    }

    /// 循環播放一首單獨的 XMIDI（開場選單的配樂）。
    pub fn play_theme(&mut self, data: &[u8]) {
        self.stop();
        if self.muted {
            return;
        }
        let Some(song) = Xmidi::parse_nth(data, 0) else { return };
        if let Ok(mut p) = self.player.lock() {
            p.set_timbres(self.score_timbres.clone());
            p.set_effect_library(self.score_library.clone());
            p.play(song, true);
        }
    }

    /// 播放曲號 `track`（`ADLIBMUS.DAT` 的項目編號）；255 或不存在 = 停止。
    pub fn play(&mut self, track: i64, repeat: bool) {
        self.repeat = repeat;
        if !(0..255).contains(&track) {
            self.stop();
            return;
        }
        if self.muted {
            self.current = Some(track as usize);
            return;
        }
        let t = track as usize;
        if self.current == Some(t) && self.player.lock().is_ok_and(|p| p.playing) {
            return;
        }
        let Some(song) = self.songs.as_ref().and_then(|s| s.get(t)).and_then(Xmidi::parse) else {
            self.status = format!("沒有曲目 {t}");
            return;
        };
        if let Ok(mut p) = self.player.lock() {
            p.set_timbres(self.timbres.clone());
            p.set_effect_library(self.library.clone());
            p.play(song, repeat);
        }
        self.current = Some(t);
    }

    /// 曲子還在放（靜音時不算；放完了、或根本沒放都是 false）。回呼搶不到鎖時當作還在放，下一輪再看。
    pub fn is_playing(&self) -> bool {
        !self.muted && self.player.try_lock().map_or(true, |p| p.playing)
    }

    /// 目前曲號的下一首／上一首（只在有內容的項目間移動）。
    pub fn step(&mut self, dir: i64) {
        let Some(n) = self.songs.as_ref().map(|s| s.len()) else { return };
        let mut t = self.current.unwrap_or(if dir > 0 { 16 } else { n }) as i64;
        for _ in 0..n {
            t = (t + dir).rem_euclid(n as i64);
            if self.songs.as_ref().and_then(|s| s.get(t as usize)).is_some_and(|d| d.starts_with(b"MThd") || d.len() > 100) {
                self.play(t, true);
                return;
            }
        }
    }

    pub fn stop(&mut self) {
        if let Ok(mut p) = self.player.lock() {
            p.stop();
        }
        self.current = None;
    }

    pub fn set_muted(&mut self, m: bool) {
        if m {
            if let Ok(mut v) = self.voice.lock() {
                *v = None;
            }
            if let Ok(mut p) = self.effect_player.lock() {
                p.stop();
            }
            if let Ok(mut c) = self.effect_sample.lock() {
                *c = None;
            }
            self.hush_ambient();
        }
        self.muted = m;
        if m {
            let cur = self.current;
            self.stop();
            self.current = cur;
        } else if let Some(t) = self.current {
            self.play(t as i64, self.repeat);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn packs_are_found_by_preference_in_any_folder() {
        let root = std::env::temp_dir().join(format!("rexult-pack-{}", std::process::id()));
        let (game, data) = (root.join("game"), root.join("data"));
        assert!(std::fs::create_dir_all(&game).is_ok() && std::fs::create_dir_all(&data).is_ok());
        let names = ["sqsfxbg.flx", "jmsfx.flx"];
        let dirs = [game.clone(), data.clone()];
        assert_eq!(super::find_pack(&dirs, &names), None);
        // 後面的資料夾裡有偏好的那一種，要贏過前面資料夾的另一種。
        assert!(std::fs::write(game.join("jmsfx.flx"), b"").is_ok());
        assert!(std::fs::write(data.join("SQSFXBG.FLX"), b"").is_ok());
        assert_eq!(super::find_pack(&dirs, &names), Some(data.join("SQSFXBG.FLX")));
        std::fs::remove_dir_all(&root).ok();
    }

    use super::{voc, Speaking, SPEECH_GAIN};

    #[test]
    fn volumes_clamp_and_ignore_nan() {
        let v = super::Volumes::default();
        assert_eq!((v.get_music(), v.get_sfx(), v.get_voice()), (1.0, 1.0, 1.0));
        v.set_all(0.4, 2.5, f32::NAN);
        assert!((v.get_music() - 0.4).abs() < 1e-6);
        assert_eq!(v.get_sfx(), 1.0);
        assert_eq!(v.get_voice(), 1.0);
        v.set_all(-0.5, 0.0, 0.25);
        assert_eq!(v.get_music(), 0.0);
        assert_eq!(v.get_sfx(), 0.0);
        assert!((v.get_voice() - 0.25).abs() < 1e-6);
    }

    #[test]
    fn speech_is_resampled_over_the_music_and_ends() {
        let mut s = Speaking { voice: voc::Voice { samples: vec![0.0, 0.5], rate: 1 }, pos: 0.0, gain: SPEECH_GAIN, looping: false };
        let mut out = [0.1f32; 4];
        // 輸出速率是語音的兩倍、雙聲道。
        let (keep, last) = s.mix(&mut out, 2, 2.0, 1.0);
        assert!(keep);
        assert!((last - 0.25 * SPEECH_GAIN).abs() < 1e-6);
        let mid = 0.1 + 0.25 * SPEECH_GAIN;
        assert_eq!(out, [0.1, 0.1, mid, mid]);
        let mut rest = [0.0f32; 8];
        let (keep, _) = s.mix(&mut rest, 2, 2.0, 1.0);
        assert!(!keep);
        assert_eq!(rest[4..], [0.0; 4]);
        // 循環的繞回開頭，一直響。
        (s.pos, s.looping) = (0.0, true);
        assert!(s.mix(&mut [0.0; 32], 2, 2.0, 1.0).0);
    }
}
