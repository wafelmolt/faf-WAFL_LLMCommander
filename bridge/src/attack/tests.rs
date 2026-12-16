//! Off-game integration tests: simulated situations, judged against the closed form of linear Lanchester.

use super::*;
use crate::retreat::{thresholds, Group, Power, Side};

fn side(n: f64, hp: f64, dps: f64) -> Side {
    Side { n, hp: n * hp, dps: n * dps }
}

const NO: Side = Side { n: 0.0, hp: 0.0, dps: 0.0 };

/// Group in zone `id` (centre of the map grid cell is irrelevant here), with enemies seen around it.
fn group(id: &str, own: Side, seen_near: Side, conf: f64) -> Group {
    let near: Vec<String> = retreat::around(id).iter().map(|s| s.to_string()).collect();
    let est = Side { n: seen_near.n / conf, hp: seen_near.hp / conf, dps: seen_near.dps / conf };
    Group {
        id: id.into(),
        x: 0.0,
        z: 0.0,
        r: 40.0,
        land: own.n as i64,
        free: own.n as i64,
        absorbed: 0,
        role: "",
        own,
        near,
        seen: seen_near,
        est,
        ratio: retreat::ratio(own, est),
        ..Default::default()
    }
}

fn power(conf: f64, zones: &[(&str, Side)]) -> Power {
    let mut p = Power { conf, ..Default::default() };
    for (z, e) in zones {
        p.zones.insert(z.to_string(), (NO, *e));
    }
    p
}

fn th() -> Thresholds {
    thresholds(1.0, 0.0, 0)
}

/// Group in NO, enemy in SE (2 steps away, outside the group's surroundings).
fn favourable() -> (Group, Power) {
    (group("NO", side(30.0, 300.0, 20.0), NO, 1.0), power(1.0, &[("SE", side(10.0, 300.0, 20.0))]))
}

#[test]
fn engage_threshold_is_above_retreat_enter_and_bounded() {
    for c in [0.25, 0.5, 1.0] {
        for p in [0.0, 0.5, 1.0] {
            for f in 0..5 {
                let t = thresholds(c, p, f);
                let e = engage_threshold(t);
                assert!((ENGAGE_MIN..=ENGAGE_MAX).contains(&e));
                assert!(e - t.enter >= retreat::MARGIN_MIN - 1e-9, "{t:?} {e}");
            }
        }
    }
}

#[test]
fn sends_only_after_confirm_scans() {
    let (g, p) = favourable();
    let mut t = Tracker::default();
    t.update(0.0, &[g.clone()], &p, th(), &[]);
    assert!(t.auto_candidates().is_empty());
    t.update(15.0, &[g], &p, th(), &[]);
    assert_eq!(t.auto_candidates(), vec!["NO".to_string()]);
}

#[test]
fn hysteresis_zone_is_not_attacked() {
    // R between the retreat entry threshold and the engage threshold: neither retreat nor attack
    let t0 = th();
    let r = (t0.enter + engage_threshold(t0)) / 2.0;
    let own = side(20.0, 300.0, 20.0);
    let enemy = side(20.0, 300.0, 20.0 / r);
    let g = group("NO", own, NO, 1.0);
    let p = power(1.0, &[("SE", enemy)]);
    let mut t = Tracker::default();
    t.update(0.0, &[g], &p, t0, &[]);
    assert!(!t.last[0].eligible);
    assert!(t.last[0].target.as_ref().unwrap().ratio > t0.enter);
}

#[test]
fn start_refused_when_too_weak_with_reason() {
    let g = group("NO", side(10.0, 300.0, 20.0), NO, 1.0);
    let p = power(1.0, &[("SE", side(20.0, 300.0, 20.0))]);
    let mut t = Tracker::default();
    t.update(0.0, &[g], &p, th(), &[]);
    let e = t.start(0.0, Some("NO")).unwrap_err();
    assert!(e.contains("trop faible"), "{e}");
}

#[test]
fn full_cycle_engaged_contact_cleared() {
    let (g, p) = favourable();
    let mut t = Tracker::default();
    t.update(0.0, &[g.clone()], &p, th(), &[]);
    t.update(15.0, &[g.clone()], &p, th(), &[]);
    let e = t.start(15.0, None).unwrap();
    assert_eq!(e.target.unwrap().zone, "SE");
    t.ack("NO");
    // marching: nothing changes, group still eligible-looking but active
    assert!(t.update(30.0, &[g.clone()], &p, th(), &[]).is_empty());
    assert_eq!(t.last[0].phase, Some(Phase::Engaged));
    // contact: enemy now near the group, still favourable
    let near = group("NO", side(30.0, 300.0, 20.0), side(10.0, 300.0, 20.0), 1.0);
    assert!(t.update(45.0, &[near], &power(1.0, &[("NO", side(10.0, 300.0, 20.0)), ("SE", side(10.0, 300.0, 20.0))]), th(), &[]).is_empty());
    assert_eq!(t.last[0].phase, Some(Phase::Contact));
    // everything dead: two scans without enemy → released
    let (g2, p2) = (group("NO", side(25.0, 300.0, 20.0), NO, 1.0), power(1.0, &[]));
    assert!(t.update(60.0, &[g2.clone()], &p2, th(), &[]).is_empty());
    let ends = t.update(75.0, &[g2], &p2, th(), &[]);
    assert_eq!(ends, vec![End { id: "NO".into(), reason: "cible détruite" }]);
    assert_eq!(t.active_count(), 0);
}

