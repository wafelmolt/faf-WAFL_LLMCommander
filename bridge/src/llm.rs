//! Appel à l'API Claude en streaming (SSE), en HTTP direct : il n'existe pas de
//! SDK Anthropic officiel en Rust. Le texte est découpé en phrases au fil de
//! l'eau pour que l'IA commence à parler dans le chat sans attendre la fin.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::time::Instant;

pub const API_URL: &str = "https://api.anthropic.com/v1/messages";
pub const API_VERSION: &str = "2026-10-21";

/// Partie fixe du prompt : identique à chaque appel (prête pour le cache de prompt).
pub const SYSTEM_PROMPT: &str = "Tu joues une IA alliée dans une partie de Supreme Commander: Forged Alliance \
(FAF), en coopération avec des joueurs humains. Tu réponds dans le chat de la partie.\n\
Règles :\n\
- Réponds en français, comme un coéquipier : 1 à 3 phrases courtes, sans markdown ni listes.\n\
- Appuie-toi uniquement sur l'état de la partie fourni (économie, nombre d'unités par type). \
N'invente ni position, ni unité, ni information que l'état ne contient pas.\n\
- Dans cette version, tu ne commandes pas encore tes unités : si on te demande une action, \
dis franchement que tu ne peux pas encore l'exécuter, puis donne ton avis tactique.\n\
- Revenu de masse/énergie en unités par seconde. 'terre', 'air', 'mer' = unités mobiles \
de combat, 'ing' = ingénieurs, 'bât' = bâtiments, 'exp' = expérimentales.";

pub struct Request {
    pub api_key: String,
    pub model: String,
    pub effort: String,
    pub user_content: String,
}

pub enum Chunk {
    /// Une phrase complète prête à être dite.
    Sentence(String),
    /// Fin : temps jusqu'au premier texte, temps total, raison d'arrêt.
    Done { first_ms: Option<u128>, total_ms: u128, stop: String },
    Error(String),
}

/// Coupe le tampon après une fin de phrase, si la phrase est assez longue
/// pour valoir un message de chat (évite les « Ok. » isolés).
fn take_sentence(buf: &mut String, min_len: usize) -> Option<String> {
    let mut cut = None;
    for (i, c) in buf.char_indices() {
        if matches!(c, '.' | '!' | '?' | '\n' | '…') {
            let end = i + c.len_utf8();
            if buf[..end].trim().chars().count() >= min_len {
                // ne pas couper « 3.5 » : la fin de phrase doit être suivie d'un blanc
                let next = buf[end..].chars().next();
                if c == '\n' || next.map_or(false, |n| n.is_whitespace()) {
                    cut = Some(end);
                    break;
                }
            }
        }
    }
    let end = cut?;
    let s: String = buf[..end].trim().to_string();
    buf.replace_range(..end, "");
    if s.is_empty() { None } else { Some(s) }
}

pub fn stream(req: &Request, mut emit: impl FnMut(Chunk)) {
    let start = Instant::now();
    let body = json!({
        "model": req.model,
        "max_tokens": 1024,
        "stream": true,
        "system": SYSTEM_PROMPT,
        "output_config": { "effort": req.effort },
        "messages": [{ "role": "user", "content": req.user_content }],
    });
    let resp = ureq::post(API_URL)
        .set("x-api-key", &req.api_key)
        .set("anthropic-version", API_VERSION)
        .set("content-type", "application/json")
        .send_json(body);
    let resp = match resp {
        Ok(r) => r,
        Err(ureq::Error::Status(code, r)) => {
            let text = r.into_string().unwrap_or_default();
            emit(Chunk::Error(format!("HTTP {code} : {text}")));
            return;
        }
        Err(e) => {
            emit(Chunk::Error(format!("réseau : {e}")));
            return;
        }
    };
    let mut buf = String::new();
    let mut first_ms = None;
    let mut stop = String::from("?");
    for line in BufReader::new(resp.into_reader()).lines() {
        let line = match line {
            Ok(l) => l,
            Err(e) => {
                emit(Chunk::Error(format!("flux interrompu : {e}")));
                break;
            }
        };
        let Some(data) = line.strip_prefix("data: ") else { continue };
        let Ok(v) = serde_json::from_str::<Value>(data) else { continue };
        match v["type"].as_str() {
            Some("content_block_delta") if v["delta"]["type"] == "text_delta" => {
                if first_ms.is_none() {
                    first_ms = Some(start.elapsed().as_millis());
                }
                buf.push_str(v["delta"]["text"].as_str().unwrap_or(""));
                while let Some(s) = take_sentence(&mut buf, 25) {
                    emit(Chunk::Sentence(s));
                }
            }
            Some("message_delta") => {
                if let Some(r) = v["delta"]["stop_reason"].as_str() {
                    stop = r.to_string();
                }
            }
            Some("error") => {
                emit(Chunk::Error(format!("API : {}", v["error"])));
            }
            _ => {}
        }
    }
    let rest = buf.trim();
    if !rest.is_empty() {
        emit(Chunk::Sentence(rest.to_string()));
    }
    emit(Chunk::Done { first_ms, total_ms: start.elapsed().as_millis(), stop });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sentences() {
        let mut b = String::from("Ok. Je surveille le front nord avec 3.5 de masse. Et la");
        assert_eq!(take_sentence(&mut b, 10).as_deref(), Some("Ok. Je surveille le front nord avec 3.5 de masse."));
        assert_eq!(b, " Et la");
        assert_eq!(take_sentence(&mut b, 10), None);
    }
}
