//! Virtual targets, step A (issue #114): per-army registries, team view on read, lifecycle state machine.
//!
//! A virtual target is a strategic point of interest on the map, kept for the whole session and shared by the
//! AI of a team. This module only holds the registry and the transitions. Resource commitment, rewards and UI
//! markers come later (steps B and C). No timer: every transition is a condition on what the scan reports.
//!
//! ```text
//!   Suspected --seen--------------> Confirmed --engage--> Engaged --disengage--> Confirmed
//!   Suspected --area seen empty---> Refuted
//!   Confirmed/Engaged --area seen empty------> Destroyed   (CONFIRM scans in a row)
//!   Confirmed/Engaged --area seen, ours------> Taken        (CONFIRM scans in a row)
//!   Suspected/Confirmed/Engaged --abandon----> Abandoned    (decided by LLM or step B, never by a clock)
//! ```
//!
//! Estimated targets (weak points) come from missing intel only; no artificial noise is ever added.
//! The only bound is a safety cap on retained terminal entries (`HISTORY_CAP`).

use std::collections::HashMap;

/// consecutive scans required before a terminal observation is trusted
pub const CONFIRM: u32 = 2;
/// observations of the same kind closer than this are the same target (a site cluster centroid shifts by up to
/// one sim grid cell when structures join or die)
pub const MATCH_DIST: f64 = 90.0;
/// terminal entries kept per team (safety cap; oldest dropped first)
pub const HISTORY_CAP: usize = 200;
pub const PRIO_MIN: u8 = 0;
pub const PRIO_MAX: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// enemy resources to cut or capture
    Eco,
    /// defense point / barrage
    Defense,
    /// blob / aggregate / unit barrage (mobile, matched by blob id)
    Blob,
    /// artillery points, missile launchers
    LongRange,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Suspected,
    Confirmed,
    Engaged,
    Taken,
    Destroyed,
    Abandoned,
    Refuted,
}

impl State {
    pub fn is_active(self) -> bool {
        matches!(self, State::Suspected | State::Confirmed | State::Engaged)
    }
}

/// What the scan says about the place of a target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// target seen there
    Present,
    /// area in vision, nothing there
    Absent,
    /// area in vision and held by the team
    Held,
}

/// Scan entry for a blob seen by the team.
/// Scan entry for a site cluster reported by the sim (`k` = eco, def or lr); None for an unknown category.
pub fn site_obs(k: &str, x: f64, z: f64, value: f64) -> Option<Obs> {
    let kind = match k {
        "eco" => Kind::Eco,
        "def" => Kind::Defense,
        "lr" => Kind::LongRange,
        _ => return None,
    };
    Some(Obs { kind, blob: None, x, z, value, estimated: false, status: Status::Present })
}

pub fn blob_obs(id: u32, x: f64, z: f64, value: f64) -> Obs {
    Obs { kind: Kind::Blob, blob: Some(id), x, z, value, estimated: false, status: Status::Present }
}

/// One scan entry for a team. `estimated` = deduced from incomplete intel (weak point), not seen.
#[derive(Clone, Debug)]
pub struct Obs {
    pub kind: Kind,
    /// blob id for `Kind::Blob`, else None
    pub blob: Option<u32>,
    pub x: f64,
    pub z: f64,
    /// strategic value estimate (mass-equivalent), used later by step B
    pub value: f64,
    pub estimated: bool,
    pub status: Status,
}

#[derive(Clone, Debug)]
pub struct Target {
    pub id: u32,
    pub kind: Kind,
    pub blob: Option<u32>,
    pub x: f64,
    pub z: f64,
    pub value: f64,
    pub state: State,
    pub prio: u8,
    /// consecutive scans reporting the pending terminal status
    streak: u32,
    pending: Option<Status>,
}

#[derive(Default)]
pub struct Registry {
    next: u32,
    targets: Vec<Target>,
}

