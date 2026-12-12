//! Audit d'une partie [WAFL] LLM Commander (port de `tools/audit.py`), sans appel au LLM.
//!
//! Plugin « middleware » de `wafl-reporting` (ABI v1, voir `crates/plugin-example` du dépôt faf-WAFL_Reporting) :
//! exports `memory`, `alloc`, `meta` et `run`. Entrée de `run` : `{"game_id", "files": {nom: texte}, "now"?}` ;
//! sortie : `{"files": {"audit-<id>.xml": texte}}` (rien si la partie n'a aucun relevé WAFLLLM) ou `{"error": …}`.
//! Build : `cargo build --release --target wasm32-unknown-unknown` → `wafl_audit.wasm`.
use serde_json::{json, Value};

mod analyze;
mod bridge;
mod game;
#[path = "../../bridge/src/packet.rs"]
#[allow(dead_code)]
mod packet; // décodage base 52 / LZ / deltas : le même code que le pont
mod py;
mod xml;

/// L'horloge n'existe pas en `wasm32-unknown-unknown` : l'hôte donne `now` (ISO 8601), sinon l'époque.
const EPOCH: &str = "1970-01-01T00:00:00+00:00";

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

fn run_json(input: &[u8]) -> Value {
    let Ok(v) = serde_json::from_slice::<Value>(input) else { return json!({ "error": "entrée illisible" }) };
    let id = v["game_id"].as_str().unwrap_or_default();
    let file = |n: &str| v["files"][n].as_str();
    let Some(game) = file(&format!("game_{id}.log")) else { return json!({ "files": {} }) };
    let now = v["now"].as_str().unwrap_or(EPOCH);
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
    leak(json!({ "name": "audit", "version": env!("CARGO_PKG_VERSION"), "needs": ["game_{id}.log", "bridge.log"] }))
}

/// # Safety
/// `ptr..ptr+len` must come from `alloc`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn run(ptr: *const u8, len: u32) -> u64 {
    leak(run_json(unsafe { std::slice::from_raw_parts(ptr, len as usize) }))
}
