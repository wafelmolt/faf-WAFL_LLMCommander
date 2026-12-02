//! Synthèse vocale des messages des IA alliées, en local et sans coût par message.
//!
//! Moteur : Piper (programme séparé, voix neuronales hors ligne, Linux et Windows), appelé avec
//! `--output_raw`. Le pont choisit la voix d'après le personnage que M28 a donné à l'IA
//! (`M28ChatPers`, 14 personnages du jeu), avec des réglages fixes par personnage (voir
//! `voix-personnalites.md`), surchargeables dans `~/.config/wafl-llm/voix.toml`.
//! Hauteur : la voix est générée plus lente puis jouée plus vite (ou l'inverse), sans autre outil.
//! Lecture : `pw-play`, `paplay` ou `aplay` sous Linux, `PlaySound` (winmm) sous Windows.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::thread;

/// Réglages d'une voix.
#[derive(Clone, Debug, PartialEq)]
pub struct Voice {
    /// Modèle Piper, sans extension (ex. `fr_FR-siwis-medium`), cherché dans le dossier des voix.
    pub model: String,
    /// Locuteur, pour un modèle qui en a plusieurs.
    pub speaker: Option<u32>,
    /// Vitesse de parole : 1,0 = normale, < 1 = plus lent.
    pub speed: f32,
    /// Hauteur en demi-tons (+ = plus aigu).
    pub pitch: f32,
    /// Ton très plat (QAI) : expressivité de Piper au minimum.
    pub monotone: bool,
    /// Légère réverbération (Seraphim).
    pub reverb: bool,
}

const SIWIS: &str = "fr_FR-siwis-medium";
const TOM: &str = "fr_FR-tom-medium";
const GILLES: &str = "fr_FR-gilles-low";
const UPMC: &str = "fr_FR-upmc-medium";
/// locuteurs du modèle upmc
const JESSICA: u32 = 0;
const PIERRE: u32 = 1;

fn v(model: &str, speaker: Option<u32>, speed: f32, pitch: f32) -> Voice {
    Voice {
        model: model.into(),
        speaker,
        speed,
        pitch,
        monotone: false,
        reverb: false,
    }
}

/// Personnages de M28 (numéros de `M28Chat.lua`) : nom et voix fixe.
pub fn character(pers: i64) -> Option<(&'static str, Voice)> {
    let (name, voice) = match pers {
        1 => ("Fletcher", v(TOM, None, 1.10, 0.0)),
        2 => ("Hall", v(GILLES, None, 0.95, -2.0)),
        3 => ("Celene", v(SIWIS, None, 1.05, 1.0)),
        4 => ("Rhiza", v(UPMC, Some(JESSICA), 1.05, 0.0)),
        5 => ("Vendetta", v(SIWIS, None, 0.95, -1.0)),
        6 => ("Amalia", v(UPMC, Some(JESSICA), 1.0, 0.0)),
        7 => ("Kael", v(SIWIS, None, 0.92, -1.0)),
        8 => ("Gari", v(UPMC, Some(JESSICA), 1.0, -1.0)),
        9 => ("Dostya", v(UPMC, Some(JESSICA), 0.95, 0.0)),
        10 => ("Hex5", v(TOM, None, 1.15, 2.0)),
        11 => ("Brackman", v(GILLES, None, 0.90, -3.0)),
        12 => (
            "QAI",
            Voice {
                monotone: true,
                ..v(UPMC, Some(PIERRE), 0.95, -1.0)
            },
        ),
        13 => (
            "ThelUuthow",
            Voice {
                reverb: true,
                ..v(GILLES, None, 0.88, -4.0)
            },
        ),
        14 => (
            "OumEoshi",
            Voice {
                reverb: true,
                ..v(UPMC, Some(PIERRE), 0.90, -3.0)
            },
        ),
        _ => return None,
    };
    Some((name, voice))
}