fn dist(ax: f64, az: f64, bx: f64, bz: f64) -> f64 {
    ((ax - bx).powi(2) + (az - bz).powi(2)).sqrt()
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, id: u32) -> Option<&Target> {
        self.targets.iter().find(|t| t.id == id)
    }

    /// Active targets (Suspected, Confirmed, Engaged), highest priority first, then id.
    pub fn active(&self) -> Vec<&Target> {
        let mut v: Vec<&Target> = self.targets.iter().filter(|t| t.state.is_active()).collect();
        v.sort_by(|a, b| b.prio.cmp(&a.prio).then(a.id.cmp(&b.id)));
        v
    }

    fn find(&self, o: &Obs) -> Option<usize> {
        let mut best: Option<(usize, f64)> = None;
        for (i, t) in self.targets.iter().enumerate() {
            if !t.state.is_active() || t.kind != o.kind {
                continue;
            }
            if o.kind == Kind::Blob {
                if t.blob == o.blob && o.blob.is_some() {
                    return Some(i);
                }
                continue;
            }
            let d = dist(t.x, t.z, o.x, o.z);
            if d <= MATCH_DIST && best.map_or(true, |(_, bd)| d < bd) {
                best = Some((i, d));
            }
        }
        best.map(|(i, _)| i)
    }

    /// Feeds one scan. Returns the ids whose state changed (created or moved to another state).
    pub fn observe(&mut self, scan: &[Obs]) -> Vec<u32> {
        let mut changed = Vec::new();
        for o in scan {
            match self.find(o) {
                None => {
                    // an Absent/Held observation with no target is noise: nothing to create
                    if o.status != Status::Present {
                        continue;
                    }
                    self.next += 1;
                    let state = if o.estimated { State::Suspected } else { State::Confirmed };
                    self.targets.push(Target {
                        id: self.next,
                        kind: o.kind,
                        blob: o.blob,
                        x: o.x,
                        z: o.z,
                        value: o.value,
                        state,
                        prio: PRIO_MIN,
                        streak: 0,
                        pending: None,
                    });
                    changed.push(self.next);
                }
                Some(i) => {
                    let t = &mut self.targets[i];
                    match o.status {
                        Status::Present => {
                            t.pending = None;
                            t.streak = 0;
                            t.value = o.value;
                            if t.kind == Kind::Blob || !o.estimated {
                                t.x = o.x;
                                t.z = o.z;
                            }
                            if t.state == State::Suspected && !o.estimated {
                                t.state = State::Confirmed;
                                changed.push(t.id);
                            }
                        }
                        s => {
                            if t.pending == Some(s) {
                                t.streak += 1;
                            } else {
                                t.pending = Some(s);
                                t.streak = 1;
                            }
                            // a suspicion is refuted at once by one clear look; a seen target needs CONFIRM scans
                            let need = if t.state == State::Suspected { 1 } else { CONFIRM };
                            if t.streak >= need {
                                t.state = match (t.state, s) {
                                    (State::Suspected, _) => State::Refuted,
                                    (_, Status::Held) => State::Taken,
                                    _ => State::Destroyed,
                                };
                                changed.push(t.id);
                            }
                        }
                    }
                }
            }
        }
        self.trim();
        changed
    }

    /// `Absent` entries for active targets that the scan no longer lists: blobs by id, sites by proximity.
    /// A site leaves the sim report only when the destruction of its structures was seen.
    pub fn missing(&self, scan: &[Obs]) -> Vec<Obs> {
        self.targets
            .iter()
            .filter(|t| t.state.is_active())
            .filter(|t| {
                !scan.iter().any(|o| {
                    o.kind == t.kind
                        && if t.kind == Kind::Blob { o.blob == t.blob } else { dist(o.x, o.z, t.x, t.z) <= MATCH_DIST }
                })
            })
            .map(|t| Obs { status: Status::Absent, estimated: false, value: t.value, x: t.x, z: t.z, kind: t.kind, blob: t.blob })
            .collect()
    }

    pub fn set_priority(&mut self, id: u32, prio: u8) -> Result<(), String> {
        let t = self.targets.iter_mut().find(|t| t.id == id && t.state.is_active()).ok_or("unknown or closed target")?;
        t.prio = prio.clamp(PRIO_MIN, PRIO_MAX);
        Ok(())
    }

    /// Confirmed -> Engaged (step B calls this when resources are committed).
    pub fn engage(&mut self, id: u32) -> Result<(), String> {
        let t = self.targets.iter_mut().find(|t| t.id == id).ok_or("unknown target")?;
        match t.state {
            State::Confirmed | State::Engaged => {
                t.state = State::Engaged;
                Ok(())
            }
            State::Suspected => Err("a suspected target cannot be engaged: confirm it first".into()),
            _ => Err("target already closed".into()),
        }
    }

    /// Engaged -> Confirmed (no more resources assigned).
    pub fn disengage(&mut self, id: u32) {
        if let Some(t) = self.targets.iter_mut().find(|t| t.id == id) {
            if t.state == State::Engaged {
                t.state = State::Confirmed;
            }
        }
    }

    pub fn abandon(&mut self, id: u32) -> Result<(), String> {
        let t = self.targets.iter_mut().find(|t| t.id == id && t.state.is_active()).ok_or("unknown or closed target")?;
        t.state = State::Abandoned;
        self.trim();
        Ok(())
    }

    fn trim(&mut self) {
        let closed = self.targets.iter().filter(|t| !t.state.is_active()).count();
        let mut drop = closed.saturating_sub(HISTORY_CAP);
        if drop > 0 {
            self.targets.retain(|t| {
                if drop > 0 && !t.state.is_active() {
                    drop -= 1;
                    false
                } else {
                    true
                }
            });
        }
    }
}

