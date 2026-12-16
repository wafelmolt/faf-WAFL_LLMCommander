//! Zone safety and ACU refuge choice (root of the 0.4 sub-project "ACU refuge + great plan", issue #114).
//!
//! Pure functions, no I/O, no clock, no randomness: every number comes from what the sim reports, so the whole
//! module is testable off game and without an LLM. Nothing here is wired yet (step 1 of the draft): the sim does
//! not report defenses by type, shields or walls yet, and the Coop Patch does not read a refuge yet.
//!
//! Model, in mass-equivalent value (the unit the sim already uses for threat):
//!
//! ```text
//!   enemy_c  = now_c + ETA_WEIGHT * incoming_c                      c in { land, air, naval }
//!   hold_c   = mobile_c + defense_c * (1 + WALL_GAIN * wall_ratio) + shield_share_c
//!   safety   = min over the classes with enemy_c > 0 of hold_c / enemy_c      (weakest link; no enemy => SAFE_MAX)
//! ```
//!
//! The weakest-link rule is what weighs a turret by the kind of threat: a place with plenty of ground defense and
//! no anti-air is unsafe against a bomber raid, however strong it looks against tanks. `wall_ratio` (walls value
//! over defense value, capped at 1) multiplies the defenders' staying power, which matters with DarkLegacy where
//! walls boost structure health. A shield adds its value, shared between the classes in proportion to the enemy.
//!
//! The refuge of an ACU is the nearest candidate (base, allied base, allied point of interest) that is safe
//! enough and clearly safer than where the ACU is. Entry and exit thresholds differ (hysteresis, not a timer).

/// weight of enemies that are not there yet but can be within the danger horizon
pub const ETA_WEIGHT: f64 = 0.5;
/// staying-power bonus of defenses behind walls, at `wall_ratio` = 1 (starting value, to calibrate)
pub const WALL_GAIN: f64 = 0.5;
/// share of a shield's value that counts as holding power (starting value, to calibrate)
pub const SHIELD_GAIN: f64 = 0.5;
/// safety reported when no enemy is in or heading to the place (also the cap of any ratio)
pub const SAFE_MAX: f64 = 10.0;
/// a place is a refuge from this ratio (holding power 1.5x the enemy's)
pub const SAFE_ENTER: f64 = 1.5;
/// a chosen refuge is kept until its ratio falls under this (hysteresis)
pub const SAFE_EXIT: f64 = 1.1;
/// a candidate must beat the current place by this factor to be worth moving to
pub const IMPROVE: f64 = 1.25;
/// a refuge farther than this in travel time is no refuge: the ACU would die on the way or cross the map
/// (game 28278151: median 40-170 s, up to 275 s, for an ACU at 1.7 units/s)
pub const MAX_ETA_S: f64 = 90.0;

/// Per threat class: land, air, naval (sub-surface counts as naval).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ByClass {
    pub land: f64,
    pub air: f64,
    pub naval: f64,
}

impl ByClass {
    fn total(&self) -> f64 {
        self.land + self.air + self.naval
    }
    fn zip(&self, o: &ByClass, f: impl Fn(f64, f64) -> f64) -> ByClass {
        ByClass { land: f(self.land, o.land), air: f(self.air, o.air), naval: f(self.naval, o.naval) }
    }
}

/// What the sim reports about one place (a base, an allied base or a point of interest).
#[derive(Clone, Copy, Debug, Default)]
pub struct Place {
    /// enemies in range now
    pub enemy_now: ByClass,
    /// enemies that can be there within the danger horizon (heading to the place)
    pub enemy_incoming: ByClass,
    /// allied mobile combat value present
    pub mobile: ByClass,
    /// allied defense structures, by the class of threat they answer
    pub defense: ByClass,
    /// value of shields covering the place
    pub shield: f64,
    /// value of walls covering the place
    pub wall: f64,
}

