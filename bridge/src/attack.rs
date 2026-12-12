//! Group attack (issue #149): the offensive counterpart of `retreat`. Same group unit (`retreat::groups`),
//! same linear Lanchester ratio, same thresholds family. No timers: a group moves through a state machine whose
//! transitions are conditions on the scan; only a safety cap (derived from the estimated travel) remains.
//!
//! ```text
//!   Available --eligible (R_target >= engage, CONFIRM scans)--> Engaged --enemy seen near the group--> Contact
//!   Engaged/Contact --target zone empty (CONFIRM scans)-------> Released   "target cleared"
//!   Engaged/Contact --retreat deficit reached----------------> Released   "handover to retreat"
//!   Engaged/Contact --group gone / no sim ack / cap----------> Released
//! ```
//!
//! Engage threshold (deterministic, bounded): `engage = clamp(retreat_exit, ENGAGE_MIN, ENGAGE_MAX)`, where
//! `retreat_exit = retreat_enter + margin` (see `retreat::thresholds`). A group is never sent where the retreat would
//! fire at once: hysteresis = engage - retreat_enter >= `retreat::MARGIN_MIN`.
//! Safety cap = clamp(2 · steps · STEP_TRAVEL_S, CAP_MIN_S, CAP_MAX_S), `steps` = grid steps to the target.
//! Allied side exact, enemy side structurally blurred only (seen ÷ seen share); no noise is ever added.
//! Kept generic over `retreat::Group` (its `role`), so air and naval can feed their own groups later.

use crate::retreat::{self, Group, Power, Side, Thresholds};
use std::collections::HashMap;

pub const ENGAGE_MIN: f64 = 1.2;
pub const ENGAGE_MAX: f64 = 2.0;
/// estimated travel per grid step (s), basis of the safety cap
pub const STEP_TRAVEL_S: f64 = 120.0;
pub const CAP_MIN_S: f64 = 180.0;
pub const CAP_MAX_S: f64 = 900.0;
pub const CONFIRM: u32 = retreat::CONFIRM;

pub fn engage_threshold(th: Thresholds) -> f64 {
    th.exit.clamp(ENGAGE_MIN, ENGAGE_MAX)
}

pub fn safety_cap(steps: i32) -> f64 {
    (2.0 * steps.max(1) as f64 * STEP_TRAVEL_S).clamp(CAP_MIN_S, CAP_MAX_S)
}

fn steps(a: &str, b: &str) -> i32 {
    match (retreat::grid_pos(a), retreat::grid_pos(b)) {
        (Some((r1, c1)), Some((r2, c2))) => (r1 - r2).abs().max((c1 - c2).abs()),
        _ => 3,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Engaged,
    Contact,
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Phase::Engaged => "en marche",
            Phase::Contact => "au contact",
        }
    }
}

/// Best target of a group: zone, grid steps, estimated enemy there, ratio against it.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub zone: String,
    pub steps: i32,
    pub est: Side,
    pub ratio: f64,
}

/// Enemy zones outside the group's own surroundings; best ratio first, then nearest, then name (deterministic).
pub fn best_target(g: &Group, p: &Power) -> Option<Target> {
    let conf = p.conf.clamp(retreat::CONF_FLOOR, 1.0);
    let mut best: Option<Target> = None;
    let mut names: Vec<&String> = p.zones.keys().collect();
    names.sort();
    for z in names {
        let (_, e) = p.zones[z];
        if e.n <= 0.0 || g.near.iter().any(|n| n == z) {
            continue;
        }
        let mut seen = Side::default();
        for nz in retreat::around(z) {
            if let Some((_, s)) = p.zones.get(nz) {
                seen.n += s.n;
                seen.hp += s.hp;
                seen.dps += s.dps;
            }
        }
        let est = Side { n: seen.n / conf, hp: seen.hp / conf, dps: seen.dps / conf };
        let t = Target { zone: z.clone(), steps: steps(&g.id, z), est, ratio: retreat::ratio(g.own, est) };
        let better = match &best {
            None => true,
            Some(b) => t.ratio > b.ratio + 1e-9 || ((t.ratio - b.ratio).abs() <= 1e-9 && t.steps < b.steps),
        };
        if better {
            best = Some(t);
        }
    }
    best
}