/// Blobs and sites seen by two allies are the same target when closer than this (blobs move: wider).
pub const VIEW_MERGE_DIST: f64 = 120.0;

/// One target of a team view (merged from the registries of the current allies).
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub kind: Kind,
    pub x: f64,
    pub z: f64,
    pub value: f64,
    pub state: State,
    pub prio: u8,
}

fn rank(s: State) -> u8 {
    match s {
        State::Engaged => 2,
        State::Confirmed => 1,
        _ => 0,
    }
}

/// Most markers shown per alliance (blobs already have their own markers in the sim).
pub const MARKS_MAX: usize = 8;

/// Marker list of a team view: (x, z, text), sites only, `?` before an estimated target, at most `MARKS_MAX`.
pub fn marks(view: &[View]) -> Vec<(i64, i64, String)> {
    view.iter()
        .filter(|v| v.kind != Kind::Blob)
        .take(MARKS_MAX)
        .map(|v| {
            let label = match v.kind {
                Kind::Eco => "Eco",
                Kind::Defense => "Def",
                Kind::LongRange => "Longue p.",
                Kind::Blob => "Blob",
            };
            let q = if v.state == State::Suspected { "?" } else { "" };
            (v.x.round() as i64, v.z.round() as i64, format!("{q}{label} {}k", (v.value / 1000.0).round() as i64))
        })
        .collect()
}

/// One registry per observing army. The team view is computed on read from the CURRENT allies, so dynamic
/// alliances need no persisted team key: when an alliance changes, the next view changes with it.
#[derive(Default)]
pub struct Tracker {
    armies: HashMap<i64, Registry>,
}

impl Tracker {
    pub fn army(&mut self, army: i64) -> &mut Registry {
        self.armies.entry(army).or_default()
    }

    pub fn reset(&mut self) {
        self.armies.clear();
    }