#[test]
fn contact_in_deficit_hands_over_to_retreat() {
    let (g, p) = favourable();
    let mut t = Tracker::default();
    t.update(0.0, &[g.clone()], &p, th(), &[]);
    t.start(0.0, Some("NO")).unwrap();
    t.ack("NO");
    let weak = group("NO", side(12.0, 300.0, 20.0), side(30.0, 300.0, 20.0), 1.0);
    let ends = t.update(15.0, &[weak], &power(1.0, &[("NO", side(30.0, 300.0, 20.0))]), th(), &[]);
    assert_eq!(ends, vec![End { id: "NO".into(), reason: "bascule vers le repli" }]);
}

#[test]
fn no_ack_and_vanished_group_release() {
    let (g, p) = favourable();
    let mut t = Tracker::default();
    t.update(0.0, &[g.clone()], &p, th(), &[]);
    t.start(0.0, Some("NO")).unwrap();
    assert!(t.update(15.0, &[g.clone()], &p, th(), &[]).is_empty());
    let ends = t.update(30.0, &[g.clone()], &p, th(), &[]);
    assert_eq!(ends[0].reason, "sans accusé du sim");
    t.update(45.0, &[g], &p, th(), &[]);
    t.start(45.0, Some("NO")).unwrap();
    t.ack("NO");
    let ends = t.update(60.0, &[], &p, th(), &[]);
    assert_eq!(ends[0].reason, "groupe disparu");
}

#[test]
fn retreating_neighbour_or_enemy_contact_blocks_attack() {
    let (g, p) = favourable();
    let mut t = Tracker::default();
    t.update(0.0, &[g.clone()], &p, th(), &[(10.0, 10.0)]);
    assert!(!t.last[0].eligible);
    let near = group("NO", side(30.0, 300.0, 20.0), side(2.0, 300.0, 20.0), 1.0);
    t.update(15.0, &[near], &p, th(), &[]);
    assert!(!t.last[0].eligible);
}

#[test]
fn refused_group_not_reproposed_until_size_changes() {
    let (g, p) = favourable();
    let mut t = Tracker::default();
    t.update(0.0, &[g.clone()], &p, th(), &[]);
    t.start(0.0, Some("NO")).unwrap();
    t.refuse("NO");
    t.update(15.0, &[g.clone()], &p, th(), &[]);
    assert!(!t.last[0].eligible);
    let mut g2 = g;
    g2.free -= 1;
    t.update(30.0, &[g2], &p, th(), &[]);
    assert!(t.last[0].eligible);
}

#[test]
fn estimate_is_blurred_only_by_seen_share() {
    // 5 seen at 50 % share → 10 estimated; no other noise: the same input always gives the same target
    let g = group("NO", side(30.0, 300.0, 20.0), NO, 0.5);
    let p = power(0.5, &[("SE", side(5.0, 300.0, 20.0))]);
    let a = best_target(&g, &p).unwrap();
    assert_eq!(a, best_target(&g, &p).unwrap());
    assert!((a.est.n - 10.0).abs() < 1e-9);
}

#[test]
fn eligible_decisions_agree_with_linear_lanchester() {
    // whenever the engage threshold is met, the linear closed form says the group wins with survivors
    for (n_own, n_en) in [(30.0, 10.0), (24.0, 14.0), (20.0, 12.0), (40.0, 30.0)] {
        let own = side(n_own, 300.0, 20.0);
        let en = side(n_en, 300.0, 20.0);
        let g = group("NO", own, NO, 1.0);
        let p = power(1.0, &[("SE", en)]);
        let mut t = Tracker::default();
        t.update(0.0, &[g], &p, th(), &[]);
        let ratio = t.last[0].target.as_ref().unwrap().ratio;
        if t.last[0].eligible {
            assert!(ratio >= engage_threshold(th()));
            assert!(retreat::survivors(own, en) > 0.0, "{n_own} contre {n_en}");
        }
        assert!((ratio - n_own / n_en).abs() < 1e-9);
    }
}

#[test]
fn safety_cap_is_bounded_and_grows_with_distance() {
    assert_eq!(safety_cap(0), 240.0);
    assert!(safety_cap(1) <= safety_cap(2));
    assert_eq!(safety_cap(10), CAP_MAX_S);
}
