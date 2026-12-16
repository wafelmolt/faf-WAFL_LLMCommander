//! Analyses de `Audit` (audit.py) : dialogue, cohérence, tactique, stratégie, renseignement, performances,
//! économie, ACU, modèles, replis, cibles. L'ordre d'appel (`run`) fixe l'ordre des constats de même gravité et tick.
use crate::bridge::{Bridge, Target};
use crate::game::{lever_is, lever_ok, Game, State, TICKS};
use crate::py::{self, clock, get, head, int, list, opt_int, text, Num};
use regex::Regex;
use serde_json::Value;
use std::collections::BTreeMap;

pub const REPLY_WINDOW: i64 = 30 * TICKS; // délai max pour compter une réponse à un joueur
const GIFT_WINDOW: i64 = 15 * TICKS; // un don annoncé doit partir dans ce délai
pub const LOSS_WINDOW: i64 = 180 * TICKS; // fenêtre de mesure des pertes autour d'un ordre
const GAP_MIN: i64 = 480 * TICKS; // 8 min sans ordre appliqué = creux
pub const WEAK_ZONE: i64 = 1; // frappe vers une zone où l'on voit au plus 1 ennemi mobile
const THREAT_MIN: i64 = 8; // ennemis mobiles près d'une base = menace (comme le pont)
pub const CATS: [&str; 6] = ["land", "air", "naval", "exp", "eng", "struct"];
const CAT_FR: [&str; 3] = ["terre", "air", "mer"]; // land, air, naval
const ADDRESS: [&str; 10] = ["!ia", "@ia", "ia,", "ia:", "ia ", "!ai", "@ai", "ai,", "ai:", "ai "];

/// mot cité par l'IA → catégorie de l'état
fn word_cat(w: &str) -> Option<&'static str> {
    Some(match w {
        "terre" | "chars" | "char" | "unités terrestres" | "terrestres" => "land",
        "air" | "avions" | "aériens" | "aviation" => "air",
        "mer" | "navires" | "bateaux" | "naval" | "navals" => "naval",
        "exp" | "expérimentales" | "expérimentaux" => "exp",
        "ing" | "ingénieurs" => "eng",
        "bât" | "bâtiments" => "struct",
        _ => return None,
    })
}

pub type Forces = [(Num, Num, Num); 6];
pub type Loss = Option<(Num, Num)>;

pub struct Finding {
    pub level: &'static str,
    pub code: &'static str,
    pub tick: i64,
    pub text: String,
}

pub struct Order {
    pub lever: usize,
    pub zone: String,
    pub n: [Option<Num>; 3],
    pub after: Loss,
    pub before: Loss,
}

pub struct Gap {
    pub ai: i64,
    pub t0: i64,
    pub t1: i64,
    pub loss: Loss,
}

pub struct Threat {
    pub ai: Option<i64>,
    pub base: Option<i64>,
    pub start: i64,
    pub end: i64,
    pub peak: Num,
    pub zone: Value,
    pub react: &'static str,
}

pub struct Decision {
    pub lever: usize,
    pub before: Option<Forces>,
    pub after: Option<Forces>,
}

pub struct Perf {
    pub rows: Vec<(i64, f64, f64)>,
    pub heap_final: f64,
    pub heap_max: f64,
    pub end: &'static str,
    pub duration: i64,
}

#[derive(Default)]
pub struct Repli {
    pub evt: String,
    pub nature: &'static str,
    pub nick: String,
    pub groupe: String,
    pub ia: Option<i64>,
    pub fields: Vec<(&'static str, String)>,
}

impl Repli {
    pub fn field(&self, k: &str) -> Option<&str> {
        self.fields.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str())
    }
}

pub struct Bilan {
    pub nature: &'static str,
    pub vals: Vec<(&'static str, i64)>,
}

impl Bilan {
    fn v(&self, k: &str) -> i64 {
        self.vals.iter().find(|(n, _)| *n == k).map_or(0, |x| x.1)
    }
}

struct Rx {
    gift: Regex,
    missing: [(Regex, &'static str); 2],
    negation: Regex,
    meta: Regex,
    english: Regex,
    french: Regex,
    numbers: Regex,
}

pub struct Audit<'a> {
    pub g: &'a Game,
    pub b: Option<&'a Bridge>,
    pub findings: Vec<Finding>,
    rx: Rx,
    pub ours: Vec<usize>,
    pub requests: Vec<(usize, Option<usize>)>,
    pub signals: Vec<(usize, Option<usize>)>,
    pub orders: Vec<Order>,
    pub gap_list: Vec<Gap>,
    pub threats: Vec<Threat>,
    pub decisions: Vec<Decision>,
    pub intel: Vec<(i64, [Option<f64>; 6])>,
    pub perf: Option<Perf>,
    pub acu_list: Vec<Value>,
    pub model_rows: Vec<(String, i64)>, // (label, erreurs HTTP) dans l'ordre du label
    pub repli_events: Vec<Repli>,
    pub repli_bilan: Vec<Bilan>,
    pub repli_sim: Vec<(&'static str, i64)>,
    pub retreat_sim: Vec<(usize, Loss, Loss)>,
    pub target_list: &'a [Target],
    pub target_last: BTreeMap<(i64, String), (usize, i64)>, // (équipe, id) -> (index du dernier, changements)
}

fn rx(p: &str) -> Regex {
    Regex::new(p).unwrap()
}

fn rxi(p: &str) -> Regex {
    Regex::new(&format!("(?i){p}")).unwrap()
}

fn num_sum<'v>(it: impl Iterator<Item = &'v Value>, cat: &str) -> Num {
    it.fold(Num::I(0), |s, a| s.add(Num::get(a, cat)))
}

impl<'a> Audit<'a> {
    pub fn new(g: &'a Game, b: Option<&'a Bridge>) -> Self {
        let rx = Rx {
            gift: rxi(r"\b(je |j')(te |t'|lui |vous |leur )?(r?envoi|r?envoie|donne|transf|verse)\w*[^.:;]{0,30}?(masse|énergie|energie|recherche|ressource)"),
            missing: [
                (rxi(r"\b(je me replie|je recule|repliez|je rentre à la base)"), "repli"),
                (rxi(r"\b(je construis|je bâtis|je pose|je vais construire)"), "construction"),
            ],
            negation: rxi(r"\b(ne|n')\s*(\w+\s+){0,2}(pas|plus|jamais)\b|impossible|pas de levier"),
            meta: rxi(r"demande (?:claire|explicite)|explicitement|sans (?:approbation|demande claire)|phrase de contexte|\b\w+ (?:demande|signale|m'autorise|me propose)\b.{0,60}\b(?:donc|:)"),
            english: rx(r"\b(?:the|you|your|I|we|can't|cannot|units?|base)\b"),
            french: rxi(r"[éèàùçê]|\b(je|tu|le|la|les|de|des|en|et|on|nous|ton|ta|zone)\b"),
            numbers: rx("(\\d[\\d\u{a0}\u{202f}]*)\\s+(unités terrestres|[a-zéèêâû]+)"),
        };
        Audit {
            g, b, findings: vec![], rx, ours: vec![], requests: vec![], signals: vec![], orders: vec![], gap_list: vec![],
            threats: vec![], decisions: vec![], intel: vec![], perf: None, acu_list: vec![], model_rows: vec![],
            repli_events: vec![], repli_bilan: vec![], repli_sim: vec![], retreat_sim: vec![], target_list: &[],
            target_last: BTreeMap::new(),
        }
    }

