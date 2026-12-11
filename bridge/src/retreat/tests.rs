//! Tests d'intégration hors jeu : des situations simulées, jugées contre l'intégration numérique de la
//! loi de Lanchester linéaire (dA/dt = -β·A·B, dB/dt = -α·A·B).

use super::*;
use serde_json::json;

fn side(n: f64, hp: f64, dps: f64) -> Side {
    Side { n, hp: n * hp, dps: n * dps }
}

/// Intégration d'Euler fine : (survivants de A, survivants de B) à la fin du combat.
fn ode(a: Side, b: Side) -> (f64, f64) {
    let (ha, hb) = (a.hp / a.n, b.hp / b.n);
    let (da, db) = (a.dps / a.n, b.dps / b.n);
    let (alpha, beta) = (da / hb, db / ha);
    let (mut x, mut y) = (a.n, b.n);
    let dt = 0.001;
    for _ in 0..40_000_000 {
        if x <= 0.0 || y <= 0.0 {
            break;
        }
        let k = x * y;
        x -= beta * k * dt;
        y -= alpha * k * dt;
        // le temps n'a pas d'unité ici : on borne par la convergence
        if k * dt < 1e-12 {
            break;
        }
    }
    (x.max(0.0), y.max(0.0))
}

fn scenarios() -> Vec<(&'static str, Side, Side)> {
    vec![
        ("égalité nette +10 %", side(20.0, 300.0, 20.0), side(20.0, 300.0, 18.0)),
        ("2 contre 1, même qualité", side(10.0, 300.0, 20.0), side(20.0, 300.0, 20.0)),
        ("qualité : moitié moins nombreux, 3x PV et 3x DPS", side(10.0, 900.0, 60.0), side(20.0, 300.0, 20.0)),
        ("avantage net", side(40.0, 300.0, 20.0), side(15.0, 300.0, 20.0)),
        ("ennemi surestimé x2 (flou)", side(15.0, 300.0, 20.0), side(30.0, 300.0, 20.0)),
        ("renfort : 12 → 24", side(24.0, 300.0, 20.0), side(24.0, 300.0, 20.0)),
    ]
}

#[test]
fn ratio_matches_ode_winner() {
    for (name, a, b) in scenarios() {
        let r = ratio(a, b);
        let (fa, fb) = ode(a, b);
        assert_eq!(r > 1.0, fa > fb, "{name} : R={r}, survivants {fa} contre {fb}");
    }
}

#[test]
fn survivors_match_ode() {
    for (name, a, b) in scenarios() {
        if ratio(a, b) <= 1.0 {
            assert_eq!(survivors(a, b), 0.0, "{name}");
            continue;
        }
        let (fa, _) = ode(a, b);
        let s = survivors(a, b);
        assert!((s - fa).abs() <= 0.03 * a.n + 0.05, "{name} : forme fermée {s}, intégration {fa}");
    }
}

#[test]
fn ratio_is_proportional_to_n_for_same_units() {
    // R ∝ n quand on ajoute des unités identiques : base du calcul du manque et du plafond
    let e = side(20.0, 300.0, 20.0);
    let r1 = ratio(side(10.0, 300.0, 20.0), e);
    let r2 = ratio(side(20.0, 300.0, 20.0), e);
    assert!((r2 / r1 - 2.0).abs() < 1e-9);
    assert_eq!(ratio(side(0.0, 1.0, 1.0), e), 0.0);
    assert!(ratio(e, Side::default()).is_infinite());
}

#[test]
fn thresholds_are_bounded_and_ordered() {
    for c in [0.0, 0.25, 0.5, 1.0, 3.0] {
        for p in [-1.0, 0.0, 0.5, 1.0, 2.0] {
            for f in 0..12 {
                let t = thresholds(c, p, f);
                assert!(t.enter >= ENTER_MIN && t.enter <= ENTER_MAX, "{t:?}");
                assert!(t.exit - t.enter >= MARGIN_MIN - 1e-9 && t.exit - t.enter <= MARGIN_MAX + 1e-9);
            }
        }
    }
    // calme, bonne vue : seuil bas ; pertes lourdes, vue faible : seuil haut
    assert!((thresholds(1.0, 0.0, 0).enter - 0.9).abs() < 1e-9);
    assert!((thresholds(0.25, 1.0, 0).enter - 1.3).abs() < 1e-9);
    // le yoyo élargit la marge
    assert!(thresholds(1.0, 0.0, 3).exit - thresholds(1.0, 0.0, 3).enter > 0.45);
    assert_eq!(pressure(0, 0), 0.0);
    assert_eq!(pressure(100, 300), 0.5);
    assert_eq!(pressure(300, 100), 0.0);
}

