//! Lecture du log du jeu (lignes `WAFLLLM`, relevés `Session time`, `JsonStats`) : `Game` d'audit.py.
use crate::packet::{self, Out};
use crate::py::{self, get, int, list, opt_int, text};
use regex::Regex;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};

pub const TICKS: i64 = 10; // ticks de simulation par seconde de jeu
const TAG: &str = "WAFLLLM ";

pub struct State {
    pub tick: i64,
    pub armies: Vec<Value>,
    pub intel: Vec<Value>,
}

#[derive(Default)]
pub struct Game {
    pub states: Vec<State>,
    pub chat: Vec<Value>,
    pub levers: Vec<Value>,
    pub signals: Vec<Value>,
    pub acu_states: Vec<Value>,
    pub acu_deaths: Vec<Value>,
    pub sent: i64,
    pub acks: i64,
    pub errors: i64,
    pub bad: i64,
    pub ack_lat: Vec<i64>,
    pub samples: Vec<(i64, i64, f64)>, // (session_s, game_s, heap_mb)
    pub mod_version: Option<String>,
    pub jsonstats: Option<Value>,
    pub armies: Vec<Value>,
    pub nick: HashMap<i64, String>,
    pub by_nick: HashMap<String, i64>,
    pub llm_ais: Vec<i64>,
    pub last_tick: i64,
}

/// JSON d'une ligne (`WAFLLLM Z<lettres>`, `WAFLLLM Y…` rebâti par le décodeur du pont, ou ancien `WAFLLLM {…}`).
fn wafllm_json(line: &str, rebuilder: &mut packet::Rebuilder) -> Option<Value> {
    let i = line.find(TAG)?;
    let payload = line[i + TAG.len()..].trim();
    if let Some(letters) = payload.strip_prefix('Z') {
        let bytes = packet::decode_letters(letters).ok()?;
        return serde_json::from_slice(&bytes).ok();
    }
    if let Some(p) = payload.strip_prefix('Y') {
        if !p.is_ascii() {
            return None; // le décodeur découpe par octets
        }
        return match rebuilder.handle(p) {
            Ok(Some(Out::State(v))) => Some(v),
            _ => None,
        };
    }
    if payload.starts_with('{') {
        return serde_json::from_str(payload).ok();
    }
    None
}

fn hms(s: &str) -> Option<i64> {
    let mut it = s.split(':').map(|x| x.parse::<i64>());
    let (h, m, sec) = (it.next()?.ok()?, it.next()?.ok()?, it.next()?.ok()?);
    it.next().is_none().then_some(h * 3600 + m * 60 + sec)
}

fn mb(s: &str) -> Option<f64> {
    let s = s.trim();
    let n: f64 = s.get(..s.len().checked_sub(1)?)?.parse().ok()?;
    Some(if s.ends_with('G') {
        n * 1024.0
    } else if s.ends_with('M') {
        n
    } else {
        n / 1024.0
    })
}

impl Game {
    pub fn parse(log: &str) -> Game {
        let session = Regex::new(r"Session time: (\S+)\s+Game time: (\S+)\s+Heap: (\S+) / (\S+)").unwrap();
        let mut g = Game::default();
        let mut rebuilder = packet::Rebuilder::default();
        let mut sent_at: HashMap<String, i64> = HashMap::new();
        let mut tick = 0;
        const MOD: &str = "[WAFL] LLM Commander mod ";
        for line in log.lines() {
            if g.mod_version.is_none() {
                if let Some((_, rest)) = line.split_once(MOD) {
                    g.mod_version = rest.split_whitespace().next().map(str::to_string);
                }
            }
            if line.contains("JsonStats") {
                if let Some(i) = line.find('{') {
                    if let Ok(v) = serde_json::from_str::<Value>(&line[i..]) {
                        g.jsonstats = v.get("stats").cloned().filter(|s| !s.is_null());
                    }
                    continue;
                }
            }
            if line.contains("Session time:") {
                if let Some(m) = session.captures(line) {
                    if let (Some(a), Some(b), Some(c)) = (hms(&m[1]), hms(&m[2]), mb(&m[3])) {
                        g.samples.push((a, b, c));
                    }
                }
                continue;
            }
            let Some(v) = wafllm_json(line, &mut rebuilder) else { continue };
            if !v.is_object() {
                continue;
            }
            tick = opt_int(&v, "tick").unwrap_or(tick);
            match get(&v, "k").as_str().unwrap_or("") {
                "state" => {
                    if let Some(armies) = get(&v, "armies").as_array().filter(|a| !a.is_empty()) {
                        g.states.push(State { tick, armies: armies.clone(), intel: list(&v, "intel").to_vec() });
                    }
                }
                "chat" => g.chat.push(v),
                "lever" => g.levers.push(v),
                "signal" => g.signals.push(v),
                "acu" => g.acu_states.push(v),
                "acu_death" => g.acu_deaths.push(v),
                // bilan de l'explosion, émis 12 s après la mort (absent si la partie s'arrête avant) : rattaché par `e`
                "acu_death_end" => {
                    let e = v.get("e").cloned();
                    if let Some(obj) = g.acu_deaths.iter_mut().rev().find(|d| d.get("e") == e.as_ref()).and_then(Value::as_object_mut) {
                        for k in ["window_s", "own_delta", "base", "blast", "foe_delta", "net"] {
                            if let Some(x) = v.get(k) {
                                obj.insert(k.to_string(), x.clone());
                            }
                        }
                    }
                }
                "sent" => {
                    g.sent += 1;
                    sent_at.insert(get(&v, "seq").to_string(), tick);
                }
                "ack" => {
                    g.acks += 1;
                    if let Some(t0) = sent_at.get(&get(&v, "seq").to_string()) {
                        g.ack_lat.push(tick - t0);
                    }
                }
                "err" => g.errors += 1,
                "bad_batch" => g.bad += 1,
                _ => {}
            }
        }
        g.finish(tick);
        g
    }

