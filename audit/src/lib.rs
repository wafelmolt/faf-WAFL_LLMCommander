//! Audit d'une partie [WAFL] LLM Commander (port de `tools/audit.py`), sans appel au LLM.
//!
//! Plugin « middleware » de `wafl-reporting`, ABI 1.0 (contract/plugin-abi/CONTRACT.md du dépôt faf-WAFL_Reporting) :
//! module sans import, exports `memory`, `alloc`, `meta` et `run`. Entrée de `run` : `{"game_id", "now", "files"}` ;
//! sortie : `{"files": {"audit-<id>.xml": texte}}` (rien si la partie n'a aucun relevé WAFLLLM) ou `{"error": {"code": n}}`
//! (codes documentés dans `wafl_llmc_audit.errors.json`).
//! Build : `cargo build --release --target wasm32-unknown-unknown` → `wafl_llmc_audit.wasm`.
use serde_json::{json, Value};

mod analyze;
mod bridge;
mod game;
#[path = "../../bridge/src/packet.rs"]
#[allow(dead_code)]
mod packet; // décodage base 52 / LZ / deltas : le même code que le pont
mod py;
mod xml;

/// Codes d'erreur propres au plugin (`wafl_llmc_audit.errors.json`).
const ERR_BAD_INPUT: u32 = 1001;
const ERR_NO_NOW: u32 = 1002;

/// Audit d'une partie : `None` si le log n'a aucun relevé (partie sans le mod).
pub fn audit(game_id: &str, game_log: &str, bridge_log: Option<&str>, now: &str) -> Option<String> {
    let g = game::Game::parse(game_log);
    if g.states.is_empty() {
        return None;
    }
    let gid = game_id.chars().all(|c| c.is_ascii_digit()).then_some(game_id).filter(|s| !s.is_empty());
    let b = bridge_log.map(|t| bridge::parse_bridge(t, gid));
    let mut a = analyze::Audit::new(&g, b.as_ref());
    a.run();
    Some(xml::to_xml(&a, game_id, now))
}

fn error(code: u32) -> Value {
    json!({ "error": { "code": code } })
}

pub fn run_json(input: &[u8]) -> Value {
    let Ok(v) = serde_json::from_slice::<Value>(input) else { return error(ERR_BAD_INPUT) };
    let Some(id) = v["game_id"].as_str().filter(|s| !s.is_empty()) else { return error(ERR_BAD_INPUT) };
    // pas d'horloge en wasm32-unknown-unknown : la date de génération vient de l'hôte
    let Some(now) = v["now"].as_str() else { return error(ERR_NO_NOW) };
    let file = |n: &str| v["files"][n].as_str();
    let Some(game) = file(&format!("game_{id}.log")) else { return json!({ "files": {} }) };
    match audit(id, game, file("bridge.log"), now) {
        Some(x) => json!({ "files": { format!("audit-{id}.xml"): x } }),
        None => json!({ "files": {} }),
    }
}

fn leak(v: Value) -> u64 {
    let b = v.to_string().into_bytes().leak();
    ((b.as_ptr() as u64) << 32) | b.len() as u64
}

#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: u32) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(len as usize);
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}

#[unsafe(no_mangle)]
pub extern "C" fn meta() -> u64 {
    leak(json!({
        "abi": "1.0", "vendor": "wafl", "name": "wafl_llmc_audit", "version": env!("CARGO_PKG_VERSION"),
        "needs": ["game_{id}.log", "bridge.log"], "provides": ["audit-{id}.xml"]
    }))
}

/// # Safety
/// `ptr..ptr+len` must come from `alloc`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn run(ptr: *const u8, len: u32) -> u64 {
    leak(run_json(unsafe { std::slice::from_raw_parts(ptr, len as usize) }))
}