#[test]
fn cap_scales_with_missing_units_and_rebuild_rate() {
    // manque = n(exit/R - 1) = 10 unités ; 2 unités/min → 2·10/2 min = 600 s
    assert!((safety_cap(10.0, 0.5, 1.0, 2.0) - 600.0).abs() < 1e-6);
    assert_eq!(safety_cap(10.0, 0.5, 1.0, 100.0), CAP_MIN_S);
    assert_eq!(safety_cap(100.0, 0.1, 1.5, 1.0), CAP_MAX_S);
}

// ---- Tracker : paquets JSON identiques à ceux du sim ----

fn intel(own_n: f64, enemy_n: f64, conf: f64) -> Value {
    // un groupe de own_n unités en zone NE (hp 300, dps 20), ennemis vus en zone NE
    json!({
        "forces": [{ "zone": "NE", "n": own_n, "land": own_n as i64, "x": 700.0, "z": 100.0, "gr": 20.0, "m": 1000, "air": 0 }],
        "power": { "c": { "sol": conf }, "zones": [{ "z": "NE", "sol": {
            "o": { "n": own_n, "hp": own_n * 300.0, "dps": own_n * 20.0 },
            "e": { "n": enemy_n, "hp": enemy_n * 300.0, "dps": enemy_n * 20.0 } } }] }
    })
}

fn feed(t: &mut Tracker, now: f64, v: &Value, killed: i64, lost: i64) -> Update {
    t.update(now, &parse_forces(v), parse_power(v), killed, lost)
}

#[test]
fn deficit_then_rebuild_ends_without_timer() {
    let mut t = Tracker::default();
    // 12 contre 24 vus, part vue 100 % : R = 0,5 (< 0,9) → déficit
    let up = feed(&mut t, 0.0, &intel(12.0, 24.0, 1.0), 0, 0);
    assert_eq!(up.entered, vec!["NE".to_string()]);
    assert!(t.auto_candidates().is_empty(), "pas de repli sans LLM au premier relevé");
    feed(&mut t, 5.0, &intel(12.0, 24.0, 1.0), 0, 0);
    assert_eq!(t.auto_candidates(), vec!["NE".to_string()]);
    let e = t.start(5.0, Some("ne")).unwrap();
    assert!(e.ratio < e.th.enter);
    assert!(t.is_active("NE") && t.cap_of("NE").is_some());
    // renfort à 30 contre 24 : R = 1,25 ; sortie = 0,9 + 0,2 + 0,1 (1 repli récent) = 1,2 → 2 relevés
    let a = feed(&mut t, 15.0, &intel(30.0, 24.0, 1.0), 0, 0);
    assert!(a.ends.is_empty(), "un relevé ne suffit pas");
    let b = feed(&mut t, 20.0, &intel(30.0, 24.0, 1.0), 0, 0);
    assert_eq!(b.ends, vec![End { id: "NE".into(), reason: "force reconstituée" }]);
    assert!(!t.is_active("NE"));
}

#[test]
fn no_yoyo_between_enter_and_exit() {
    let mut t = Tracker::default();
    feed(&mut t, 0.0, &intel(12.0, 24.0, 1.0), 0, 0);
    t.start(0.0, None).unwrap();
    // R = 1,0 : au-dessus de l'entrée (0,9) mais sous la sortie (1,2) : le repli continue
    for k in 1..6 {
        let up = feed(&mut t, k as f64 * 5.0, &intel(24.0, 24.0, 1.0), 0, 0);
        assert!(up.ends.is_empty(), "sortie trop tôt au relevé {k}");
    }
    assert!(t.is_active("NE"));
}