/// What the bridge shows the LLM and logs for a group.
#[derive(Clone, Debug)]
pub struct Eval {
    pub id: String,
    pub role: &'static str,
    pub x: f64,
    pub z: f64,
    pub r: f64,
    pub land: i64,
    pub free: i64,
    pub target: Option<Target>,
    pub engage: f64,
    pub eligible: bool,
    pub phase: Option<Phase>,
    pub streak: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct End {
    pub id: String,
    pub reason: &'static str,
}

#[derive(Debug)]
struct Active {
    id: String,
    role: &'static str,
    x: f64,
    z: f64,
    target: String,
    since: f64,
    cap_s: f64,
    phase: Phase,
    acked: bool,
    waited: u32,
    /// scans in a row without enemy in the target zone
    gone: u32,
}

#[derive(Default)]
pub struct Tracker {
    active: Vec<Active>,
    streak: HashMap<String, u32>,
    /// group the sim refused → free units at that moment: not proposed again until it changes
    blocked: HashMap<String, i64>,
    pub last: Vec<Eval>,
}

impl Tracker {
    /// New scan. `gs` = groups of the same scan as `power`; `th` = retreat thresholds; `retreating` = centres of
    /// groups in retreat deficit or retreat (never attack from there). Returns the attacks to release.
    pub fn update(&mut self, now: f64, gs: &[Group], p: &Power, th: Thresholds, retreating: &[(f64, f64)]) -> Vec<End> {
        let engage = engage_threshold(th);
        let md = retreat::MERGE_DIST * 1.5;
        let mut ends = Vec::new();
        let mut keep: Vec<Active> = Vec::new();
        let mut evals = Vec::new();
        let mut streaks = HashMap::new();
        for g in gs {
            if g.land < retreat::MIN_UNITS {
                continue;
            }
            let act = self.active.iter().position(|a| a.id == g.id || (a.role == g.role && retreat::dist(a.x, a.z, g.x, g.z) < md));
            let mut phase = None;
            if let Some(k) = act {
                let mut a = self.active.remove(k);
                a.x = g.x;
                a.z = g.z;
                let mut reason = None;
                if !a.acked {
                    a.waited += 1;
                    if a.waited >= CONFIRM {
                        reason = Some("sans accusé du sim");
                    }
                } else {
                    if g.seen.n > 0.0 {
                        a.phase = Phase::Contact;
                    }
                    let target_enemy = p.zones.get(&a.target).map_or(0.0, |(_, e)| e.n);
                    a.gone = if target_enemy <= 0.0 && g.seen.n <= 0.0 { a.gone + 1 } else { 0 };
                    let deficit = g.seen.n > 0.0 && g.ratio < th.enter;
                    reason = if deficit {
                        Some("bascule vers le repli")
                    } else if now - a.since >= a.cap_s {
                        Some("plafond de sécurité")
                    } else if a.gone >= CONFIRM {
                        Some(if a.phase == Phase::Contact { "cible détruite" } else { "cible perdue de vue" })
                    } else {
                        None
                    };
                }
                match reason {
                    Some(r) => ends.push(End { id: a.id.clone(), reason: r }),
                    None => {
                        phase = Some(a.phase);
                        keep.push(a);
                    }
                }
            }
            let target = best_target(g, p);
            let retreating_near = retreating.iter().any(|&(x, z)| retreat::dist(x, z, g.x, g.z) < retreat::MERGE_DIST);
            let ok = phase.is_none()
                && g.free >= retreat::MIN_UNITS
                && g.seen.n <= 0.0
                && !retreating_near
                && self.blocked.get(&g.id) != Some(&g.free)
                && target.as_ref().is_some_and(|t| t.ratio >= engage);
            let streak = if ok { self.streak.get(&g.id).copied().unwrap_or(0) + 1 } else { 0 };
            streaks.insert(g.id.clone(), streak);
            evals.push(Eval {
                id: g.id.clone(),
                role: g.role,
                x: g.x,
                z: g.z,
                r: g.r,
                land: g.land,
                free: g.free,
                target,
                engage,
                eligible: ok,
                phase,
                streak,
            });
        }
        for a in std::mem::take(&mut self.active) {
            ends.push(End { id: a.id, reason: "groupe disparu" });
        }
        let sizes: HashMap<String, i64> = evals.iter().map(|e| (e.id.clone(), e.free)).collect();
        self.blocked.retain(|id, f| sizes.get(id) == Some(f));
        self.active = keep;
        self.streak = streaks;
        self.last = evals;
        ends
    }