/// Numéro de personnage d'après son nom (insensible à la casse, tirets ignorés).
pub fn character_by_name(name: &str) -> Option<i64> {
    let n = name.to_lowercase().replace(['-', ' '], "");
    (1..=14).find(|p| character(*p).is_some_and(|(c, _)| c.to_lowercase() == n))
}

/// Voix d'une IA sans personnage M28 : tirée de son nom, stable d'une partie à l'autre.
pub fn voice_for_name(nick: &str) -> Voice {
    let pool = [
        v(SIWIS, None, 1.0, 0.0),
        v(TOM, None, 1.0, 0.0),
        v(GILLES, None, 1.0, 0.0),
        v(UPMC, Some(JESSICA), 1.0, 0.0),
        v(UPMC, Some(PIERRE), 1.0, 0.0),
    ];
    // FNV-1a : stable entre versions du pont (pas de hachage aléatoire)
    let mut h: u32 = 0x811c9dc5;
    for b in nick.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x01000193);
    }
    pool[(h as usize) % pool.len()].clone()
}

/// Surcharges de `voix.toml` : une section par personnage ou par pseudo d'IA.
///
/// ```toml
/// [QAI]
/// vitesse = 0.9
/// [Rokion Era]
/// modele = "fr_FR-tom-medium"
/// hauteur = -2
/// ```
pub fn parse_overrides(text: &str) -> HashMap<String, Vec<(String, String)>> {
    let mut out: HashMap<String, Vec<(String, String)>> = HashMap::new();
    let mut section = None;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(s) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = Some(s.trim().trim_matches('"').to_lowercase());
            continue;
        }
        if let (Some(sec), Some((k, val))) = (&section, line.split_once('=')) {
            out.entry(sec.clone()).or_default().push((
                k.trim().to_lowercase(),
                val.trim().trim_matches('"').to_string(),
            ));
        }
    }
    out
}

fn apply(voice: &mut Voice, keys: &[(String, String)]) {
    for (k, val) in keys {
        match k.as_str() {
            "modele" | "modèle" => voice.model = val.clone(),
            "locuteur" => voice.speaker = val.parse().ok(),
            "vitesse" => voice.speed = val.parse().unwrap_or(voice.speed),
            "hauteur" => voice.pitch = val.parse().unwrap_or(voice.pitch),
            "monotone" => voice.monotone = val == "true" || val == "oui",
            "reverb" | "réverbération" => voice.reverb = val == "true" || val == "oui",
            _ => {}
        }
    }
}

pub struct Config {
    /// Exécutable Piper.
    pub piper: PathBuf,
    /// Dossier des modèles de voix (`<modèle>.onnx` et `<modèle>.onnx.json`).
    pub voices: PathBuf,
    /// Fichier de surcharges.
    pub overrides: PathBuf,
}

pub struct Tts {
    tx: SyncSender<(Voice, String)>,
    overrides: HashMap<String, Vec<(String, String)>>,
}

impl Tts {
    /// Démarre le fil de lecture : les messages sont dits un par un, dans l'ordre ; au-delà de
    /// 3 en attente, les nouveaux sont abandonnés (mieux vaut sauter un message que parler en retard).
    pub fn start(cfg: Config) -> Tts {
        let overrides = std::fs::read_to_string(&cfg.overrides)
            .map(|t| parse_overrides(&t))
            .unwrap_or_default();
        let (tx, rx) = sync_channel::<(Voice, String)>(3);
        thread::spawn(move || {
            for (voice, text) in rx {
                if let Err(e) = speak(&cfg, &voice, &text) {
                    eprintln!("[voix] ⚠ {e}");
                }
            }
        });
        Tts { tx, overrides }
    }