    pub fn find(&mut self, level: &'static str, code: &'static str, tick: i64, text: String) {
        self.findings.push(Finding { level, code, tick, text });
    }

    /// Message dit par le LLM (et non une réplique scriptée de DLAI ou une ligne du jeu).
    fn is_ours(&self, msg: &Value) -> bool {
        let t = text(msg, "text");
        match self.b {
            Some(b) => b.said.iter().any(|s| t.trim() == s.trim()),
            None => !t.starts_with(['(', '[']) && self.rx.french.is_match(&t),
        }
    }

    fn from_ai(&self, m: &Value, ai_nicks: &[String]) -> bool {
        py::truthy(get(m, "ai")) && m.get("from").and_then(Value::as_str).is_some_and(|f| ai_nicks.iter().any(|n| n == f))
    }

    // --- dialogue -----------------------------------------------------------------
    fn dialogue(&mut self) {
        let g = self.g;
        let ai_nicks: Vec<String> = g.llm_ais.iter().filter_map(|i| g.nick.get(i).cloned()).collect();
        self.ours = (0..g.chat.len()).filter(|&i| self.from_ai(&g.chat[i], &ai_nicks) && self.is_ours(&g.chat[i])).collect();
        for (mi, m) in g.chat.iter().enumerate() {
            let t = text(m, "text").trim().to_string();
            let low = t.to_lowercase();
            if py::truthy(get(m, "ai")) || !ADDRESS.iter().any(|a| low.starts_with(a)) {
                continue;
            }
            let tick = int(m, "tick");
            let reply = (0..g.chat.len()).find(|&ri| {
                let r = &g.chat[ri];
                self.from_ai(r, &ai_nicks) && tick < int(r, "tick") && int(r, "tick") <= tick + REPLY_WINDOW
            });
            self.requests.push((mi, reply));
            if reply.is_none() {
                let from = py::py_str(get(m, "from"));
                self.find("moyenne", "demande_sans_reponse", tick, format!("« {} » de {from} sans réponse en 30 s", head(&t, 80)));
            }
        }
        for (si, s) in g.signals.iter().enumerate() {
            let st = int(s, "tick");
            let reply = self.ours.iter().copied().find(|&ri| st < int(&g.chat[ri], "tick") && int(&g.chat[ri], "tick") <= st + REPLY_WINDOW);
            let _ = si;
            self.signals.push((si, reply));
        }
    }

    /// Ton : commentaires sur ses propres règles, 3e personne, réponses en anglais.
    fn style(&mut self) {
        let g = self.g;
        for &mi in &self.ours.clone() {
            let m = &g.chat[mi];
            let t = text(m, "text");
            let name = text(m, "from");
            let name = name.split(" (").next().unwrap_or("");
            let third = rx(&format!(r"^\s*{}\b", regex::escape(name))).is_match(&t);
            if self.rx.meta.is_match(&t) || third {
                self.find("moyenne", "style_meta", int(m, "tick"), format!("« {} » : commente ses règles ou parle de soi à la 3e personne", head(&t, 120)));
            } else if self.rx.english.is_match(&t) && !self.rx.french.is_match(&t) {
                self.find("moyenne", "style_anglais", int(m, "tick"), format!("« {} » : réponse en anglais", head(&t, 120)));
            }
        }
    }

    fn coherence(&mut self) {
        let g = self.g;
        for &mi in &self.ours.clone() {
            let m = &g.chat[mi];
            let t = int(m, "tick");
            let ai = m.get("from").and_then(Value::as_str).and_then(|f| g.by_nick.get(f)).copied();
            for sentence in split_sentences(&text(m, "text")) {
                if self.rx.negation.is_match(sentence) {
                    continue;
                }
                if self.rx.gift.is_match(sentence) {
                    let given = g.levers.iter().any(|l| {
                        lever_is(l, "give") && lever_ok(l) && opt_int(l, "army") == ai && (int(l, "tick") - t).abs() <= GIFT_WINDOW
                    });
                    if !given {
                        self.find("haute", "don_promis_non_fait", t, format!("« {} » : aucun don parti", head(sentence, 120)));
                    }
                }
                let hit = self.rx.missing.iter().find(|(r, _)| r.is_match(sentence)).map(|(_, l)| *l);
                if let Some(lever) = hit {
                    self.find("moyenne", "levier_inexistant", t, format!("« {} » : pas de levier « {lever} »", head(sentence, 120)));
                }
            }
            self.check_numbers(ai, m);
        }
    }