    /// Groups that may be sent (best ratio first).
    pub fn eligibles(&self) -> Vec<&Eval> {
        let mut v: Vec<&Eval> = self.last.iter().filter(|e| e.eligible && e.phase.is_none()).collect();
        v.sort_by(|a, b| {
            let r = |e: &&Eval| e.target.as_ref().map_or(0.0, |t| t.ratio);
            r(b).partial_cmp(&r(a)).unwrap_or(std::cmp::Ordering::Equal)
        });
        v
    }

    #[cfg(test)]
    pub fn active_count(&self) -> usize {
        self.active.len()
    }

    /// Start the attack of group `id` (or the best eligible one). Err = reason of the refusal.
    pub fn start(&mut self, now: f64, id: Option<&str>) -> Result<Eval, String> {
        let cand = match id {
            Some(id) => self.last.iter().find(|e| e.id.eq_ignore_ascii_case(id)).ok_or_else(|| format!("aucun groupe terrestre de {} unités ou plus nommé {id}", retreat::MIN_UNITS))?,
            None => *self.eligibles().first().ok_or("aucun groupe en état d'attaquer")?,
        };
        if cand.phase.is_some() {
            return Err(format!("le groupe {} attaque déjà", cand.id));
        }
        if !cand.eligible {
            return Err(match &cand.target {
                Some(t) if t.ratio < cand.engage => format!(
                    "le groupe {} est trop faible pour attaquer : rapport {:.2} contre {} (≈ {:.0} ennemis estimés), seuil d'engagement {:.2}",
                    cand.id, t.ratio, t.zone, t.est.n, cand.engage
                ),
                None => format!("aucun ennemi vu à attaquer pour le groupe {}", cand.id),
                _ => format!("le groupe {} ne peut pas attaquer maintenant (au contact, en repli ou refusé par le jeu)", cand.id),
            });
        }
        let e = cand.clone();
        let t = e.target.clone().ok_or("aucune cible")?;
        self.active.push(Active {
            id: e.id.clone(),
            role: e.role,
            x: e.x,
            z: e.z,
            target: t.zone.clone(),
            since: now,
            cap_s: safety_cap(t.steps),
            phase: Phase::Engaged,
            acked: false,
            waited: 0,
            gone: 0,
        });
        if let Some(l) = self.last.iter_mut().find(|l| l.id == e.id) {
            l.phase = Some(Phase::Engaged);
        }
        Ok(e)
    }

    pub fn cap_of(&self, id: &str) -> Option<f64> {
        self.active.iter().find(|a| a.id == id).map(|a| a.cap_s)
    }

    pub fn ack(&mut self, id: &str) {
        if let Some(a) = self.active.iter_mut().find(|a| a.id == id) {
            a.acked = true;
        }
    }

    pub fn refuse(&mut self, id: &str) {
        if let Some(k) = self.active.iter().position(|a| a.id == id) {
            self.active.remove(k);
            if let Some(l) = self.last.iter_mut().find(|l| l.id == id) {
                l.phase = None;
                self.blocked.insert(id.to_string(), l.free);
            }
        }
    }

    /// Groups to send without the LLM: eligible for `CONFIRM` scans.
    pub fn auto_candidates(&self) -> Vec<String> {
        self.eligibles().iter().filter(|e| e.streak >= CONFIRM).map(|e| e.id.clone()).collect()
    }
}

#[cfg(test)]
mod tests;