    /// Voix d'une IA : son personnage M28 s'il en a un, sinon tirée de son pseudo ; puis surcharges.
    pub fn voice(&self, pers: Option<i64>, nick: &str) -> Voice {
        let ch = pers.and_then(character);
        let mut voice = ch
            .as_ref()
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| voice_for_name(nick));
        if let Some((name, _)) = ch {
            if let Some(k) = self.overrides.get(&name.to_lowercase()) {
                apply(&mut voice, k);
            }
        }
        // section au pseudo : « [Rokion Era] » vaut pour « Rokion Era (AI: Gong Adaptive) »
        let lower = nick.to_lowercase();
        if let Some((_, k)) = self
            .overrides
            .iter()
            .find(|(s, _)| !s.is_empty() && lower.starts_with(s.as_str()))
        {
            apply(&mut voice, k);
        }
        voice
    }

    pub fn say(&self, voice: Voice, text: &str) {
        match self.tx.try_send((voice, text.to_string())) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                println!("[voix] (trop de messages en attente : « {text} » n'est pas lu)")
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
    }
}

/// Texte lisible à voix haute : sans balises, crochets ni « # » de chiffres masqués.
pub fn speakable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0;
    for c in text.chars() {
        match c {
            '[' => depth += 1,
            ']' => depth = (depth - 1).max(0),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn sample_rate(model_json: &Path) -> Result<u32, String> {
    let t = std::fs::read_to_string(model_json)
        .map_err(|e| format!("{} illisible : {e}", model_json.display()))?;
    let v: serde_json::Value =
        serde_json::from_str(&t).map_err(|e| format!("{} : {e}", model_json.display()))?;
    v["audio"]["sample_rate"]
        .as_u64()
        .map(|r| r as u32)
        .ok_or_else(|| "sample_rate absent du modèle".into())
}

/// Facteur de hauteur : la voix est jouée `factor` fois plus vite qu'elle n'a été générée.
fn pitch_factor(semitones: f32) -> f32 {
    2f32.powf(semitones / 12.0)
}

/// Génère la phrase avec Piper : échantillons 16 bits mono et fréquence de lecture.
pub fn synth(cfg: &Config, voice: &Voice, text: &str) -> Result<(Vec<i16>, u32), String> {
    let model = cfg.voices.join(format!("{}.onnx", voice.model));
    if !model.exists() {
        return Err(format!(
            "voix introuvable : {} (voir tools/install-voix.sh)",
            model.display()
        ));
    }
    let rate = sample_rate(&cfg.voices.join(format!("{}.onnx.json", voice.model)))?;
    let factor = pitch_factor(voice.pitch);
    // générée plus lente d'autant qu'elle sera accélérée : seule la hauteur change à l'écoute
    let length_scale = factor / voice.speed.max(0.3);
    let (noise, noise_w) = if voice.monotone {
        (0.15, 0.1)
    } else {
        (0.667, 0.8)
    };
    let mut cmd = Command::new(&cfg.piper);
    cmd.arg("--model")
        .arg(&model)
        .arg("--output_raw")
        .args(["--length_scale", &format!("{length_scale:.3}")])
        .args(["--noise_scale", &format!("{noise}")])
        .args(["--noise_w", &format!("{noise_w}")])
        .args(["--quiet"]);
    if let Some(s) = voice.speaker {
        cmd.args(["--speaker", &s.to_string()]);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Piper introuvable ({}) : {e}", cfg.piper.display()))?;
    child.stdin.take().map(|mut s| writeln!(s, "{text}"));
    let out = child
        .wait_with_output()
        .map_err(|e| format!("Piper : {e}"))?;
    if !out.status.success() || out.stdout.len() < 2 {
        return Err(format!("Piper a échoué ({})", out.status));
    }
    let mut samples: Vec<i16> = out
        .stdout
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect();
    let play_rate = (rate as f32 * factor).round() as u32;
    if voice.reverb {
        reverb(&mut samples, play_rate);
    }
    Ok((samples, play_rate))
}

/// Réverbération légère : trois échos décroissants (pièce moyenne), sans saturer.
pub fn reverb(samples: &mut Vec<i16>, rate: u32) {
    let taps = [(0.043, 0.35f32), (0.071, 0.25), (0.113, 0.15)];
    let tail = (rate as f32 * 0.25) as usize;
    let dry: Vec<f32> = samples.iter().map(|s| *s as f32).collect();
    let mut wet = vec![0f32; dry.len() + tail];
    for (i, x) in dry.iter().enumerate() {
        wet[i] += x * 0.8;
        for (delay, gain) in taps {
            let j = i + (delay * rate as f32) as usize;
            if j < wet.len() {
                wet[j] += x * gain;
            }
        }
    }
    *samples = wet
        .into_iter()
        .map(|x| x.clamp(i16::MIN as f32, i16::MAX as f32) as i16)
        .collect();
}

/// Fichier WAV 16 bits mono.
pub fn wav(samples: &[i16], rate: u32) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        b.extend_from_slice(&s.to_le_bytes());
    }
    b
}

pub fn speak(cfg: &Config, voice: &Voice, text: &str) -> Result<(), String> {
    let text = speakable(text);
    if text.is_empty() {
        return Ok(());
    }
    let (samples, rate) = synth(cfg, voice, &text)?;
    let path = std::env::temp_dir().join(format!("wafl-llm-voix-{}.wav", std::process::id()));
    std::fs::write(&path, wav(&samples, rate)).map_err(|e| format!("{} : {e}", path.display()))?;
    let r = play(&path);
    let _ = std::fs::remove_file(&path);
    r
}

#[cfg(windows)]
fn play(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "winmm")]
    extern "system" {
        fn PlaySoundW(sound: *const u16, module: *mut std::ffi::c_void, flags: u32) -> i32;
    }
    const SND_SYNC: u32 = 0x0000;
    const SND_FILENAME: u32 = 0x0002_0000;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY : chaîne UTF-16 terminée par 0, valide pendant tout l'appel (synchrone).
    let ok = unsafe { PlaySoundW(wide.as_ptr(), std::ptr::null_mut(), SND_SYNC | SND_FILENAME) };
    if ok != 0 {
        Ok(())
    } else {
        Err("PlaySound a échoué".into())
    }
}