#[test]
fn threat_gone_ends() {
    let mut t = Tracker::default();
    feed(&mut t, 0.0, &intel(12.0, 24.0, 1.0), 0, 0);
    t.start(0.0, None).unwrap();
    feed(&mut t, 15.0, &intel(12.0, 0.0, 1.0), 0, 0);
    let up = feed(&mut t, 30.0, &intel(12.0, 0.0, 1.0), 0, 0);
    assert_eq!(up.ends.len(), 1);
    // l'ennemi disparaît aussi du ratio (infini) : la première condition vraie l'emporte, jamais le plafond
    assert_ne!(up.ends[0].reason, "plafond de sécurité");
}

#[test]
fn safety_cap_ends_stuck_retreat() {
    let mut t = Tracker::default();
    feed(&mut t, 0.0, &intel(12.0, 24.0, 1.0), 0, 0);
    t.start(0.0, None).unwrap();
    let cap = t.cap_of("NE").unwrap();
    let up = feed(&mut t, cap + 1.0, &intel(12.0, 24.0, 1.0), 0, 0);
    assert_eq!(up.ends[0].reason, "plafond de sécurité");
}

#[test]
fn group_destroyed_closes_state() {
    let mut t = Tracker::default();
    feed(&mut t, 0.0, &intel(12.0, 24.0, 1.0), 0, 0);
    t.start(0.0, None).unwrap();
    let up = feed(&mut t, 5.0, &intel(3.0, 24.0, 1.0), 0, 0);
    assert_eq!(up.ends[0].reason, "groupe disparu");
    assert!(t.last.is_empty() && !t.is_active("NE"));
}

#[test]
fn fuzzy_enemy_estimate_raises_deficit() {
    // même ennemi vu (15) et même force (20) : part vue 100 % → R = 1,33 (stable) ; part vue 40 % → ×2,5 → R = 0,53
    let mut t = Tracker::default();
    feed(&mut t, 0.0, &intel(20.0, 15.0, 1.0), 0, 0);
    assert!(t.deficits().is_empty());
    let mut t2 = Tracker::default();
    feed(&mut t2, 0.0, &intel(20.0, 15.0, 0.4), 0, 0);
    assert_eq!(t2.deficits().len(), 1);
    // le plancher borne l'estimation : part vue 1 % compte comme 25 %
    let g = groups(&parse_forces(&intel(20.0, 15.0, 0.01)), &parse_power(&intel(20.0, 15.0, 0.01)).unwrap());
    assert!((g[0].est.n - 60.0).abs() < 1e-9);
}

#[test]
fn deficit_decision_agrees_with_ode() {
    // R < 0,8 (seuil bas) ⇒ A perd en Lanchester ; R >= 1,3 (seuil haut) ⇒ A gagne
    for (own, enemy) in [(8.0, 24.0), (12.0, 24.0), (30.0, 24.0), (40.0, 24.0), (60.0, 20.0)] {
        let mut t = Tracker::default();
        feed(&mut t, 0.0, &intel(own, enemy, 1.0), 0, 0);
        let e = t.last[0].clone();
        let (a, b) = (side(own, 300.0, 20.0), side(enemy, 300.0, 20.0));
        let (fa, fb) = ode(a, b);
        if e.ratio < ENTER_MIN {
            assert!(fa <= fb, "{own} contre {enemy}");
        }
        if e.ratio >= ENTER_MAX {
            assert!(fa > fb, "{own} contre {enemy}");
        }
        assert_eq!(e.deficit, e.ratio < e.th.enter);
    }
}

#[test]
fn groups_merge_by_proximity_and_skip_small() {
    let v = json!({
        "forces": [
            { "zone": "C", "land": 10, "x": 400.0, "z": 400.0, "gr": 15.0 },
            { "zone": "E", "land": 8, "x": 480.0, "z": 420.0, "gr": 10.0 },
            { "zone": "SO", "land": 4, "x": 100.0, "z": 900.0, "gr": 5.0 },
            { "zone": "NE", "land": 0, "x": 900.0, "z": 100.0 }
        ],
        "power": { "c": { "sol": 1.0 }, "zones": [
            { "z": "C", "sol": { "o": { "n": 10, "hp": 3000, "dps": 200 }, "e": { "n": 0, "hp": 0, "dps": 0 } } },
            { "z": "E", "sol": { "o": { "n": 8, "hp": 2400, "dps": 160 }, "e": { "n": 6, "hp": 1800, "dps": 120 } } }
        ] }
    });
    let mut t = Tracker::default();
    feed(&mut t, 0.0, &v, 0, 0);
    // C et E (à 82) forment un groupe de 18 nommé C ; SO (4 unités) est ignoré ; NE sans terrestre aussi
    assert_eq!(t.last.len(), 1);
    assert_eq!(t.last[0].id, "C");
    assert_eq!(t.last[0].land, 18);
    assert!(t.last[0].r >= 30.0 && t.last[0].r <= 100.0);
    assert!(t.start(0.0, Some("SO")).is_err());
}