    /// Chaque « N catégorie » cité doit se retrouver dans l'état (nous, équipe ou ennemis vus).
    fn check_numbers(&mut self, ai: Option<i64>, m: &Value) {
        let g = self.g;
        let (Some(st), Some(ai)) = (g.state_at(int(m, "tick")), ai) else { return };
        let team = g.team(ai);
        let none = Value::Null;
        let mine = st.armies.iter().find(|a| int(a, "i") == ai).unwrap_or(&none);
        let seen = st.intel.iter().find(|x| opt_int(x, "army") == Some(ai)).unwrap_or(&none);
        let low = text(m, "text").to_lowercase();
        let caps: Vec<(String, String)> = self.rx.numbers.captures_iter(&low).map(|c| (c[1].to_string(), c[2].to_string())).collect();
        for (n, word) in caps {
            let Some(cat) = word_cat(&word) else { continue };
            let digits: String = n.chars().filter(char::is_ascii_digit).collect();
            let Ok(n) = digits.parse::<i128>() else { continue };
            let mut cands = vec![
                Num::get(mine, cat),
                num_sum(st.armies.iter().filter(|a| team.contains(&int(a, "i"))), cat),
                num_sum(list(seen, "enemies").iter(), cat),
            ];
            cands.extend(list(seen, "zones").iter().map(|z| Num::get(z, cat)));
            let nf = n as f64;
            if !cands.iter().any(|c| (nf - c.f()).abs() <= f64::max(2.0, 0.3 * c.f())) {
                self.find("moyenne", "chiffre_non_retrouve", int(m, "tick"), format!(
                    "« {n} {word} » cité ; état : à elle {}, équipe {}, ennemis vus {}", cands[0].py(), cands[1].py(), cands[2].py()));
            }
        }
    }

    // --- tactique ---------------------------------------------------------------------
    fn zone_enemies(&self, ai: i64, zone: &Value, tick: i64) -> Option<Num> {
        let st = self.g.state_at(tick)?;
        let seen = st.intel.iter().find(|x| opt_int(x, "army") == Some(ai));
        let z = seen.and_then(|s| list(s, "zones").iter().find(|z| get(z, "z") == zone));
        Some(z.map_or(Num::I(0), |z| Num::get(z, "mob")))
    }

    /// (pertes de notre camp, pertes du camp adverse) en masse entre deux ticks.
    pub fn losses(&self, ai: i64, t0: i64, t1: i64) -> Loss {
        let (a, b) = (self.g.state_at(t0)?, self.g.state_at(t1)?);
        let team = self.g.team(ai);
        let old: BTreeMap<i64, Num> = a.armies.iter().map(|x| (int(x, "i"), Num::get(x, "kmass"))).collect();
        let k = |st: &State, mine: bool| {
            st.armies
                .iter()
                .filter(|x| team.contains(&int(x, "i")) == mine)
                .fold(Num::I(0), |s, x| s.add(Num::get(x, "kmass").sub(old.get(&int(x, "i")).copied().unwrap_or(Num::I(0))).max0()))
        };
        Some((k(b, false), k(b, true)))
    }

    /// Creux : plus de GAP_MIN ticks sans ordre appliqué (du début au 1er ordre, entre deux, et jusqu'à la fin).
    fn gaps(&mut self) {
        let g = self.g;
        for &ai in &g.llm_ais {
            let mut ticks: Vec<i64> = g.levers.iter()
                .filter(|l| lever_is(l, "order") && lever_ok(l) && opt_int(l, "army") == Some(ai)).map(|l| int(l, "tick")).collect();
            ticks.sort();
            let mut marks = vec![0];
            marks.extend(ticks);
            marks.push(g.last_tick);
            for w in marks.windows(2) {
                let (t0, t1) = (w[0], w[1]);
                if t1 - t0 < GAP_MIN {
                    continue;
                }
                let loss = self.losses(ai, t0, t1);
                let mut ls = loss.map_or(String::new(), |l| format!(" ; pertes masse nous {}, adversaire {}", l.0.py(), l.1.py()));
                let dead = g.acu_deaths.iter().filter(|d| opt_int(d, "army") == Some(ai) && int(d, "tick") <= t1).map(|d| int(d, "tick")).min();
                let refused = g.levers.iter()
                    .filter(|l| lever_is(l, "order") && !lever_ok(l) && opt_int(l, "army") == Some(ai) && t0 <= int(l, "tick") && int(l, "tick") <= t1).count();
                if let Some(d) = dead {
                    ls += &format!(" ; ACU mort à {} (creux subi, pas une panne du pilote)", clock(d));
                }
                if refused > 0 {
                    ls += &format!(" ; {refused} ordre(s) refusé(s) par le jeu");
                }
                self.gap_list.push(Gap { ai, t0, t1, loss });
                self.find(if dead.is_some() { "info" } else { "moyenne" }, "creux_ordres", t0, format!(
                    "{} : {} min sans ordre ({} → {}){ls}", g.nick_of(Some(ai)), (t1 - t0) / TICKS / 60, clock(t0), clock(t1)));
            }
        }
    }