    fn finish(&mut self, tick: i64) {
        // une armée morte n'a plus ni allies ni llm dans ses relevés : on garde la dernière valeur connue
        let mut known: HashMap<i64, Vec<(&str, Value)>> = HashMap::new();
        for s in &self.states {
            for a in &s.armies {
                let k = known.entry(int(a, "i")).or_default();
                for f in ["allies", "llm", "lt"] {
                    if let Some(x) = a.get(f) {
                        match k.iter_mut().find(|(n, _)| *n == f) {
                            Some(e) => e.1 = x.clone(),
                            None => k.push((f, x.clone())),
                        }
                    }
                }
            }
        }
        self.armies = self.states.last().map_or(vec![], |s| s.armies.clone());
        for a in &mut self.armies {
            let i = int(a, "i");
            let Some(o) = a.as_object_mut() else { continue };
            for (f, x) in known.get(&i).into_iter().flatten() {
                o.entry(*f).or_insert_with(|| x.clone());
            }
        }
        for a in &self.armies {
            let nick = a.get("nick").and_then(Value::as_str).map(str::to_string);
            self.nick.insert(int(a, "i"), nick.clone().unwrap_or_else(|| "?".into()));
            if let Some(n) = nick {
                self.by_nick.insert(n, int(a, "i"));
            }
        }
        let set: BTreeSet<i64> = self
            .states
            .iter()
            .flat_map(|s| &s.intel)
            .filter(|t| t.get("army").is_some())
            .filter_map(|t| opt_int(t, "army"))
            .collect();
        self.llm_ais = set.into_iter().collect();
        self.last_tick = self.states.iter().map(|s| s.tick).fold(tick, i64::max);
    }

    /// Dernier relevé à ou avant ce tick (le premier si aucun).
    pub fn state_at(&self, tick: i64) -> Option<&State> {
        let mut best = None;
        for s in &self.states {
            if s.tick > tick {
                break;
            }
            best = Some(s);
        }
        best.or(self.states.first())
    }

    pub fn allies_of(&self, ai: i64) -> Vec<i64> {
        match self.armies.iter().find(|a| int(a, "i") == ai) {
            Some(a) => list(a, "allies").iter().filter_map(Value::as_i64).collect(),
            None => vec![],
        }
    }

    pub fn team(&self, ai: i64) -> Vec<i64> {
        let mut t = vec![ai];
        t.extend(self.allies_of(ai));
        t
    }

    pub fn nick_of(&self, ai: Option<i64>) -> String {
        ai.and_then(|i| self.nick.get(&i)).cloned().unwrap_or_else(|| "None".into())
    }
}

pub fn lever_ok(l: &Value) -> bool {
    py::truthy(get(l, "ok"))
}

pub fn lever_is(l: &Value, typ: &str) -> bool {
    text(l, "type") == typ
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acu_death_end_merges_into_the_death() {
        let g = Game::parse(concat!(
            "info: WAFLLLM {\"k\":\"acu_death\",\"army\":2,\"e\":7,\"tick\":100,\"value_loss\":9000}\n",
            "info: WAFLLLM {\"k\":\"acu_death_end\",\"army\":2,\"e\":7,\"tick\":220,\"own_delta\":40,\"blast\":30,\"net\":-8970}\n",
            "info: WAFLLLM {\"k\":\"acu_death\",\"army\":3,\"e\":8,\"tick\":300,\"value_loss\":5}\n",
        ));
        assert_eq!(g.acu_deaths.len(), 2);
        assert_eq!(g.acu_deaths[0]["net"], -8970);
        assert_eq!(g.acu_deaths[0]["tick"], 100, "the death tick is not overwritten");
        assert!(g.acu_deaths[1].get("net").is_none(), "a death with no end keeps no balance");
    }
}