#[test]
fn start_refuses_when_not_in_deficit() {
    let mut t = Tracker::default();
    feed(&mut t, 0.0, &intel(40.0, 10.0, 1.0), 0, 0);
    assert!(t.start(0.0, Some("NE")).unwrap_err().contains("pas en déficit"));
    assert!(t.start(0.0, None).is_err());
}

#[test]
fn loss_pressure_raises_enter_threshold() {
    // R = 1,0 : stable en calme, en déficit quand l'équipe perd 3 fois plus qu'elle détruit
    let mut calm = Tracker::default();
    feed(&mut calm, 0.0, &intel(20.0, 20.0, 1.0), 300, 300);
    assert!(calm.deficits().is_empty());
    let mut hurt = Tracker::default();
    feed(&mut hurt, 0.0, &intel(20.0, 20.0, 1.0), 100, 700);
    assert_eq!(hurt.deficits().len(), 1);
}

// ---- repli général ----

fn two_groups(a_own: f64, a_en: f64, b_own: f64, b_en: f64) -> Value {
    // groupe NE (700,100) et groupe SO (100,900), loin l'un de l'autre
    json!({
        "forces": [
            { "zone": "NE", "land": a_own as i64, "x": 700.0, "z": 100.0, "gr": 20.0 },
            { "zone": "SO", "land": b_own as i64, "x": 100.0, "z": 900.0, "gr": 20.0 }
        ],
        "power": { "c": { "sol": 1.0 }, "zones": [
            { "z": "NE", "sol": { "o": { "n": a_own, "hp": a_own * 300.0, "dps": a_own * 20.0 },
                                  "e": { "n": a_en, "hp": a_en * 300.0, "dps": a_en * 20.0 } } },
            { "z": "SO", "sol": { "o": { "n": b_own, "hp": b_own * 300.0, "dps": b_own * 20.0 },
                                  "e": { "n": b_en, "hp": b_en * 300.0, "dps": b_en * 20.0 } } }
        ] }
    })
}

#[test]
fn general_thresholds_are_bounded() {
    for c in [0.0, 0.5, 1.0] {
        for p in [0.0, 0.5, 1.0] {
            for f in 0..10 {
                let (i, o) = general_thresholds(c, p, f);
                assert!((0.35..=0.6).contains(&i), "{i}");
                assert!(i - o >= 0.15 - 1e-9 && i - o <= 0.35 + 1e-9, "{i} {o}");
            }
        }
    }
    assert!(general_thresholds(1.0, 1.0, 0).0 < general_thresholds(1.0, 0.0, 0).0, "les pertes abaissent le seuil d'entrée");
}

#[test]
fn general_needs_enough_units_in_deficit() {
    // un groupe sur deux perd (12 contre 24), l'autre gagne (12 contre 4) : part = 50 % < 0,6 → pas de repli général
    let mut t = Tracker::default();
    feed(&mut t, 0.0, &two_groups(12.0, 24.0, 12.0, 4.0), 0, 0);
    assert_eq!(t.deficits().len(), 1);
    assert!(!t.general_feasible());
    assert!(t.start_general(0.0).unwrap_err().contains("injustifié"));
    // sous pression des pertes, le seuil baisse à 0,4 : 50 % suffit
    let mut h = Tracker::default();
    feed(&mut h, 0.0, &two_groups(12.0, 24.0, 12.0, 4.0), 0, 1000);
    assert!(h.general_feasible(), "part {} seuil {}", h.share, h.share_in);
}