#[cfg(not(windows))]
fn play(path: &Path) -> Result<(), String> {
    for player in ["pw-play", "paplay", "aplay"] {
        match Command::new(player)
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
        {
            Ok(s) if s.success() => return Ok(()),
            Ok(_) => continue,
            Err(_) => continue,
        }
    }
    Err("aucun lecteur audio trouvé (pw-play, paplay ou aplay)".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters() {
        assert_eq!(character(1).unwrap().0, "Fletcher");
        assert!(character(12).unwrap().1.monotone);
        assert!(
            !character(12).unwrap().1.reverb,
            "QAI : voix plate, sans effet"
        );
        assert!(character(13).unwrap().1.reverb);
        assert!(character(15).is_none());
        assert_eq!(character_by_name("thel-uuthow"), Some(13));
        assert_eq!(character_by_name("QAI"), Some(12));
        assert_eq!(voice_for_name("Rokion Era"), voice_for_name("Rokion Era"));
    }

    #[test]
    fn overrides() {
        let o = parse_overrides("# test\n[QAI]\nvitesse = 0.8\n[\"Rokion Era\"]\nmodele = \"fr_FR-tom-medium\"\nhauteur = -2\n");
        let tts = Tts {
            tx: sync_channel(1).0,
            overrides: o,
        };
        assert_eq!(tts.voice(Some(12), "Bob (AI: M28)").speed, 0.8);
        let v = tts.voice(None, "Rokion Era (AI: Gong Adaptive)");
        assert_eq!((v.model.as_str(), v.pitch), ("fr_FR-tom-medium", -2.0));
    }

    #[test]
    fn audio() {
        assert_eq!(
            speakable("Je tiens [[defendre SO]] la zone  S."),
            "Je tiens la zone S."
        );
        assert!((pitch_factor(12.0) - 2.0).abs() < 1e-4);
        let w = wav(&[0, 1000, -1000], 22050);
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(w.len(), 44 + 6);
        let mut s = vec![30000i16; 100];
        reverb(&mut s, 1000);
        assert!(s.len() > 100 && s.iter().all(|x| *x <= i16::MAX));
    }
}