    /// Active targets of `army` and of its current `allies`, merged by kind and proximity, best first
    /// (priority, then state, then value, then position: fully deterministic).
    pub fn team_view(&self, army: i64, allies: &[i64]) -> Vec<View> {
        let mut ids: Vec<i64> = allies.iter().copied().chain(std::iter::once(army)).collect();
        ids.sort_unstable();
        ids.dedup();
        let mut out: Vec<View> = Vec::new();
        for a in ids {
            let Some(reg) = self.armies.get(&a) else { continue };
            for t in reg.targets.iter().filter(|t| t.state.is_active()) {
                match out.iter_mut().find(|v| v.kind == t.kind && dist(v.x, v.z, t.x, t.z) <= VIEW_MERGE_DIST) {
                    Some(v) => {
                        if rank(t.state) > rank(v.state) {
                            v.state = t.state;
                            v.x = t.x;
                            v.z = t.z;
                        }
                        v.prio = v.prio.max(t.prio);
                        v.value = v.value.max(t.value);
                    }
                    None => out.push(View { kind: t.kind, x: t.x, z: t.z, value: t.value, state: t.state, prio: t.prio }),
                }
            }
        }
        out.sort_by(|a, b| {
            b.prio
                .cmp(&a.prio)
                .then(rank(b.state).cmp(&rank(a.state)))
                .then(b.value.partial_cmp(&a.value).unwrap_or(std::cmp::Ordering::Equal))
                .then(a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
                .then(a.z.partial_cmp(&b.z).unwrap_or(std::cmp::Ordering::Equal))
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(kind: Kind, x: f64, z: f64, est: bool, st: Status) -> Obs {
        Obs { kind, blob: None, x, z, value: 100.0, estimated: est, status: st }
    }

    #[test]
    fn seen_target_is_confirmed_and_persists() {
        let mut r = Registry::new();
        r.observe(&[obs(Kind::Eco, 100.0, 100.0, false, Status::Present)]);
        r.observe(&[]); // out of vision: nothing says it is gone
        assert_eq!(r.active().len(), 1);
        assert_eq!(r.active()[0].state, State::Confirmed);
    }

    #[test]
    fn suspected_then_confirmed_without_duplicate() {
        let mut r = Registry::new();
        r.observe(&[obs(Kind::Eco, 100.0, 100.0, true, Status::Present)]);
        assert_eq!(r.get(1).unwrap().state, State::Suspected);
        r.observe(&[obs(Kind::Eco, 110.0, 105.0, false, Status::Present)]);
        assert_eq!(r.active().len(), 1);
        assert_eq!(r.get(1).unwrap().state, State::Confirmed);
        assert_eq!(r.get(1).unwrap().x, 110.0);
    }

    #[test]
    fn suspicion_refuted_by_one_clear_look() {
        let mut r = Registry::new();
        r.observe(&[obs(Kind::LongRange, 50.0, 50.0, true, Status::Present)]);
        r.observe(&[obs(Kind::LongRange, 50.0, 50.0, true, Status::Absent)]);
        assert_eq!(r.get(1).unwrap().state, State::Refuted);
        assert!(r.active().is_empty());
    }

    #[test]
    fn destroyed_needs_confirm_scans_in_a_row() {
        let mut r = Registry::new();
        r.observe(&[obs(Kind::Defense, 0.0, 0.0, false, Status::Present)]);
        r.observe(&[obs(Kind::Defense, 0.0, 0.0, false, Status::Absent)]);
        assert_eq!(r.get(1).unwrap().state, State::Confirmed);
        // a sighting resets the streak
        r.observe(&[obs(Kind::Defense, 0.0, 0.0, false, Status::Present)]);
        r.observe(&[obs(Kind::Defense, 0.0, 0.0, false, Status::Absent)]);
        assert_eq!(r.get(1).unwrap().state, State::Confirmed);
        r.observe(&[obs(Kind::Defense, 0.0, 0.0, false, Status::Absent)]);
        assert_eq!(r.get(1).unwrap().state, State::Destroyed);
    }

    #[test]
    fn held_area_means_taken() {
        let mut r = Registry::new();
        r.observe(&[obs(Kind::Eco, 0.0, 0.0, false, Status::Present)]);
        r.engage(1).unwrap();
        for _ in 0..CONFIRM {
            r.observe(&[obs(Kind::Eco, 0.0, 0.0, false, Status::Held)]);
        }
        assert_eq!(r.get(1).unwrap().state, State::Taken);
    }

    #[test]
    fn blob_matched_by_id_and_follows_movement() {
        let mut r = Registry::new();
        let mut o = obs(Kind::Blob, 0.0, 0.0, false, Status::Present);
        o.blob = Some(7);
        r.observe(&[o.clone()]);
        o.x = 500.0; // far beyond MATCH_DIST
        r.observe(&[o]);
        assert_eq!(r.active().len(), 1);
        assert_eq!(r.get(1).unwrap().x, 500.0);
    }

    #[test]
    fn missing_blob_closes_after_confirm_scans() {
        let mut r = Registry::new();
        r.observe(&[blob_obs(7, 0.0, 0.0, 50.0)]);
        for _ in 0..CONFIRM {
            let m = r.missing(&[]);
            assert_eq!(m.len(), 1);
            r.observe(&m);
        }
        assert_eq!(r.get(1).unwrap().state, State::Destroyed);
        assert!(r.missing(&[]).is_empty());
    }

    #[test]
    fn site_cluster_shift_is_same_target_and_missing_site_closes() {
        let mut r = Registry::new();
        r.observe(&[site_obs("eco", 100.0, 100.0, 300.0).unwrap()]);
        r.observe(&[site_obs("eco", 150.0, 120.0, 450.0).unwrap()]); // centroid moved, one more structure
        assert_eq!(r.active().len(), 1);
        assert!(site_obs("zzz", 0.0, 0.0, 1.0).is_none());
        for _ in 0..CONFIRM {
            let m = r.missing(&[]);
            assert_eq!(m.len(), 1);
            r.observe(&m);
        }
        assert_eq!(r.get(1).unwrap().state, State::Destroyed);
    }

    #[test]
    fn engage_rules_and_abandon() {
        let mut r = Registry::new();
        r.observe(&[obs(Kind::Eco, 0.0, 0.0, true, Status::Present)]);
        assert!(r.engage(1).is_err());
        r.observe(&[obs(Kind::Eco, 0.0, 0.0, false, Status::Present)]);
        r.engage(1).unwrap();
        r.disengage(1);
        assert_eq!(r.get(1).unwrap().state, State::Confirmed);
        r.abandon(1).unwrap();
        assert_eq!(r.get(1).unwrap().state, State::Abandoned);
        assert!(r.engage(1).is_err());
    }

    #[test]
    fn priority_bounded_and_sorted() {
        let mut r = Registry::new();
        r.observe(&[obs(Kind::Eco, 0.0, 0.0, false, Status::Present), obs(Kind::Defense, 900.0, 900.0, false, Status::Present)]);
        r.set_priority(2, 9).unwrap();
        assert_eq!(r.get(2).unwrap().prio, PRIO_MAX);
        assert_eq!(r.active()[0].id, 2);
    }

    #[test]
    fn team_view_merges_allies_and_follows_alliance_changes() {
        let mut t = Tracker::default();
        let mut b = blob_obs(1, 100.0, 100.0, 50.0);
        t.army(1).observe(&[b.clone()]);
        b.blob = Some(9); // same blob, other army numbering, slightly moved
        b.x = 130.0;
        t.army(2).observe(&[b]);
        t.army(3).observe(&[blob_obs(4, 900.0, 900.0, 10.0)]);
        // 1 and 2 allied: one merged target; 3 is not ours
        assert_eq!(t.team_view(1, &[2]).len(), 1);
        assert_eq!(t.team_view(2, &[1]).len(), 1);
        // alliance changes: 3 joins, 2 leaves
        assert_eq!(t.team_view(1, &[3]).len(), 2);
        assert_eq!(t.team_view(1, &[]).len(), 1);
    }

    #[test]
    fn team_view_takes_best_state_and_is_ordered() {
        let mut t = Tracker::default();
        t.army(1).observe(&[obs(Kind::Eco, 0.0, 0.0, true, Status::Present)]);
        t.army(2).observe(&[obs(Kind::Eco, 10.0, 0.0, false, Status::Present)]);
        t.army(1).observe(&[obs(Kind::Defense, 500.0, 500.0, false, Status::Present)]);
        t.army(1).set_priority(2, 3).unwrap();
        let v = t.team_view(1, &[2]);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].kind, Kind::Defense); // priority first
        assert_eq!(v[1].state, State::Confirmed); // seen by an ally beats suspected
    }

    #[test]
    fn marks_skip_blobs_mark_suspected_and_cap() {
        let mut t = Tracker::default();
        let mut scan = vec![blob_obs(1, 0.0, 0.0, 9000.0), obs(Kind::Eco, 500.0, 500.0, true, Status::Present)];
        for k in 0..10 {
            scan.push(site_obs("def", 1000.0 + 200.0 * k as f64, 0.0, 2000.0).unwrap());
        }
        t.army(1).observe(&scan);
        let m = marks(&t.team_view(1, &[]));
        assert_eq!(m.len(), MARKS_MAX);
        assert!(m.iter().all(|(_, _, s)| !s.starts_with("Blob")));
        let eco = marks(&Tracker::default().team_view(1, &[]));
        assert!(eco.is_empty());
        let mut t2 = Tracker::default();
        t2.army(1).observe(&[obs(Kind::Eco, 500.0, 500.0, true, Status::Present)]);
        assert_eq!(marks(&t2.team_view(1, &[]))[0].2, "?Eco 0k");
    }

    #[test]
    fn history_is_capped() {
        let mut r = Registry::new();
        for i in 0..(HISTORY_CAP + 20) {
            let x = i as f64 * 1000.0;
            r.observe(&[obs(Kind::Eco, x, 0.0, false, Status::Present)]);
            r.abandon(r.next).unwrap();
        }
        assert_eq!(r.targets.len(), HISTORY_CAP);
    }
}