    fn tactics(&mut self) {
        let g = self.g;
        for (li, l) in g.levers.iter().enumerate() {
            if !lever_is(l, "order") || !lever_ok(l) {
                continue;
            }
            let target = get(l, "target");
            let mut zone = target.clone();
            let fallback = match target {
                Value::String(s) => s.is_empty() || s.chars().all(|c| c.is_ascii_digit()) || s.starts_with('b'),
                Value::Null => true,
                _ => false,
            };
            if fallback {
                let digits = target.as_str().unwrap_or("").trim_start_matches('b');
                let base = (!digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())).then(|| digits.parse::<i64>().ok()).flatten();
                zone = base.and_then(|b| g.armies.iter().find(|a| int(a, "i") == b)).map_or(Value::Null, |a| get(a, "home").clone());
            }
            if !py::truthy(&zone) {
                continue;
            }
            let ai = int(l, "army");
            let t = int(l, "tick");
            let n = [0, 60, 120].map(|d| self.zone_enemies(ai, &zone, t + d * TICKS));
            let after = self.losses(ai, t, (t + LOSS_WINDOW).min(g.last_tick));
            let before = self.losses(ai, (t - LOSS_WINDOW).max(0), t);
            if text(l, "arg") == "strike" && n[0].is_some_and(|x| x.f() <= WEAK_ZONE as f64) {
                self.find("moyenne", "frappe_zone_faible", t, format!(
                    "frappe vers {} avec {} ennemi(s) mobile(s) vu(s) : cible mal choisie ou renseignement absent", py::py_str(&zone), n[0].unwrap().py()));
            }
            self.orders.push(Order { lever: li, zone: py::py_str(&zone), n, after, before });
        }
        // menaces : épisodes où une base a ≥ THREAT_MIN ennemis proches
        self.gaps();
        type Key = (Option<i64>, Option<i64>);
        struct Ep {
            start: i64,
            peak: Num,
            zone: Value,
            end: i64,
        }
        let (mut done, mut open): (Vec<(Key, Ep)>, Vec<(Key, Ep)>) = (vec![], vec![]);
        for s in &g.states {
            for t in &s.intel {
                if !t.is_object() {
                    continue;
                }
                for nb in list(t, "near") {
                    if !nb.is_object() {
                        continue; // entrée vide encodée en liste [null, ...] par le Lua
                    }
                    let key = (opt_int(t, "army"), opt_int(nb, "army"));
                    let n = Num::get(nb, "n");
                    let pos = open.iter().position(|(k, _)| *k == key);
                    if n.f() >= THREAT_MIN as f64 {
                        let i = pos.unwrap_or_else(|| {
                            open.push((key, Ep { start: s.tick, peak: Num::I(0), zone: get(nb, "zone").clone(), end: s.tick }));
                            open.len() - 1
                        });
                        let ep = &mut open[i].1;
                        if n.f() > ep.peak.f() {
                            ep.peak = n;
                        }
                        ep.end = s.tick;
                    } else if let Some(i) = pos {
                        done.push(open.remove(i));
                    }
                }
            }
        }
        done.extend(open);
        for ((ai, base), ep) in done {
            let mut react = "aucune";
            for l in &g.levers {
                if opt_int(l, "army") == ai && ep.start - 5 * TICKS <= int(l, "tick") && int(l, "tick") <= ep.start + 60 * TICKS {
                    if lever_is(l, "order") && lever_ok(l) {
                        react = "ordre";
                        break;
                    }
                    if lever_is(l, "mark") {
                        react = "alerte";
                    }
                }
            }
            if react == "aucune" && ep.peak.f() >= (2 * THREAT_MIN) as f64 {
                self.find("moyenne", "menace_sans_reaction", ep.start, format!(
                    "jusqu'à {} ennemis près de la base de {} sans ordre ni alerte de {}", ep.peak.py(), g.nick_of(base), g.nick_of(ai)));
            }
            self.threats.push(Threat { ai, base, start: ep.start, end: ep.end, peak: ep.peak, zone: ep.zone, react });
        }
    }

    // --- stratégie et renseignement -----------------------------------------------------
    /// (nous, ennemis vus, ennemis réels) par catégorie au relevé le plus proche.
    pub fn forces(&self, ai: i64, tick: i64) -> Option<Forces> {
        let st = self.g.state_at(tick)?;
        let team = self.g.team(ai);
        let seen = st.intel.iter().find(|x| opt_int(x, "army") == Some(ai));
        let enemies: Vec<&Value> = st.armies.iter().filter(|a| !team.contains(&int(a, "i")) && !py::truthy(get(a, "dead"))).collect();
        Some(CATS.map(|c| {
            (
                num_sum(st.armies.iter().filter(|a| team.contains(&int(a, "i"))), c),
                seen.map_or(Num::I(0), |s| num_sum(list(s, "enemies").iter(), c)),
                num_sum(enemies.iter().copied(), c),
            )
        }))
    }

    fn strategy(&mut self) {
        let g = self.g;
        for (li, l) in g.levers.iter().enumerate() {
            if (lever_is(l, "focus") || lever_is(l, "posture")) && lever_ok(l) {
                let (ai, t) = (int(l, "army"), int(l, "tick"));
                self.decisions.push(Decision { lever: li, before: self.forces(ai, t), after: self.forces(ai, t + 180 * TICKS) });
            }
        }
    }

    /// Part des forces ennemies réelles que l'équipe voyait, moyenne sur la partie.
    fn intel_quality(&mut self) {
        let g = self.g;
        for &ai in &g.llm_ais {
            let mut acc: [Vec<f64>; 6] = Default::default();
            for s in g.states.iter().step_by(12) {
                if let Some(f) = self.forces(ai, s.tick) {
                    for (c, a) in acc.iter_mut().enumerate() {
                        if f[c].2.f() >= 10.0 {
                            a.push((f[c].1.f() / f[c].2.f()).min(1.0));
                        }
                    }
                }
            }
            let res: [Option<f64>; 6] = acc.map(|v| (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64));
            let low: Vec<&str> = (0..3).filter(|&c| res[c].is_some_and(|v| v < 0.25)).map(|c| CAT_FR[c]).collect();
            if !low.is_empty() {
                self.find("info", "renseignement_faible", 0, format!("{} voyait moins d'un quart des forces ennemies en : {}", g.nick_of(Some(ai)), low.join(", ")));
            }
            self.intel.push((ai, res));
        }
    }