#[test]
fn general_lifecycle_without_timer() {
    let mut t = Tracker::default();
    // les deux groupes perdent : part = 100 %
    feed(&mut t, 0.0, &two_groups(12.0, 24.0, 12.0, 24.0), 0, 0);
    assert!(t.general_feasible());
    t.start_general(0.0).unwrap();
    assert!(t.general_active() && t.start_general(1.0).is_err());
    // un groupe se reforme : part = 50 %, encore au-dessus de la sortie (0,6 - 0,15 = 0,45) → l'état reste
    for k in 1..4 {
        let up = feed(&mut t, k as f64 * 5.0, &two_groups(12.0, 8.0, 12.0, 24.0), 0, 0);
        assert_eq!(up.general_end, None, "relevé {k}");
    }
    // les deux se reforment : sortie après 2 relevés d'affilée
    let a = feed(&mut t, 20.0, &two_groups(12.0, 8.0, 12.0, 8.0), 0, 0);
    assert_eq!(a.general_end, None);
    let b = feed(&mut t, 25.0, &two_groups(12.0, 8.0, 12.0, 8.0), 0, 0);
    assert_eq!(b.general_end, Some("forces reconstituées"));
    assert!(!t.general_active());
}

#[test]
fn general_ends_on_cap_and_when_groups_vanish() {
    let mut t = Tracker::default();
    feed(&mut t, 0.0, &two_groups(12.0, 24.0, 12.0, 24.0), 0, 0);
    t.start_general(0.0).unwrap();
    let up = feed(&mut t, GENERAL_CAP_S + 1.0, &two_groups(12.0, 24.0, 12.0, 24.0), 0, 0);
    assert_eq!(up.general_end, Some("plafond de sécurité"));
    let mut v = Tracker::default();
    feed(&mut v, 0.0, &two_groups(12.0, 24.0, 12.0, 24.0), 0, 0);
    v.start_general(0.0).unwrap();
    let up = feed(&mut v, 5.0, &two_groups(2.0, 24.0, 3.0, 24.0), 0, 0);
    assert_eq!(up.general_end, Some("groupe disparu"));
}

// ---- repli naval (issue #110) ----

fn nz(pond: i64, zone: &str, n: i64, pos: (f64, f64), sea: (Side, Side), sub: (Side, Side), asw: (Side, Side)) -> Value {
    let sd = |s: Side| json!({ "n": s.n, "hp": s.hp, "dps": s.dps });
    let pr = |p: (Side, Side)| json!({ "o": sd(p.0), "e": sd(p.1) });
    json!({ "p": pond, "zone": zone, "n": n, "x": pos.0, "z": pos.1, "gr": 15.0,
            "sea": pr(sea), "sub": pr(sub), "asw": pr(asw) })
}

fn none() -> (Side, Side) {
    (Side::default(), Side::default())
}

fn navy_intel(conf: f64, zones: Vec<Value>) -> Value {
    json!({ "forces": [], "power": { "c": { "sol": 1.0, "nav": conf }, "zones": [], "navy": zones } })
}

/// Un seul bassin 1, zone SE : `own` navires de surface contre `en` ennemis vus.
fn sea_fight(own: f64, en: f64, conf: f64) -> Value {
    navy_intel(conf, vec![nz(1, "SE", own as i64, (800.0, 800.0), (side(own, 800.0, 40.0), side(en, 800.0, 40.0)), none(), none())])
}

#[test]
fn fleet_ratio_matches_linear_ode_surface() {
    // flotte de surface contre ennemi vu à 100 % : la décision de déficit suit le vainqueur de l'intégration
    for (own, en) in [(10.0, 20.0), (20.0, 20.0), (30.0, 12.0), (8.0, 9.0)] {
        let p = parse_power(&sea_fight(own, en, 1.0)).unwrap();
        let g = &navy::fleets(&p)[0];
        let (a, b) = (side(own, 800.0, 40.0), side(en, 800.0, 40.0));
        let (fa, fb) = ode(a, b);
        assert!((g.ratio - ratio(a, b)).abs() < 1e-9, "{own} contre {en}");
        assert_eq!(g.ratio > 1.0, fa > fb, "{own} contre {en} : R={}", g.ratio);
        assert_eq!(g.domain, Domain::Naval);
        assert_eq!(g.id, "M1-SE");
    }
}