impl Place {
    /// From a sim POI entry (`danger.cl` / `danger.ci` = enemy mass by class now / incoming, `def` = allied
    /// defenses l/a/n, shield s, walls w). None when the entry carries no `def` (not a base or an advanced post).
    /// `mob` = allied mobile combat value near the place by class (l/a/n), 0 when absent.
    pub fn from_poi(e: &serde_json::Value) -> Option<Place> {
        let d = e.get("def")?;
        let cls = |v: &serde_json::Value| ByClass {
            land: v["land"].as_f64().unwrap_or(0.0),
            air: v["air"].as_f64().unwrap_or(0.0),
            naval: v["naval"].as_f64().unwrap_or(0.0),
        };
        Some(Place {
            enemy_now: cls(&e["danger"]["cl"]),
            enemy_incoming: cls(&e["danger"]["ci"]),
            mobile: e.get("mob").map(|m| ByClass { land: m["l"].as_f64().unwrap_or(0.0), air: m["a"].as_f64().unwrap_or(0.0), naval: m["n"].as_f64().unwrap_or(0.0) }).unwrap_or_default(),
            defense: ByClass { land: d["l"].as_f64().unwrap_or(0.0), air: d["a"].as_f64().unwrap_or(0.0), naval: d["n"].as_f64().unwrap_or(0.0) },
            shield: d["s"].as_f64().unwrap_or(0.0),
            wall: d["w"].as_f64().unwrap_or(0.0),
        })
    }
}

/// Safety ratio of a place: holding power over the weakest-covered enemy class. `SAFE_MAX` with no enemy.
pub fn safety(p: &Place) -> f64 {
    let enemy = p.enemy_now.zip(&p.enemy_incoming, |n, i| n + ETA_WEIGHT * i);
    let total = enemy.total();
    if total <= 0.0 {
        return SAFE_MAX;
    }
    let def_total = p.defense.total();
    let wall_ratio = if def_total > 0.0 { (p.wall / def_total).min(1.0) } else { 0.0 };
    let wall_mult = 1.0 + WALL_GAIN * wall_ratio;
    let mut worst = SAFE_MAX;
    for (e, m, d) in [(enemy.land, p.mobile.land, p.defense.land), (enemy.air, p.mobile.air, p.defense.air), (enemy.naval, p.mobile.naval, p.defense.naval)] {
        if e <= 0.0 {
            continue;
        }
        let hold = m + d * wall_mult + SHIELD_GAIN * p.shield * e / total;
        worst = worst.min(hold / e);
    }
    worst
}

/// A place the ACU could retreat to.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub id: u32,
    pub x: f64,
    pub z: f64,
    pub place: Place,
}

/// The chosen refuge.
#[derive(Clone, Debug, PartialEq)]
pub struct Refuge {
    pub id: u32,
    pub safety: f64,
    /// travel time at the ACU's speed, seconds
    pub eta_s: f64,
}

fn dist(ax: f64, az: f64, bx: f64, bz: f64) -> f64 {
    ((ax - bx).powi(2) + (az - bz).powi(2)).sqrt()
}

/// Refuge for an ACU at (`x`, `z`) in `here` (its current place), moving at `speed`.
/// `current` is the refuge chosen at the previous call, kept while it is still safe (hysteresis).
/// Returns None when the ACU should stay: nothing is clearly safer than where it is.
pub fn choose_refuge(x: f64, z: f64, speed: f64, here: &Place, cands: &[Candidate], current: Option<u32>) -> Option<Refuge> {
    if speed <= 0.0 {
        return None;
    }
    let here_s = safety(here);
    // a place that already holds is not a reason to move
    if here_s >= SAFE_ENTER {
        return None;
    }
    let eval = |c: &Candidate| Refuge { id: c.id, safety: safety(&c.place), eta_s: dist(x, z, c.x, c.z) / speed };
    // keep the previous refuge while it holds
    if let Some(id) = current {
        if let Some(c) = cands.iter().find(|c| c.id == id) {
            let r = eval(c);
            if r.safety >= SAFE_EXIT && r.safety >= here_s && r.eta_s <= MAX_ETA_S {
                return Some(r);
            }
        }
    }
    let mut scored: Vec<Refuge> = cands.iter().map(eval).filter(|r| r.safety > here_s * IMPROVE && r.eta_s <= MAX_ETA_S).collect();
    // nearest in time among the safe ones, ties on safety
    if let Some(best) = scored
        .iter()
        .filter(|r| r.safety >= SAFE_ENTER)
        .min_by(|a, b| a.eta_s.total_cmp(&b.eta_s).then(b.safety.total_cmp(&a.safety)))
    {
        return Some(best.clone());
    }
    // none is safe enough: the least bad one, if it is clearly better than staying
    scored.sort_by(|a, b| b.safety.total_cmp(&a.safety).then(a.eta_s.total_cmp(&b.eta_s)));
    scored.into_iter().next()
}