    // --- performances -------------------------------------------------------------------
    fn performance(&mut self) {
        let s = &self.g.samples;
        if s.is_empty() {
            return;
        }
        // les pauses (temps de jeu figé entre deux relevés) ne sont pas de la lenteur
        let (mut adj, mut paused, mut prev): (Vec<(i64, i64, f64)>, i64, Option<(i64, i64)>) = (vec![], 0, None);
        for &(sess, game, heap) in s {
            if let Some((ps, pg)) = prev {
                if game <= pg && sess > ps {
                    paused += sess - ps;
                }
            }
            adj.push((sess - paused, game, heap));
            prev = Some((sess, game));
        }
        let mut rows = vec![];
        let mut last: Option<(i64, i64)> = None;
        for &(sess, game, heap) in &adj {
            if last.is_none_or(|l| game - l.1 >= 300) {
                if let Some(l) = last.filter(|l| sess > l.0) {
                    rows.push((game, (game - l.1) as f64 / (sess - l.0) as f64, heap));
                }
                last = Some((sess, game));
            }
        }
        let heap_final = s[s.len() - 1].2;
        let heap_max = s.iter().map(|x| x.2).fold(f64::MIN, f64::max);
        let end = if heap_final >= 1350.0 { "plantage_memoire_probable" } else { "inconnue" };
        let duration = s[s.len() - 1].1;
        if end != "inconnue" {
            self.find("haute", "plantage_memoire", duration * TICKS, format!("log arrêté à {} avec un heap de {heap_final:.0} Mo", clock(duration * TICKS)));
        }
        if let Some(r) = rows.iter().find(|r| r.1 < 0.5) {
            self.find("moyenne", "jeu_lent", r.0 * TICKS, format!("vitesse sous 0,5x dès {}", clock(r.0 * TICKS)));
        }
        self.perf = Some(Perf { rows, heap_final, heap_max, end, duration });
    }

    // --- économie comparée ----------------------------------------------------------------
    fn economy(&mut self) {
        let g = self.g;
        for &ai in &g.llm_ais {
            let (mut mine, mut theirs) = (vec![], vec![]);
            for s in &g.states {
                if s.tick < 6000 || s.tick > 15000 {
                    continue; // 10 à 25 min : l'économie a eu le temps de se différencier
                }
                let Some(me) = s.armies.iter().find(|a| int(a, "i") == ai) else { continue };
                mine.push(Num::get(me, "m_in"));
                let allies = g.allies_of(ai);
                let foes: Vec<Num> = s.armies.iter()
                    .filter(|a| !py::truthy(get(a, "human")) && int(a, "i") != ai && !allies.contains(&int(a, "i")))
                    .map(|a| Num::get(a, "m_in")).collect();
                if !foes.is_empty() {
                    theirs.push(foes.iter().fold(Num::I(0), |s, x| s.add(*x)).f() / foes.len() as f64);
                }
            }
            if mine.len() >= 20 && !theirs.is_empty() {
                let m = mine.iter().fold(Num::I(0), |s, x| s.add(*x)).f() / mine.len() as f64;
                let t = theirs.iter().sum::<f64>() / theirs.len() as f64;
                if t > 0.0 && m < 0.5 * t {
                    self.find("haute", "economie_faible", 6000, format!(
                        "{} : revenu de masse moyen {m:.0}/s entre 10 et 25 min, soit {:.0} % de celui des IA ennemies ({t:.0}/s)", g.nick_of(Some(ai)), 100.0 * m / t));
                }
            }
        }
        let stats: &[Value] = g.jsonstats.as_ref().and_then(Value::as_array).map_or(&[], |a| a.as_slice());
        for st in stats {
            let nick = text(st, "name");
            let Some(&ai) = g.by_nick.get(&nick) else { continue };
            if !g.llm_ais.contains(&ai) {
                continue;
            }
            let none = Value::Null;
            let u = if py::truthy(get(st, "units")) { get(st, "units") } else { &none };
            let eng = get(u, "engineer");
            let (built, lost) = (Num::get(eng, "built"), Num::get(eng, "lost"));
            if built.f() >= 10.0 && lost.f() >= 0.6 * built.f() {
                self.find("moyenne", "ingenieurs_perdus", 0, format!("{nick} : {} ingénieurs perdus sur {} construits", lost.py(), built.py()));
            }
            let t2 = Num::get(get(u, "tech2"), "built").add(Num::get(get(u, "tech3"), "built"));
            let allies = g.allies_of(ai);
            let foe_t2: Vec<Num> = stats.iter()
                .filter(|x| text(x, "type") == "AI")
                .filter(|x| g.by_nick.get(&text(x, "name")).is_some_and(|a| *a != ai && !allies.contains(a)))
                .map(|x| Num::get(get(get(x, "units"), "tech2"), "built")).collect();
            let max = foe_t2.iter().map(|n| n.f()).fold(f64::MIN, f64::max);
            if t2.f() == 0.0 && !foe_t2.is_empty() && max >= 10.0 {
                let top = foe_t2.iter().copied().reduce(|a, b| if b.f() > a.f() { b } else { a }).unwrap();
                self.find("haute", "tech_bloquee", 0, format!("{nick} : aucune unité T2/T3 construite (ennemis : {} T2) — économie et recherche bloquées", top.py()));
            }
        }
    }

    /// Valeur des ACU : dernier relevé de chaque ACU et chaque mort avec le bilan de l'explosion.
    fn acus(&mut self) {
        let g = self.g;
        let mut last: Vec<(String, &Value)> = vec![];
        for v in &g.acu_states {
            let key = get(v, "e").to_string();
            match last.iter_mut().find(|(k, _)| *k == key) {
                Some(e) => e.1 = v,
                None => last.push((key, v)),
            }
        }
        let mut unknown: Vec<String> = last.iter().flat_map(|(_, v)| list(v, "unknown")).map(py::py_str).collect();
        unknown.sort();
        unknown.dedup();
        if !unknown.is_empty() {
            self.find("info", "acu_amelioration_inconnue", 0, format!(
                "améliorations d'ACU sans classe dans ACU_CLASSES (coefficient par défaut) : {}", unknown.join(", ")));
        }
        for d in &g.acu_deaths {
            let who = if py::truthy(get(d, "nick")) { py::py_str(get(d, "nick")) } else {
                d.get("army").and_then(Value::as_i64).and_then(|a| g.nick.get(&a)).cloned().unwrap_or_else(|| "?".into()) };
            let (blast, loss) = (Num::get(d, "blast"), Num::get(d, "value_loss"));
            if Num::get(d, "net").f() < 0.0 {
                self.find("moyenne", "acu_perte_deficitaire", int(d, "tick"), format!(
                    "ACU de {who} mort ({}, {} amélioration(s), PV {} % au dernier relevé) : explosion estimée {} de masse contre une valeur de perte de {}, bilan {}{}",
                    py::py_str(get(d, "bp")), list(d, "enh").len(), py::py_str(get(d, "hp_frac")), blast.py(), loss.py(), py::py_str(get(d, "net")),
                    if py::truthy(get(d, "critical")) { " (victoire par ACU)" } else { "" }));
            }
        }
        self.acu_list = last.into_iter().map(|(_, v)| v.clone()).collect();
    }