#[test]
fn enemy_estimate_is_seen_over_share_without_noise() {
    // 10 vus, part vue 50 % : estimé = 20 exactement, et deux calculs identiques donnent le même résultat
    let p = parse_power(&sea_fight(12.0, 10.0, 0.5)).unwrap();
    let (g1, g2) = (navy::fleets(&p), navy::fleets(&p));
    assert_eq!(g1[0].est.n, 20.0);
    assert_eq!(g1[0].seen.n, 10.0);
    assert_eq!(g1[0].ratio, g2[0].ratio);
    assert!((g1[0].ratio - ratio(side(12.0, 800.0, 40.0), side(20.0, 800.0, 40.0))).abs() < 1e-9);
}

#[test]
fn submarines_are_measured_against_asw_only() {
    // 8 sous-marins ; ennemi vu = 12 navires de surface SANS arme anti-marine : aucun rapport sous-marin défini
    let subs = side(8.0, 500.0, 50.0);
    let surface_only = navy_intel(1.0, vec![nz(2, "C", 8, (500.0, 500.0), (Side::default(), side(12.0, 800.0, 40.0)), (subs, Side::default()), none())]);
    let g = &navy::fleets(&parse_power(&surface_only).unwrap())[0];
    assert!(g.ratio.is_infinite() && g.seen.n == 0.0, "pas d'ASW vu : pas de déficit");
    // avec 10 unités anti-marine (PV 800, DPS 25) : Lanchester sous-marins contre ASW
    let asw = side(10.0, 800.0, 25.0);
    let with_asw = navy_intel(1.0, vec![nz(2, "C", 8, (500.0, 500.0), (Side::default(), side(12.0, 800.0, 40.0)), (subs, Side::default()), (Side::default(), asw))]);
    let g = &navy::fleets(&parse_power(&with_asw).unwrap())[0];
    assert!((g.ratio - ratio(subs, asw)).abs() < 1e-9);
    let (fa, fb) = ode(subs, asw);
    assert_eq!(g.ratio > 1.0, fa > fb);
}

#[test]
fn mixed_fleet_takes_the_worst_ratio() {
    let (sea_o, sea_e) = (side(10.0, 800.0, 40.0), side(10.0, 800.0, 20.0)); // surface : nous 2× mieux
    let (sub_o, asw_e) = (side(6.0, 400.0, 30.0), side(12.0, 800.0, 40.0)); // sous-marins : nous perdons
    let v = navy_intel(1.0, vec![nz(3, "S", 16, (400.0, 900.0), (sea_o, sea_e), (sub_o, Side::default()), (Side::default(), asw_e))]);
    let g = &navy::fleets(&parse_power(&v).unwrap())[0];
    let (rs, rb) = (ratio(sea_o, sea_e), ratio(sub_o, asw_e));
    assert!(rs > 1.0 && rb < 1.0);
    assert!((g.ratio - rb).abs() < 1e-9, "le plus défavorable : {} attendu {rb}", g.ratio);
}

#[test]
fn small_fleets_merge_with_nearest_same_role_in_same_pond() {
    let sea = |n: f64| (side(n, 800.0, 40.0), Side::default());
    let sub = |n: f64| (side(n, 500.0, 50.0), Side::default());
    let v = navy_intel(1.0, vec![
        nz(1, "NE", 10, (700.0, 100.0), sea(10.0), none(), none()),                  // grande flotte de surface
        nz(1, "SO", 3, (100.0, 900.0), sea(3.0), none(), none()),                    // petite, loin : fusionne avec NE
        nz(1, "O", 8, (100.0, 500.0), none(), sub(8.0), none()),                     // sous-marins : autre rôle, reste seul
        nz(2, "N", 2, (400.0, 100.0), sea(2.0), none(), none()),                     // autre bassin, aucun voisin : pas d'ordre
    ]);
    let gs = navy::fleets(&parse_power(&v).unwrap());
    let by = |pond: i64, role_sub: bool| gs.iter().find(|g| g.pond == pond && (g.id.contains("-O") == role_sub)).cloned();
    let big = by(1, false).expect("flotte de surface du bassin 1");
    assert_eq!(big.land, 13, "3 navires fusionnés avec les 10");
    assert_eq!(big.r, NAVY_R_MAX, "rayon plafonné pour la flotte fusionnée");
    assert_eq!(by(1, true).unwrap().land, 8, "les sous-marins ne fusionnent pas avec la surface");
    assert_eq!(gs.iter().find(|g| g.pond == 2).unwrap().land, 2, "sans voisin : reste petite");
    // la petite flotte seule (2) est ignorée par le suivi : pas d'évaluation, donc jamais d'ordre
    let mut t = Tracker::default();
    feed(&mut t, 0.0, &v, 0, 0);
    assert!(t.last.iter().all(|e| e.pond != 2));
}