/// Radius within which a base or post defends a point (same as `DEF_RADIUS` in the sim).
pub const DEF_RADIUS: f64 = 45.0;

/// Stable id of a place from its position (8-unit cells).
pub fn place_id(x: f64, z: f64) -> u32 {
    (((x / 8.0).floor().max(0.0) as u32) << 12) | ((z / 8.0).floor().max(0.0) as u32 & 0xfff)
}

/// Refuge of the ACU of `army` from the team POI list of the sim state (`poi.team`).
/// Candidates are the team entries that carry `def` (bases and advanced posts). The ACU's own place is its
/// danger plus the defenses of the candidate within `DEF_RADIUS` (none in the open).
/// Returns the refuge and its position, or None (stay, or no ACU in the list).
pub fn plan(team: &[serde_json::Value], army: i64, default_speed: f64, current: Option<u32>) -> Option<(Refuge, f64, f64)> {
    let acu = team.iter().find(|e| e["k"] == "acu" && e["o"].as_i64() == Some(army))?;
    let (ax, az) = (acu["x"].as_f64()?, acu["z"].as_f64()?);
    // real speed of the ACU when the sim reports it (`spd`), else the caller's default
    let speed = acu["spd"].as_f64().filter(|s| *s > 0.0).unwrap_or(default_speed);
    let mut cands = Vec::new();
    let mut here = Place::from_poi(&serde_json::json!({ "danger": acu["danger"], "def": {} }))?;
    let mut near = f64::MAX;
    for e in team {
        let (Some(x), Some(z), Some(place)) = (e["x"].as_f64(), e["z"].as_f64(), Place::from_poi(e)) else { continue };
        let d = dist(ax, az, x, z);
        if d <= DEF_RADIUS && d < near {
            near = d;
            here = Place { enemy_now: here.enemy_now, enemy_incoming: here.enemy_incoming, ..place };
        }
        cands.push(Candidate { id: place_id(x, z), x, z, place });
    }
    let r = choose_refuge(ax, az, speed, &here, &cands, current)?;
    let c = cands.iter().find(|c| c.id == r.id)?;
    Some((r, c.x, c.z))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(land: f64, air: f64, naval: f64) -> ByClass {
        ByClass { land, air, naval }
    }

    #[test]
    fn no_enemy_is_safe() {
        assert_eq!(safety(&Place::default()), SAFE_MAX);
    }

    #[test]
    fn weakest_class_decides() {
        // plenty of ground defense, no anti-air: a bomber raid makes the place unsafe
        let p = Place { enemy_now: c(0.0, 1000.0, 0.0), defense: c(9000.0, 0.0, 0.0), ..Default::default() };
        assert!(safety(&p) < 0.1);
        let p = Place { defense: c(9000.0, 1500.0, 0.0), ..p };
        assert!(safety(&p) >= SAFE_ENTER, "with anti-air it holds");
    }

    #[test]
    fn walls_shields_and_incoming_enemies() {
        let base = Place { enemy_now: c(1000.0, 0.0, 0.0), defense: c(1200.0, 0.0, 0.0), ..Default::default() };
        let s0 = safety(&base);
        assert!((s0 - 1.2).abs() < 1e-9);
        assert!(safety(&Place { wall: 1200.0, ..base }) > s0, "walls raise it");
        assert!(safety(&Place { wall: 1e9, ..base }) <= 1200.0 * 1.5 / 1000.0 + 1e-9, "wall bonus is capped");
        assert!(safety(&Place { shield: 1000.0, ..base }) > s0, "a shield raises it");
        assert!(safety(&Place { enemy_incoming: c(1000.0, 0.0, 0.0), ..base }) < s0, "incoming enemies lower it");
    }

    #[test]
    fn mobile_allies_count_per_class() {
        let p = Place { enemy_now: c(1000.0, 0.0, 0.0), mobile: c(2000.0, 0.0, 0.0), ..Default::default() };
        assert!((safety(&p) - 2.0).abs() < 1e-9);
        let p = Place { mobile: c(0.0, 2000.0, 0.0), ..p };
        assert!(safety(&p) < 0.01, "air units do not hold against land enemies");
    }

    #[test]
    fn place_from_poi_entry() {
        let e = serde_json::json!({"k":"base","danger":{"cl":{"land":1000},"ci":{"air":400}},"def":{"l":1200,"a":0,"n":0,"s":300,"w":600}});
        let p = Place::from_poi(&e).unwrap();
        assert_eq!(p.enemy_now.land, 1000.0);
        assert_eq!(p.enemy_incoming.air, 400.0);
        assert_eq!((p.defense.land, p.shield, p.wall), (1200.0, 300.0, 600.0));
        assert!(safety(&p) < 1.0, "incoming air raid with no anti-air");
        assert!(Place::from_poi(&serde_json::json!({"k":"acu","danger":{}})).is_none());
    }

    #[test]
    fn plan_moves_a_besieged_acu_to_a_safer_allied_base() {
        let team = serde_json::json!([
            {"k":"acu","o":1,"x":100,"z":100,"danger":{"cl":{"land":5000},"ci":{}}},
            {"k":"base","o":1,"x":110,"z":100,"danger":{"cl":{"land":5000},"ci":{}},"def":{"l":800,"a":0,"n":0,"s":0,"w":0}},
            {"k":"base","o":3,"x":230,"z":100,"danger":{"cl":{},"ci":{}},"def":{"l":2000,"a":500,"n":0,"s":0,"w":0}},
        ]);
        let team = team.as_array().unwrap();
        let (r, x, z) = plan(team, 1, 1.7, None).unwrap();
        assert_eq!((x, z), (230.0, 100.0), "the allied base, not the one the ACU is in");
        assert!(r.safety >= SAFE_ENTER && (r.eta_s - 130.0 / 1.7).abs() < 1e-6);
        // no danger around: stays
        // allied mobile forces at the other base count, and the ACU's own speed is used
        let team2 = serde_json::json!([
            {"k":"acu","o":1,"x":100,"z":100,"spd":3.4,"danger":{"cl":{"land":5000},"ci":{}}},
            {"k":"base","o":3,"x":230,"z":100,"danger":{"cl":{},"ci":{}},"def":{"l":0},"mob":{"l":4000,"a":0,"n":0}},
        ]);
        let (r, _, _) = plan(team2.as_array().unwrap(), 1, 1.7, None).unwrap();
        assert!((r.eta_s - 130.0 / 3.4).abs() < 1e-6, "reported speed wins");
        let calm = serde_json::json!([{"k":"acu","o":1,"x":100,"z":100,"danger":{}},{"k":"base","o":1,"x":110,"z":100,"danger":{},"def":{"l":800}}]);
        assert!(plan(calm.as_array().unwrap(), 1, 1.7, None).is_none());
        // another army's ACU is not ours
        assert!(plan(team, 2, 1.7, None).is_none());
    }

    fn cand(id: u32, x: f64, z: f64, hold: f64) -> Candidate {
        Candidate { id, x, z, place: Place { enemy_now: c(1000.0, 0.0, 0.0), defense: c(hold, 0.0, 0.0), ..Default::default() } }
    }

    #[test]
    fn besieged_acu_leaves_a_base_that_is_not_safe_for_a_nearer_safe_one() {
        let here = Place { enemy_now: c(5000.0, 0.0, 0.0), defense: c(2000.0, 0.0, 0.0), ..Default::default() }; // 0.4
        let far_safe = cand(1, 150.0, 0.0, 3000.0); // 3.0, 150 away
        let near_safe = cand(2, 60.0, 0.0, 2000.0); // 2.0, 60 away
        let near_unsafe = cand(3, 20.0, 0.0, 800.0); // 0.8
        let r = choose_refuge(0.0, 0.0, 1.7, &here, &[far_safe, near_safe, near_unsafe], None).unwrap();
        assert_eq!(r.id, 2, "the nearest safe one, not the nearest one, not the safest one");
        assert!((r.eta_s - 60.0 / 1.7).abs() < 1e-9);
    }

    #[test]
    fn too_far_or_already_safe_means_stay() {
        let here = Place { enemy_now: c(5000.0, 0.0, 0.0), defense: c(2000.0, 0.0, 0.0), ..Default::default() }; // 0.4
        // 400 away at 1.7 = 235 s: out of reach
        assert_eq!(choose_refuge(0.0, 0.0, 1.7, &here, &[cand(1, 400.0, 0.0, 9000.0)], None), None);
        // 100 away = 59 s: fine
        assert!(choose_refuge(0.0, 0.0, 1.7, &here, &[cand(1, 100.0, 0.0, 9000.0)], None).is_some());
        // the ACU's place holds (ratio 2): stay whatever the candidates
        let safe = Place { enemy_now: c(1000.0, 0.0, 0.0), defense: c(2000.0, 0.0, 0.0), ..Default::default() };
        assert_eq!(choose_refuge(0.0, 0.0, 1.7, &safe, &[cand(1, 10.0, 0.0, 9000.0)], None), None);
    }

    #[test]
    fn stays_when_nothing_is_clearly_better() {
        let here = Place { enemy_now: c(1000.0, 0.0, 0.0), defense: c(1200.0, 0.0, 0.0), ..Default::default() }; // 1.2
        assert_eq!(choose_refuge(0.0, 0.0, 1.7, &here, &[cand(1, 50.0, 0.0, 1400.0)], None), None, "1.4 < 1.2 x 1.25");
        assert_eq!(choose_refuge(0.0, 0.0, 0.0, &here, &[cand(1, 50.0, 0.0, 9000.0)], None), None, "cannot move");
    }

    #[test]
    fn least_bad_when_none_is_safe_and_hysteresis_keeps_the_choice() {
        let here = Place { enemy_now: c(5000.0, 0.0, 0.0), defense: c(500.0, 0.0, 0.0), ..Default::default() }; // 0.1
        let a = cand(1, 50.0, 0.0, 2500.0); // 0.5
        let b = cand(2, 100.0, 0.0, 3500.0); // 0.7 (enemy of the candidate is 1000: ratios are 2.5 and 3.5)
        let r = choose_refuge(0.0, 0.0, 1.7, &here, &[a.clone(), b.clone()], None).unwrap();
        assert_eq!(r.id, 1, "both are safe against their own 1000 enemy: nearest wins");
        // the previous refuge is kept while it holds, even if another one is now nearer or safer
        let r = choose_refuge(0.0, 0.0, 1.7, &here, &[a, b], Some(2)).unwrap();
        assert_eq!(r.id, 2);
        // ...and dropped when it stops holding (ratio under SAFE_EXIT)
        let weak = cand(2, 100.0, 0.0, 900.0);
        let near = cand(1, 50.0, 0.0, 2500.0);
        assert_eq!(choose_refuge(0.0, 0.0, 1.7, &here, &[weak, near], Some(2)).unwrap().id, 1);
    }
}