    // --- modèles et erreurs HTTP -----------------------------------------------------------
    fn models(&mut self) {
        let Some(b) = self.b else { return };
        for (label, st) in &b.models {
            let errs: Vec<(&String, &(i64, String))> = st.http.iter().filter(|(c, _)| *c != "429").collect();
            let n_err: i64 = errs.iter().map(|(_, v)| v.0).sum();
            self.model_rows.push((label.clone(), n_err));
            if n_err == 0 {
                continue;
            }
            let ratio = n_err as f64 / 1.max(st.ok + n_err) as f64;
            let detail: Vec<String> = errs.iter()
                .map(|(c, v)| format!("{}× HTTP {c}{}", v.0, if v.1.is_empty() { String::new() } else { format!(" « {} »", v.1) })).collect();
            self.find(if n_err >= 3 || ratio >= 0.25 { "haute" } else { "moyenne" }, "erreurs_http", 0, format!(
                "{} : {n_err} erreur(s) HTTP pour {} réussite(s) : {}", if label.is_empty() { "modèle inconnu" } else { label }, st.ok, detail.join("; ")));
        }
    }

    // --- replis par groupe, repli général, garde éco ---------------------------------------
    fn replis(&mut self) {
        let g = self.g;
        let retreats: &[String] = self.b.map_or(&[], |b| b.retreats.as_slice());
        let mut evs: Vec<Repli> = retreats.iter().filter_map(|l| parse_repli(l)).collect();
        for e in &mut evs {
            e.ia = g.by_nick.get(&e.nick).copied();
        }
        let mut bil = vec![];
        for nat in ["terre", "air", "general"] {
            let mine: Vec<&Repli> = evs.iter().filter(|e| e.nature == nat).collect();
            let ends: Vec<&str> = mine.iter().filter(|e| e.evt == "fin" || e.evt == "general_fin").map(|e| e.field("raison").unwrap_or("")).collect();
            let tally = |k: &str| ends.iter().filter(|r| r.contains(k)).count() as i64;
            let cnt = |f: &dyn Fn(&&Repli) -> bool| mine.iter().filter(|e| f(e)).count() as i64;
            bil.push(Bilan { nature: nat, vals: vec![
                ("entrees", cnt(&|e| e.evt == "deficit")),
                ("sortis", cnt(&|e| e.evt == "sorti")),
                ("ordres", cnt(&|e| e.evt == "ordre" || e.evt == "general_ordre")),
                ("viaLLM", cnt(&|e| e.field("via") == Some("LLM"))),
                ("sansLLM", cnt(&|e| e.field("via") == Some("sans LLM"))),
                ("fins", ends.len() as i64),
                ("finForce", tally("reconstitu")), ("finMenace", tally("menace")), ("finBilan", tally("bilan")),
                ("finPlafond", tally("plafond")), ("finDisparu", tally("disparu")),
            ]});
        }
        // côté jeu : leviers retreat (start/end), posture TURTLE/NORMAL et eco guard/normal
        let mut sim: Vec<(&'static str, i64)> = ["retreatOk", "retreatRefuse", "ecoGuard", "ecoGuardRefuse", "turtle", "normal"].map(|k| (k, 0)).to_vec();
        let bump = |sim: &mut Vec<(&'static str, i64)>, k: &str| sim.iter_mut().find(|x| x.0 == k).unwrap().1 += 1;
        for (li, l) in g.levers.iter().enumerate() {
            let typ = text(l, "type");
            let arg = text(l, "arg");
            let ok = lever_ok(l);
            if typ == "retreat" && arg == "start" {
                bump(&mut sim, if ok { "retreatOk" } else { "retreatRefuse" });
                let (t, army) = (int(l, "tick"), int(l, "army"));
                let after = self.losses(army, t, (t + LOSS_WINDOW).min(g.last_tick));
                let before = self.losses(army, (t - LOSS_WINDOW).max(0), t);
                self.retreat_sim.push((li, after, before));
            } else if typ == "eco" && arg == "guard" {
                bump(&mut sim, if ok { "ecoGuard" } else { "ecoGuardRefuse" });
            } else if typ == "posture" && (arg == "TURTLE" || arg == "NORMAL") && ok {
                bump(&mut sim, if arg == "TURTLE" { "turtle" } else { "normal" });
            }
        }
        let retreat_ok = sim[0].1;
        let retreat_refuse = sim[1].1;
        // verdict lisible : le test à passer pour débloquer les groupes d'attaque (terre ET air)
        for b in &bil {
            let nat = b.nature;
            let (entrees, ordres, fins) = (b.v("entrees"), b.v("ordres"), b.v("fins"));
            if entrees == 0 && ordres == 0 {
                if nat != "general" {
                    self.find("info", "repli_non_vu", 0, format!("repli {nat} : aucun groupe en déficit pendant la partie (rien à juger)"));
                }
                continue;
            }
            if entrees > 0 && ordres == 0 {
                self.find("moyenne", "repli_non_declenche", 0, format!("repli {nat} : {entrees} entrée(s) en déficit mais aucun repli ordonné (ni par le LLM, ni sans LLM)"));
            }
            if fins > 0 {
                let good = b.v("finForce") + b.v("finMenace") + b.v("finBilan");
                let msg = format!(
                    "repli {nat} : {ordres} ordre(s) ({} par le LLM, {} sans LLM), {fins} fin(s) : {} force reconstituée, {} menace levée, {} bilan renversé, {} plafond de sécurité, {} groupe disparu",
                    b.v("viaLLM"), b.v("sansLLM"), b.v("finForce"), b.v("finMenace"), b.v("finBilan"), b.v("finPlafond"), b.v("finDisparu"));
                let bad = b.v("finPlafond") + b.v("finDisparu");
                self.find(if bad > good { "moyenne" } else { "info" }, "repli_bilan", 0, msg);
                if b.v("finDisparu") > 0 && b.v("finDisparu") >= 1.max(fins / 2) {
                    self.find("moyenne", "repli_groupe_perdu", 0, format!(
                        "repli {nat} : {} groupe(s) sur {fins} ont disparu pendant le repli (replis trop tardifs ou repli ordonné vers la mort)", b.v("finDisparu")));
                }
            }
        }
        if retreat_refuse > 0 {
            self.find("moyenne", "repli_refuse_par_le_jeu", 0, format!(
                "{retreat_refuse} ordre(s) de repli refusé(s) par le sim sur {} (voir leviers, raison)", retreat_ok + retreat_refuse));
        }
        let ordered: i64 = bil.iter().map(|b| b.v("ordres")).sum();
        if ordered > 0 && self.b.is_some() && retreat_ok == 0 && retreat_refuse == 0 {
            self.find("haute", "repli_sans_levier", 0, format!(
                "{ordered} repli(s) ordonné(s) par le pont mais aucun levier « retreat » vu côté sim : lot perdu ou mod 0.2"));
        }
        self.repli_events = evs;
        self.repli_bilan = bil;
        self.repli_sim = sim;
    }

    // --- registre de cibles virtuelles (observation seule) ---------------------------------
    fn cibles(&mut self) {
        let Some(b) = self.b else { return };
        let t = &b.targets;
        self.target_list = t;
        if t.is_empty() {
            return;
        }
        for (i, x) in t.iter().enumerate() {
            let e = self.target_last.entry((x.equipe, x.id.clone())).or_insert((i, 0));
            *e = (i, e.1 + 1);
        }
        let gone = self.target_last.values().filter(|(i, _)| t[*i].etat.to_lowercase().starts_with("destroy")).count();
        let teams: std::collections::BTreeSet<i64> = self.target_last.keys().map(|k| k.0).collect();
        let (n, nl) = (t.len(), self.target_last.len());
        self.find("info", "cibles_virtuelles", 0, format!(
            "{n} changement(s) d'état, {nl} cible(s) vue(s) sur {} équipe(s), {gone} finissant à « Destroyed » (disparue du relevé, destruction non prouvée)", teams.len()));
    }

    /// Frappes refusées par le pont parce que la cible n'est plus vue, et éclairages automatiques.
    fn vues(&mut self) {
        let Some(b) = self.b else { return };
        let v = &b.sights;
        if v.is_empty() {
            return;
        }
        let refused = v.iter().filter(|x| x.contains('→') && x.contains(": refusé (")).count();
        let starts = v.iter().filter(|x| x.contains("éclairage de la zone") && x.contains("part vue")).count();
        let mut reasons: BTreeMap<&str, i64> = BTreeMap::new();
        for x in v.iter().filter(|x| x.contains("éclairage de la zone") && x.contains(": fin (")) {
            let r = x.rsplit(": fin (").next().unwrap_or("").trim_end_matches(')');
            *reasons.entry(r).or_default() += 1;
        }
        let list: Vec<String> = reasons.iter().map(|(r, n)| format!("{n} {r}")).collect();
        self.find("info", "cibles_perimees", 0, format!(
            "{refused} frappe(s) refusée(s) par le pont (cible plus vue), {starts} éclairage(s) automatique(s) ({})",
            if list.is_empty() { "aucun terminé".to_string() } else { list.join(", ") }));
    }

    pub fn run(&mut self) {
        self.dialogue();
        self.coherence();
        self.style();
        self.tactics();
        self.strategy();
        self.intel_quality();
        self.performance();
        self.economy();
        self.acus();
        self.models();
        self.replis();
        self.cibles();
        self.vues();
        let g = self.g;
        if g.errors > 0 {
            self.find("haute", "erreur_lua", 0, format!("{} erreur(s) Lua du mod", g.errors));
        }
        for l in &g.levers {
            if !lever_ok(l) && !py::truthy(get(l, "quiet")) {
                let arg = py::py_or_empty(get(l, "arg"));
                self.find("info", "levier_refuse", int(l, "tick"), format!("{} {arg} : {}", py::py_str(get(l, "type")), py::py_str(get(l, "why"))));
            }
        }
        if let Some(b) = self.b.filter(|b| b.removed > 0) {
            self.find("info", "promesse_retiree", 0, format!("{} promesse(s) de don retirée(s) par le pont", b.removed));
        }
    }
}

/// `re.split(r'(?<=[.!?;])\s+', text)` : coupe aux espaces qui suivent `. ! ? ;`.
fn split_sentences(t: &str) -> Vec<&str> {
    let (mut out, mut start, mut prev) = (vec![], 0, None::<char>);
    let mut it = t.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if c.is_whitespace() && prev.is_some_and(|p| ".!?;".contains(p)) {
            let mut end = i + c.len_utf8();
            while let Some(&(j, d)) = it.peek() {
                if !d.is_whitespace() {
                    break;
                }
                end = j + d.len_utf8();
                it.next();
            }
            out.push(&t[start..i]);
            start = end;
            prev = Some(' ');
            continue;
        }
        prev = Some(c);
    }
    out.push(&t[start..]);
    out
}

fn parse_repli(body: &str) -> Option<Repli> {
    use std::sync::OnceLock;
    type Rules = Vec<(&'static str, Regex)>;
    static RULES: OnceLock<Rules> = OnceLock::new();
    let rules = RULES.get_or_init(|| {
        vec![
            ("deficit", rx(r"^(?P<nick>.+?) groupe (?P<air>aérien )?(?P<id>\S+) en déficit : R (?P<r>[\d.]+) < seuil (?P<seuil>[\d.]+) \(sortie (?P<sortie>[\d.]+)\), (?P<n>\d+) unités contre ≈ (?P<est>[\d.]+)")),
            ("sorti", rx(r"^(?P<nick>.+?) groupe (?P<air>aérien )?(?P<id>\S+) sorti du déficit")),
            ("fin", rx(r"^(?P<nick>.+?) groupe (?P<air>aérien )?(?P<id>\S+) : fin \((?P<raison>.+)\)$")),
            ("ordre", rx(r"^(?P<nick>.+?) groupe (?P<id>\S+) : repli \((?P<via>[^)]+)\), R (?P<r>[\d.]+) < (?P<seuil>[\d.]+), sortie à (?P<sortie>[\d.]+)")),
            ("formation", rx(r"^(?P<nick>.+?) groupe (?P<air>aérien )?(?P<id>\S+) formé : (?P<n>\d+) unités")),
            ("fusion", rx(r"^(?P<nick>.+?) groupe (?P<air>aérien )?(?P<id>\S+) fusion : (?P<n>\d+) unités \(.*?\), (?P<raison>\d+ unités absorbées)")),
            ("disparition", rx(r"^(?P<nick>.+?) groupe (?P<air>aérien )?(?P<id>\S+) disparu : (?P<n>\d+) unités \(.*?\)(?:, (?P<raison>successeur \S+|sans successeur))?")),
            ("non_repliable", rx(r"^(?P<nick>.+?) groupe (?P<air>aérien )?(?P<id>\S+) non repliable : (?P<raison>.+)$")),
            ("urgent", rx(r"^(?P<nick>.+?) point urgent (?P<raison>(?:émis|sauté) : .+)$")),
            ("general_ordre", rx(r"^(?P<nick>.+?) repli général \((?P<via>[^)]+)\) : (?P<part>\d+) % des unités en déficit")),
            ("general_fin", rx(r"^(?P<nick>.+?) repli général : fin \((?P<raison>.+)\)$")),
        ]
    });
    let mut body = body.trim();
    let mut t = None;
    if let Some(rest) = body.strip_prefix("t=") {
        let n = rest.bytes().take_while(u8::is_ascii_digit).count();
        if n > 0 && rest[n..].starts_with(' ') {
            t = Some(rest[..n].to_string());
            body = rest[n + 1..].trim_start();
        }
    }
    // lignée du groupe en suffixe (`uid=G3 succ=G5 from=G1,G2`, bridge 0.3) : absente des journaux plus anciens
    let mut lineage = vec![];
    while let Some(i) = body.rfind(' ') {
        let Some((k, v)) = body[i + 1..].split_once('=').filter(|(k, _)| ["uid", "succ", "from"].contains(k)) else { break };
        lineage.push((if k == "succ" { "succ" } else if k == "from" { "from" } else { "uid" }, v.to_string()));
        body = body[..i].trim_end();
    }
    for (evt, r) in rules {
        let Some(m) = r.captures(body) else { continue };
        let id = m.name("id").map_or("", |x| x.as_str());
        let air = m.name("air").is_some() || id.to_uppercase().starts_with("CHASSE-") || id.to_uppercase().starts_with("FRAPPE-");
        let nature = if evt.starts_with("general") { "general" } else if *evt == "urgent" { "urgent" } else if air { "air" } else { "terre" };
        let mut fields = vec![];
        if let Some(t) = &t {
            fields.push(("t", t.clone()));
        }
        for k in ["r", "seuil", "sortie", "via", "raison", "part", "n", "est"] {
            if let Some(v) = m.name(k).filter(|v| !v.as_str().is_empty()) {
                fields.push((k, v.as_str().to_string()));
            }
        }
        fields.extend(lineage);
        return Some(Repli { evt: evt.to_string(), nature, nick: m["nick"].to_string(), groupe: id.to_string(), ia: None, fields });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::parse_repli;

    #[test]
    fn group_existence_lines() {
        let f = parse_repli("IA4 (AI: Gong Adaptive) groupe Z3 formé : 12 unités (10, 20)").unwrap();
        assert_eq!((f.evt.as_str(), f.nature, f.groupe.as_str(), f.field("n")), ("formation", "terre", "Z3", Some("12")));
        let m = parse_repli("IA4 groupe aérien CHASSE-Z1 fusion : 8 unités (1, 2), 2 unités absorbées").unwrap();
        assert_eq!((m.evt.as_str(), m.nature, m.field("raison")), ("fusion", "air", Some("2 unités absorbées")));
        let d = parse_repli("t=1300 IA4 groupe FRAPPE-C disparu : 9 unités (3, 4), successeur FRAPPE-N").unwrap();
        assert_eq!((d.evt.as_str(), d.nature, d.field("n"), d.field("t"), d.field("raison")), ("disparition", "air", Some("9"), Some("1300"), Some("successeur FRAPPE-N")));
        let l = parse_repli("t=5 IA4 groupe Z3 disparu : 9 unités (3, 4), successeur Z4 uid=G3 succ=G5").unwrap();
        assert_eq!((l.field("uid"), l.field("succ"), l.field("raison")), (Some("G3"), Some("G5"), Some("successeur Z4")));
        let f = parse_repli("IA4 groupe Z3 : fin (plafond de sécurité) uid=G3").unwrap();
        assert_eq!((f.evt.as_str(), f.field("raison"), f.field("uid")), ("fin", Some("plafond de sécurité"), Some("G3")));
        let n = parse_repli("t=9 IA4 groupe aérien CHASSE-C non repliable : 2 unités libres uid=A4").unwrap();
        assert_eq!((n.evt.as_str(), n.nature, n.field("raison"), n.field("uid")), ("non_repliable", "air", Some("2 unités libres"), Some("A4")));
        let u = parse_repli("t=9 IA4 point urgent sauté : LLM occupé").unwrap();
        assert_eq!((u.evt.as_str(), u.nature, u.field("raison")), ("urgent", "urgent", Some("sauté : LLM occupé")));
        let g = parse_repli("IA4 groupe Z3 disparu : 9 unités (3, 4)").unwrap();
        assert_eq!((g.field("t"), g.field("raison")), (None, None));
    }
}