#[test]
fn fleets_of_different_ponds_never_merge_or_share_enemies() {
    let sea = |n: f64, e: f64| (side(n, 800.0, 40.0), side(e, 800.0, 40.0));
    // bassins 1 et 2 dans la même zone ; l'ennemi n'est que dans le bassin 2
    let v = navy_intel(1.0, vec![
        nz(1, "C", 8, (500.0, 500.0), sea(8.0, 0.0), none(), none()),
        nz(2, "C", 8, (510.0, 500.0), sea(8.0, 30.0), none(), none()),
    ]);
    let gs = navy::fleets(&parse_power(&v).unwrap());
    assert_eq!(gs.len(), 2);
    let (a, b) = (gs.iter().find(|g| g.pond == 1).unwrap(), gs.iter().find(|g| g.pond == 2).unwrap());
    assert!(a.ratio.is_infinite() && a.seen.n == 0.0);
    assert!(b.ratio < 0.9);
}

#[test]
fn naval_lifecycle_uses_same_fsm_as_land() {
    let mut t = Tracker::default();
    let up = feed(&mut t, 0.0, &sea_fight(12.0, 24.0, 1.0), 0, 0);
    assert_eq!(up.entered, vec!["M1-SE".to_string()]);
    feed(&mut t, 5.0, &sea_fight(12.0, 24.0, 1.0), 0, 0);
    assert_eq!(t.auto_candidates(), vec!["M1-SE".to_string()]);
    let e = t.start(5.0, Some("m1-se")).unwrap();
    assert_eq!((e.domain, e.pond), (Domain::Naval, 1));
    // même seuil d'entrée que le terrestre pour les mêmes entrées (0,9 + 0,2·(1 - c) avec c = 1)
    assert!((e.th.enter - 0.9).abs() < 1e-9);
    assert!(t.is_active("M1-SE") && t.cap_of("M1-SE").is_some());
    // renfort 30 contre 24 : R = 1,25 ≥ sortie 1,2 sur deux relevés
    assert!(feed(&mut t, 15.0, &sea_fight(30.0, 24.0, 1.0), 0, 0).ends.is_empty());
    let b = feed(&mut t, 20.0, &sea_fight(30.0, 24.0, 1.0), 0, 0);
    assert_eq!(b.ends, vec![End { id: "M1-SE".into(), reason: "force reconstituée" }]);
    // le même scénario terrestre donne la même décision à chaque relevé (seuils alignés)
    let mut l = Tracker::default();
    assert_eq!(feed(&mut l, 0.0, &intel(12.0, 24.0, 1.0), 0, 0).entered.len(), 1);
}

#[test]
fn land_and_naval_states_stay_separate() {
    // un groupe terrestre NE et une flotte, proches l'un de l'autre : le repli de l'un ne s'attache pas à l'autre
    let mut v = intel(12.0, 24.0, 1.0);
    v["power"]["c"]["nav"] = json!(1.0);
    v["power"]["navy"] = json!([nz(1, "NE", 12, (710.0, 110.0), (side(12.0, 800.0, 40.0), side(24.0, 800.0, 40.0)), none(), none())]);
    let mut t = Tracker::default();
    feed(&mut t, 0.0, &v, 0, 0);
    assert_eq!(t.last.len(), 2);
    t.start(0.0, Some("M1-NE")).unwrap();
    assert!(t.is_active("M1-NE") && !t.is_active("NE"));
    // la flotte se reconstitue : seule la sienne se termine, le groupe terrestre reste en déficit
    let mut w = v.clone();
    w["power"]["navy"][0]["sea"]["o"] = json!({ "n": 40.0, "hp": 32000.0, "dps": 1600.0 });
    w["power"]["navy"][0]["n"] = json!(40);
    feed(&mut t, 10.0, &w, 0, 0);
    let up = feed(&mut t, 15.0, &w, 0, 0);
    assert_eq!(up.ends, vec![End { id: "M1-NE".into(), reason: "force reconstituée" }]);
    assert!(t.last.iter().any(|e| e.id == "NE" && e.deficit));
}
