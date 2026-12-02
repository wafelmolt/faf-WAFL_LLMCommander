//! Suivi du log de la partie : repère le log le plus récent (`game_*.log`),
//! lit les nouvelles lignes au fur et à mesure et extrait les lignes
//! `WAFLLLM {json}` écrites par le mod.

use serde_json::Value;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

pub enum LogEvent {
    /// Nouvelle partie détectée (nouveau fichier de log).
    NewGame(PathBuf),
    /// Une ligne `WAFLLLM {...}` du mod, avec l'instant où on l'a lue.
    Line(Value, Instant),
}

/// Lecture toutes les 100 ms : une simple consultation de la taille du fichier,
/// coût négligeable, et identique sous Linux et Windows.
const POLL: Duration = Duration::from_millis(100);
const RESCAN: Duration = Duration::from_secs(2);
const TAG: &str = "WAFLLLM ";

fn newest_log(dir: &Path) -> Option<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !(name.starts_with("game_") && name.ends_with(".log")) {
            continue;
        }
        let modified = entry.metadata().and_then(|m| m.modified()).ok()?;
        if best.as_ref().map_or(true, |(t, _)| modified > *t) {
            best = Some((modified, entry.path()));
        }
    }
    best.map(|(_, p)| p)
}

pub fn spawn(dir: PathBuf, from_start: bool, tx: Sender<LogEvent>) {
    thread::spawn(move || {
        let mut current: Option<PathBuf> = None;
        let mut file: Option<File> = None;
        let mut pos: u64 = 0;
        let mut partial: Vec<u8> = Vec::new();
        let mut last_scan = Instant::now() - RESCAN;
        let mut first = true;
        loop {
            if last_scan.elapsed() >= RESCAN {
                last_scan = Instant::now();
                if let Some(newest) = newest_log(&dir) {
                    if current.as_ref() != Some(&newest) {
                        match File::open(&newest) {
                            Ok(f) => {
                                // Au démarrage du pont, on saute le contenu déjà écrit
                                // (sauf --from-start) ; une nouvelle partie se lit en entier.
                                pos = if first && !from_start {
                                    f.metadata().map(|m| m.len()).unwrap_or(0)
                                } else {
                                    0
                                };
                                partial.clear();
                                file = Some(f);
                                current = Some(newest.clone());
                                let _ = tx.send(LogEvent::NewGame(newest));
                            }
                            Err(e) => {
                                eprintln!("[pont] impossible d'ouvrir {}: {e}", newest.display())
                            }
                        }
                    }
                }
                first = false;
            }
            if let Some(f) = file.as_mut() {
                let len = f.metadata().map(|m| m.len()).unwrap_or(pos);
                if len < pos {
                    // Fichier réécrit (le client FAF peut recopier le log en fin de partie) :
                    // on ne relit surtout pas les anciens événements, qui relanceraient des
                    // appels au LLM et des leviers. On repart de la fin.
                    eprintln!(
                        "[pont] le log de la partie a été réécrit : anciens événements ignorés"
                    );
                    pos = len;
                    partial.clear();
                }
                if len > pos && f.seek(SeekFrom::Start(pos)).is_ok() {
                    let mut buf = Vec::with_capacity((len - pos) as usize);
                    if let Ok(n) = f.by_ref().take(len - pos).read_to_end(&mut buf) {
                        pos += n as u64;
                        partial.extend_from_slice(&buf);
                        let now = Instant::now();
                        while let Some(i) = partial.iter().position(|&b| b == b'\n') {
                            let line: Vec<u8> = partial.drain(..=i).collect();
                            let line = String::from_utf8_lossy(&line);
                            if let Some(at) = line.find(TAG) {
                                let json = line[at + TAG.len()..].trim();
                                match serde_json::from_str::<Value>(json) {
                                    Ok(v) => {
                                        let _ = tx.send(LogEvent::Line(v, now));
                                    }
                                    Err(e) => eprintln!("[pont] ligne illisible ({e}) : {json}"),
                                }
                            }
                        }
                    }
                }
            }
            thread::sleep(POLL);
        }
    });
}
