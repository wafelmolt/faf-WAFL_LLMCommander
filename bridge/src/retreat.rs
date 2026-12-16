//! Repli par groupe (issue #106) ; extension aux unités aériennes (issue #111, voir `air_groups`).
//!
//! Le pont regroupe les forces terrestres alliées d'une IA par proximité, mesure chaque groupe contre
//! l'ennemi ESTIMÉ avec la loi de Lanchester LINÉAIRE, et tient un état de repli par groupe. Aucun minuteur :
//! la sortie est une condition évaluée à chaque relevé ; seul un plafond de sécurité reste.
//!
//! Deux calculs volontairement séparés (ne pas les unifier avec les blobs) :
//! - côté allié : exact et déterministe (n, PV, DPS mesurés par le sim) ;
//! - côté ennemi : flou par construction (vu ÷ part vue, la part étant bornée par `CONF_FLOOR`).
//!
//! Loi linéaire : dA/dt = -β·A·B, dB/dt = -α·A·B, avec α = d_a/h_b et β = d_b/h_a (DPS et PV par unité).
//! Invariant α·A - β·B ; A gagne ssi α·A0 > β·B0 ⇔ N_a·h_a·d_a > N_b·h_b·d_b. Rapport de force :
//!   R = (H_a·D_a / N_a) / (H_b·D_b / N_b)     (H = somme des PV, D = somme des DPS, N = nombre)
//! Survivants de A si R > 1 : A0 - (β/α)·B0 (voir `survivors`).
//!
//! Seuils (tous bornés, déterministes) :
//!   entrée   = clamp(0.9 + 0.3·p + 0.2·(1 - c), 0.8, 1.3)   p = pression des pertes d'équipe (0..1), c = part vue
//!   marge    = clamp(0.2 + 0.1·f, 0.2, 0.6)                f = replis commencés sur les 10 dernières minutes
//!   sortie   = entrée + marge        (R >= sortie sur 2 relevés d'affilée)
//!   plafond  = clamp(2·manque/cadence, 180 s, 900 s)       manque = n·(sortie/R - 1) (R est proportionnel à n),
//!                                                          cadence = unités ajoutées par minute (mesurée, 1 au minimum)
//!
//! Repli général (une machine à états au-dessus des groupes) : part p = unités des groupes en déficit ÷ unités de tous
//! les groupes suivis. États : Calme → Général → Calme.
//!   entrée   p >= clamp(0.6 - 0.2·pression - 0.1·(1 - c), 0.35, 0.6)    (au moment où le LLM, ou le repli sans LLM, le demande)
//!   sortie   p <= entrée - clamp(0.15 + 0.05·f, 0.15, 0.35) sur 2 relevés d'affilée, ou plus aucun groupe suivi
//!   plafond  `GENERAL_CAP_S`

use serde_json::Value;
use std::collections::HashMap;

mod navy;

pub const ZONE_GRID: [[&str; 3]; 3] = [["NO", "N", "NE"], ["O", "C", "E"], ["SO", "S", "SE"]];
/// groupe minimal : DLAIPlatoons.MarchAsPlatoon refuse moins de 6 unités vivantes
pub const MIN_UNITS: i64 = 6;
/// deux entrées de zone dont les barycentres sont plus proches forment un seul groupe
pub const MERGE_DIST: f64 = 120.0;
/// part vue minimale pour estimer l'ennemi (au plus ×4 le vu)
pub const CONF_FLOOR: f64 = 0.25;
/// air (issue #111) : un groupe de moins de 4 unités est fusionné au groupe de même rôle le plus proche
pub const AIR_MIN_UNITS: i64 = 4;
/// air : deux entrées de zone d'un même rôle dont les barycentres sont plus proches forment un seul groupe
pub const AIR_MERGE_DIST: f64 = 150.0;
/// naval (issue #110) : rayon maximal d'une flotte envoyé au sim (couvre aussi les petites flottes fusionnées)
pub const NAVY_R_MAX: f64 = 400.0;
pub const ENTER_MIN: f64 = 0.8;
pub const ENTER_MAX: f64 = 1.3;
pub const MARGIN_MIN: f64 = 0.2;
pub const MARGIN_MAX: f64 = 0.6;
pub const CAP_MIN_S: f64 = 180.0;
pub const CAP_MAX_S: f64 = 900.0;
/// relevés consécutifs exigés pour sortir ou pour déclencher le repli sans LLM
pub const CONFIRM: u32 = 2;
/// plafond de sécurité du repli général (s) : seulement si le pont perd la liaison
pub const GENERAL_CAP_S: f64 = 900.0;
const FLIP_WINDOW_S: f64 = 600.0;
const RATE_WINDOW_S: f64 = 180.0;
/// rayon d'un groupe envoyé au sim (GetUnitsAroundPoint)
const R_MIN: f64 = 30.0;
const R_MAX: f64 = 100.0;

/// Une classe de combat d'un camp (n, PV, DPS), comme `Power.Out` côté sim.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Side {
    pub n: f64,
    pub hp: f64,
    pub dps: f64,
}

impl Side {
    fn add(&mut self, o: Side) {
        self.n += o.n;
        self.hp += o.hp;
        self.dps += o.dps;
    }
    fn scale(self, k: f64) -> Side {
        Side { n: self.n * k, hp: self.hp * k, dps: self.dps * k }
    }
}

/// Rapport de force linéaire de `a` contre `b` : N·h·d = H·D/N de chaque côté.
pub fn ratio(a: Side, b: Side) -> f64 {
    let s = |x: Side| if x.n > 0.0 { x.hp * x.dps / x.n } else { 0.0 };
    let (sa, sb) = (s(a), s(b));
    if sb <= 0.0 {
        return if sa > 0.0 { f64::INFINITY } else { 1.0 };
    }
    sa / sb
}

/// Survivants de A (en unités) dans la loi linéaire : A0 - (β/α)·B0, 0 si A perd.
#[cfg(test)]
pub fn survivors(a: Side, b: Side) -> f64 {
    if a.n <= 0.0 || b.n <= 0.0 {
        return a.n.max(0.0);
    }
    let (ha, hb) = (a.hp / a.n, b.hp / b.n);
    let (da, db) = (a.dps / a.n, b.dps / b.n);
    let (alpha, beta) = (da / hb, db / ha);
    (a.n - beta / alpha * b.n).max(0.0)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thresholds {
    pub enter: f64,
    pub exit: f64,
}

/// `conf` = part vue de l'ennemi (0..1), `pressure` = pression des pertes (0..1), `flips` = replis récents.
pub fn thresholds(conf: f64, pressure: f64, flips: u32) -> Thresholds {
    let enter = (0.9 + 0.3 * pressure.clamp(0.0, 1.0) + 0.2 * (1.0 - conf.clamp(0.0, 1.0))).clamp(ENTER_MIN, ENTER_MAX);
    let margin = (0.2 + 0.1 * flips as f64).clamp(MARGIN_MIN, MARGIN_MAX);
    Thresholds { enter, exit: enter + margin }
}

/// Seuils d'entrée et de sortie du repli général sur la part `p` d'unités en déficit.
pub fn general_thresholds(conf: f64, pressure: f64, flips: u32) -> (f64, f64) {
    let enter = (0.6 - 0.2 * pressure.clamp(0.0, 1.0) - 0.1 * (1.0 - conf.clamp(0.0, 1.0))).clamp(0.35, 0.6);
    let margin = (0.15 + 0.05 * flips as f64).clamp(0.15, 0.35);
    (enter, enter - margin)
}

/// Plafond de sécurité (s) : le temps de reconstituer le manque à la cadence mesurée, doublé.
pub fn safety_cap(n: f64, r: f64, exit: f64, rate_per_min: f64) -> f64 {
    let missing = if r > 0.0 { (n * (exit / r - 1.0)).max(0.0) } else { n.max(1.0) * 2.0 };
    (2.0 * missing * 60.0 / rate_per_min.max(1.0)).clamp(CAP_MIN_S, CAP_MAX_S)
}

/// Pression des pertes d'équipe sur la fenêtre du bilan : 0 (on détruit plus) à 1 (on ne détruit rien).
pub fn pressure(killed: i64, lost: i64) -> f64 {
    let t = killed + lost;
    if t <= 0 {
        return 0.0;
    }
    ((lost - killed) as f64 / t as f64).clamp(0.0, 1.0)
}

/// Unités aériennes d'un rôle dans une zone : nombre et barycentre.
#[derive(Clone, Copy, Debug, Default)]
pub struct AirForce {
    pub n: i64,
    pub x: f64,
    pub z: f64,
}

#[derive(Clone, Debug)]
pub struct ZoneForce {
    pub zone: String,
    pub land: i64,
    /// unités terrestres prenables par un repli (le sim exclut celles en mission longue)
    pub free: i64,
    pub chasse: AirForce,
    pub frappe: AirForce,
    pub x: f64,
    pub z: f64,
    pub r: f64,
}

/// Puissance au sol par zone, relevée par le sim toutes les 15 s : (nous, ennemis vus).
#[derive(Clone, Debug, Default)]
pub struct Power {
    pub zones: HashMap<String, (Side, Side)>,
    /// air, par zone : notre force de frappe et de chasse, anti-air ennemi vu
    pub air: HashMap<String, AirZone>,
    pub conf: f64,
    /// naval (issue #110) : relevé par (bassin, zone) et part vue des navires ennemis
    pub navy: Vec<navy::NavyZone>,
    pub conf_nav: f64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AirZone {
    pub frappe: Side,
    pub chasse: Side,
    pub aa_enemy: Side,
}

fn side(v: &Value) -> Side {
    let f = |k: &str| v[k].as_f64().unwrap_or(0.0);
    Side { n: f("n"), hp: f("hp"), dps: f("dps") }
}

/// Lit le paquet de renseignement d'une IA (`forces` et `power` de `intel[i]`).
pub fn parse_forces(intel: &Value) -> Vec<ZoneForce> {
    intel["forces"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let air = |n: &str, x: &str, z: &str| AirForce {
                n: f[n].as_i64().unwrap_or(0),
                x: f[x].as_f64().unwrap_or(0.0),
                z: f[z].as_f64().unwrap_or(0.0),
            };
            Some(ZoneForce {
                zone: f["zone"].as_str()?.to_string(),
                land: f["land"].as_i64().unwrap_or(0),
                // vieux sim sans `lfree` : on suppose tout prenable
                free: f["lfree"].as_i64().or_else(|| f["land"].as_i64()).unwrap_or(0),
                chasse: air("ac", "acx", "acz"),
                frappe: air("af", "afx", "afz"),
                // centre des unités terrestres (lx, lz) ; à défaut, celui de toutes les unités de la zone
                x: f["lx"].as_f64().or_else(|| f["x"].as_f64()).unwrap_or(0.0),
                z: f["lz"].as_f64().or_else(|| f["z"].as_f64()).unwrap_or(0.0),
                r: f["gr"].as_f64().unwrap_or(0.0),
            })
        })
        .collect()
}

pub fn parse_power(intel: &Value) -> Option<Power> {
    let p = intel.get("power").filter(|p| p.is_object())?;
    let mut out = Power {
        conf: p["c"]["sol"].as_f64().unwrap_or(1.0),
        conf_nav: p["c"]["nav"].as_f64().unwrap_or(1.0),
        navy: navy::parse(p),
        ..Default::default()
    };
    for z in p["zones"].as_array().into_iter().flatten() {
        let Some(name) = z["z"].as_str() else { continue };
        out.zones.insert(name.to_string(), (side(&z["sol"]["o"]), side(&z["sol"]["e"])));
        out.air.insert(
            name.to_string(),
            AirZone { frappe: side(&z["air"]["o"]), chasse: side(&z["ach"]), aa_enemy: side(&z["aae"]) },
        );
    }
    Some(out)
}

pub fn grid_pos(zone: &str) -> Option<(i32, i32)> {
    for (r, row) in ZONE_GRID.iter().enumerate() {
        if let Some(c) = row.iter().position(|z| *z == zone) {
            return Some((r as i32, c as i32));
        }
    }
    None
}

/// La zone et ses 8 voisines.
pub fn around(zone: &str) -> Vec<&'static str> {
    let Some((r, c)) = grid_pos(zone) else { return Vec::new() };
    let mut v = Vec::new();
    for (rr, row) in ZONE_GRID.iter().enumerate() {
        for (cc, name) in row.iter().enumerate() {
            if (rr as i32 - r).abs() <= 1 && (cc as i32 - c).abs() <= 1 {
                v.push(*name);
            }
        }
    }
    v
}

impl Power {
    /// Ennemi vu dans les zones `near` d'un groupe. Une entrée `bassin:classe:zone` est navale (classe `sea` ou `asw`),
    /// une zone seule est terrestre.
    pub fn seen_near(&self, near: &[String]) -> Side {
        let mut e = Side::default();
        for nz in near {
            let mut it = nz.splitn(3, ':');
            match (it.next(), it.next(), it.next()) {
                (Some(pond), Some(kind), Some(zone)) => {
                    for z in self.navy.iter().filter(|z| z.zone == zone && z.pond.to_string() == pond) {
                        e.add(if kind == "asw" { z.asw.1 } else { z.sea.1 });
                    }
                }
                _ => {
                    if let Some((_, s)) = self.zones.get(nz) {
                        e.add(*s);
                    }
                }
            }
        }
        e
    }
}

/// Un groupe de forces terrestres (ou air, ou une flotte) alliées d'une IA.
#[derive(Clone, Debug, Default)]
pub struct Group {
    /// naval : classe de l'axe le plus défavorable (`sea` surface, `asw` sous-marins) ; vide ailleurs
    pub axis: &'static str,
    /// naval : notre force de surface et nos sous-marins (le rapport de sortie d'un repli suit l'axe d'entrée)
    pub own_sea: Side,
    pub own_sub: Side,
    /// bassin d'eau d'une flotte (0 sans maillage de navigation) ; inutilisé hors naval
    pub pond: i64,
    /// zone la plus lourde du groupe : sert de nom (`[[repli NE]]`)
    pub id: String,
    pub x: f64,
    pub z: f64,
    pub r: f64,
    pub land: i64,
    /// unités que le sim peut réellement prendre pour un repli (hors mission longue) ; l'air : égal à `land`
    pub free: i64,
    /// unités de petits amas fusionnées à ce groupe à ce relevé
    pub absorbed: i64,
    /// "" pour le sol, "chasse" ou "frappe" pour l'air
    pub role: &'static str,
    /// notre force dans le groupe, et zones autour (où l'ennemi est cherché)
    pub own: Side,
    pub near: Vec<String>,
    /// ennemis vus autour du groupe (zones et voisines) et leur estimation floue
    pub seen: Side,
    pub est: Side,
    pub ratio: f64,
}

pub fn dist(ax: f64, az: f64, bx: f64, bz: f64) -> f64 {
    ((ax - bx) * (ax - bx) + (az - bz) * (az - bz)).sqrt()
}

/// Regroupe par proximité (composantes connexes à `MERGE_DIST`) et mesure chaque groupe.
/// Composantes connexes des points à moins de `d` l'un de l'autre : l'étiquette de chaque point.
fn components(pts: &[(f64, f64)], d: f64) -> Vec<usize> {
    let mut comp: Vec<usize> = (0..pts.len()).collect();
    for i in 0..pts.len() {
        for j in 0..i {
            if dist(pts[i].0, pts[i].1, pts[j].0, pts[j].1) < d {
                let (a, b) = (comp[i], comp[j]);
                for c in comp.iter_mut() {
                    if *c == a {
                        *c = b;
                    }
                }
            }
        }
    }
    comp
}

/// Fusionne chaque amas de moins de `min` unités à l'amas le plus proche, quelle que soit la distance
/// (règle de Thibaud : les petits groupes se joignent au groupe de rôle similaire le plus proche).
/// Renvoie, par amas restant, le nombre d'unités absorbées (pour journaliser les fusions).
fn merge_small(cl: &mut Vec<Vec<usize>>, min: i64, n_of: &dyn Fn(&[usize]) -> i64, cen: &dyn Fn(&[usize]) -> (f64, f64)) -> Vec<i64> {
    let mut absorbed = vec![0; cl.len()];
    while cl.len() > 1 {
        let Some(k) = (0..cl.len()).filter(|&k| n_of(&cl[k]) < min).min_by_key(|&k| n_of(&cl[k])) else { break };
        let (kx, kz) = cen(&cl[k]);
        let d = |j: usize| {
            let (x, z) = cen(&cl[j]);
            dist(kx, kz, x, z)
        };
        let j = (0..cl.len()).filter(|&j| j != k).min_by(|&a, &b| d(a).partial_cmp(&d(b)).unwrap_or(std::cmp::Ordering::Equal)).unwrap_or(0);
        let small = cl.remove(k);
        let had = absorbed.remove(k);
        let j = if j > k { j - 1 } else { j };
        absorbed[j] += had + n_of(&small);
        cl[j].extend(small);
    }
    absorbed
}

pub fn groups(forces: &[ZoneForce], power: &Power) -> Vec<Group> {
    let zs: Vec<&ZoneForce> = forces.iter().filter(|f| f.land > 0).collect();
    let comp = components(&zs.iter().map(|z| (z.x, z.z)).collect::<Vec<_>>(), MERGE_DIST);
    let conf = power.conf.clamp(CONF_FLOOR, 1.0);
    let mut cl: Vec<Vec<usize>> = Vec::new();
    for (i, c) in comp.iter().enumerate() {
        match cl.iter_mut().find(|m| comp[m[0]] == *c) {
            Some(m) => m.push(i),
            None => cl.push(vec![i]),
        }
    }
    let n_of = |m: &[usize]| m.iter().map(|&i| zs[i].land).sum::<i64>();
    let cen = |m: &[usize]| {
        let n = n_of(m) as f64;
        (m.iter().map(|&i| zs[i].x * zs[i].land as f64).sum::<f64>() / n, m.iter().map(|&i| zs[i].z * zs[i].land as f64).sum::<f64>() / n)
    };
    let absorbed = merge_small(&mut cl, MIN_UNITS, &n_of, &cen);
    let mut out = Vec::new();
    for (m, &ab) in cl.iter().zip(&absorbed) {
        let (x, z) = cen(m);
        let r = m.iter().map(|&i| dist(zs[i].x, zs[i].z, x, z) + zs[i].r).fold(0.0, f64::max).clamp(R_MIN, R_MAX);
        let heavy = m.iter().max_by_key(|&&i| zs[i].land).map(|&i| zs[i].zone.clone()).unwrap_or_default();
        let (mut own, mut seen) = (Side::default(), Side::default());
        let mut near: Vec<String> = Vec::new();
        for &i in m {
            if let Some((o, _)) = power.zones.get(&zs[i].zone) {
                own.add(*o);
            }
            for nz in around(&zs[i].zone) {
                if !near.iter().any(|n| n == nz) {
                    near.push(nz.to_string());
                }
            }
        }
        for nz in &near {
            if let Some((_, e)) = power.zones.get(nz) {
                seen.add(*e);
            }
        }
        let est = seen.scale(1.0 / conf);
        out.push(Group {
            id: heavy,
            x,
            z,
            r,
            land: n_of(m),
            free: m.iter().map(|&i| zs[i].free).sum(),
            absorbed: ab,
            role: "",
            own,
            near,
            seen,
            est,
            ratio: ratio(own, est),
            ..Default::default()
        });
    }
    out.sort_by(|a, b| b.land.cmp(&a.land));
    out
}

/// Groupes aériens : par rôle (chasse, frappe), puis par proximité (`AIR_MERGE_DIST`). Un groupe de moins de
/// `AIR_MIN_UNITS` unités est fusionné au groupe du même rôle le plus proche, quelle que soit la distance.
/// Adversaire = anti-air ennemi VU autour du groupe (mobiles seulement : les défenses fixes ne sont pas vues,
/// c'est le flou voulu), estimé comme au sol ; force = DPS anti-air (chasse) ou sol (frappe) de nos unités.
pub fn air_groups(forces: &[ZoneForce], power: &Power) -> Vec<Group> {
    let conf = power.conf.clamp(CONF_FLOOR, 1.0);
    let mut out = Vec::new();
    for role in ["chasse", "frappe"] {
        let zs: Vec<(&ZoneForce, AirForce)> = forces
            .iter()
            .map(|f| (f, if role == "chasse" { f.chasse } else { f.frappe }))
            .filter(|(_, a)| a.n > 0)
            .collect();
        let comp = components(&zs.iter().map(|(_, a)| (a.x, a.z)).collect::<Vec<_>>(), AIR_MERGE_DIST);
        let mut cl: Vec<Vec<usize>> = Vec::new();
        for (i, c) in comp.iter().enumerate() {
            match cl.iter_mut().find(|m| comp[m[0]] == *c) {
                Some(m) => m.push(i),
                None => cl.push(vec![i]),
            }
        }
        let n_of = |m: &[usize]| m.iter().map(|&i| zs[i].1.n).sum::<i64>();
        let cen = |m: &[usize]| {
            let n = n_of(m) as f64;
            (m.iter().map(|&i| zs[i].1.x * zs[i].1.n as f64).sum::<f64>() / n, m.iter().map(|&i| zs[i].1.z * zs[i].1.n as f64).sum::<f64>() / n)
        };
        let absorbed = merge_small(&mut cl, AIR_MIN_UNITS, &n_of, &cen);
        for (m, &ab) in cl.iter().zip(&absorbed) {
            let (x, z) = cen(m);
            let r = m.iter().map(|&i| dist(zs[i].1.x, zs[i].1.z, x, z)).fold(0.0, f64::max).clamp(60.0, 200.0);
            let heavy = m.iter().max_by_key(|&&i| zs[i].1.n).map(|&i| zs[i].0.zone.clone()).unwrap_or_default();
            let (mut own, mut seen) = (Side::default(), Side::default());
            let mut near: Vec<String> = Vec::new();
            for &i in m {
                let zone = zs[i].0.zone.as_str();
                if let Some(a) = power.air.get(zone) {
                    own.add(if role == "chasse" { a.chasse } else { a.frappe });
                }
                for nz in around(zone) {
                    if !near.iter().any(|n| n == nz) {
                        near.push(nz.to_string());
                    }
                }
            }
            for nz in &near {
                if let Some(a) = power.air.get(nz) {
                    seen.add(a.aa_enemy);
                }
            }
            let est = seen.scale(1.0 / conf);
            out.push(Group {
                id: format!("{}-{}", role.to_uppercase(), heavy),
                x,
                z,
                r,
                land: n_of(m),
                free: n_of(m),
                absorbed: ab,
                role,
                own,
                near,
                seen,
                est,
                ratio: ratio(own, est),
                ..Default::default()
            });
        }
    }
    out.sort_by(|a, b| b.land.cmp(&a.land));
    out
}

/// Repli en cours d'un groupe.
#[derive(Clone, Debug)]
struct Active {
    id: String,
    role: &'static str,
    /// naval : axe de l'entrée (`sea`/`asw`), le rapport de sortie suit le même axe
    axis: &'static str,
    x: f64,
    z: f64,
    since: f64,
    cap_s: f64,
    ok: u32,
    /// menace qui a causé le repli : estimée à l'entrée, mise à jour seulement si de l'ennemi est revu autour de
    /// la zone d'origine (« pas de nouvelles » n'est pas « menace levée » : l'intel part avec le groupe)
    threat: Side,
    near: Vec<String>,
    /// le sim a accepté l'ordre ; sans accusé, aucune condition de sortie n'est évaluée
    acked: bool,
    waited: u32,
}

/// Ce que le pont montre au LLM et journalise pour un groupe.
#[derive(Clone, Debug)]
pub struct Eval {
    pub id: String,
    pub role: &'static str,
    pub axis: &'static str,
    pub pond: i64,
    pub x: f64,
    pub z: f64,
    pub r: f64,
    pub land: i64,
    pub ratio: f64,
    /// ennemis estimés autour du groupe (flou : vu ÷ part vue)
    pub est_n: f64,
    pub th: Thresholds,
    pub deficit: bool,
    pub active: bool,
    /// relevés consécutifs en déficit
    pub streak: u32,
    /// unités que le sim peut prendre (hors mission longue)
    pub free: i64,
    /// ennemi estimé et zones où on le cherche : base de la menace figée du repli
    est: Side,
    near: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct End {
    pub id: String,
    pub reason: &'static str,
}

#[derive(Default)]
pub struct Tracker {
    /// suit les groupes aériens (issue #111) au lieu des groupes terrestres
    pub air: bool,
    /// suit les flottes (issue #110) au lieu des groupes terrestres
    pub navy: bool,
    power: Option<Power>,
    active: Vec<Active>,
    streak: HashMap<String, u32>,
    /// groupes du relevé précédent : id → (unités, unités absorbées, x, z)
    /// groupes connus au relevé précédent, par uid
    known: HashMap<String, Known>,
    /// nom courant → uid (groupes du dernier relevé, plus ceux disparus à ce relevé)
    uids: HashMap<String, String>,
    next_uid: u32,
    /// groupe dont le sim a refusé le repli → nombre d'unités libres à ce moment : pas reproposé tant qu'il ne change pas
    blocked: HashMap<String, i64>,
    starts: Vec<f64>,
    hist: Vec<(f64, f64)>,
    rate: f64,
    /// repli général en cours : (depuis quand, relevés calmes consécutifs)
    general: Option<(f64, u32)>,
    /// part d'unités en déficit et seuils d'entrée / sortie du repli général
    pub share: f64,
    pub share_in: f64,
    pub share_out: f64,
    pub last: Vec<Eval>,
}

/// Un groupe au relevé précédent, pour lui rendre son uid au suivant (le nom, lui, change avec la zone).
#[derive(Clone, Debug)]
struct Known {
    name: String,
    role: &'static str,
    absorbed: i64,
    n: i64,
    x: f64,
    z: f64,
}

/// Changement d'existence d'un groupe d'un relevé au suivant. Pas de durée : c'est la comparaison des deux relevés.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub id: String,
    /// identifiant stable du groupe (`G<n>` sol, `A<n>` air), inchangé tant que le groupe vit, même si son nom change
    pub uid: String,
    /// « formé » : uid des groupes disparus à ce relevé dont il est le successeur (lignée)
    pub from: Vec<String>,
    /// « disparu » : uid du successeur
    pub successor_uid: Option<String>,
    /// "formé", "fusion" (absorbe de petits amas, était déjà sans absorption) ou "disparu"
    pub kind: &'static str,
    /// unités du groupe (au dernier relevé où il existait pour « disparu »)
    pub n: i64,
    pub absorbed: i64,
    pub x: f64,
    pub z: f64,
    /// « disparu » : groupe de même rôle encore présent à moins de `merge_dist × 1,5` (renommage, dispersion), sinon aucun
    pub successor: Option<String>,
}

/// Résultat d'un relevé : replis terminés, et transitions de déficit par groupe (pour d'autres déclencheurs).
#[derive(Debug, Default, PartialEq)]
pub struct Update {
    pub ends: Vec<End>,
    /// formation, fusion de petits groupes, disparition : pour le journal (aucun effet sur les décisions)
    pub changes: Vec<Change>,
    /// groupes passés de stable à déficit à ce relevé
    pub entered: Vec<String>,
    /// groupes sortis du déficit à ce relevé
    pub left: Vec<String>,
    /// le repli général se termine à ce relevé (raison)
    pub general_end: Option<&'static str>,
}

/// Parmi les groupes entrés en déficit (`pending`), ceux qui y sont toujours sans repli en cours :
/// l'état fait foi, aucun délai. Un groupe sorti, détruit ou déjà en repli quitte la liste.
pub fn still_in_deficit(pending: &[String], trackers: &[&Tracker]) -> Vec<String> {
    pending
        .iter()
        .filter(|id| trackers.iter().any(|t| t.deficits().iter().any(|e| &e.id == *id)))
        .cloned()
        .collect()
}

impl Tracker {
    pub fn new(air: bool) -> Self {
        Tracker { air, ..Default::default() }
    }

    /// Suivi des flottes d'une IA.
    pub fn naval() -> Self {
        Tracker { navy: true, ..Default::default() }
    }

    /// part vue de l'ennemi pour ce suivi
    fn conf_of(&self, p: &Power) -> f64 {
        if self.navy { p.conf_nav } else { p.conf }
    }

    fn min_units(&self) -> i64 {
        if self.air { AIR_MIN_UNITS } else { MIN_UNITS }
    }

    fn merge_dist(&self) -> f64 {
        if self.air { AIR_MERGE_DIST } else { MERGE_DIST }
    }

    fn flips(&mut self, now: f64) -> u32 {
        self.starts.retain(|t| now - t < FLIP_WINDOW_S);
        self.starts.len() as u32
    }

    /// Unités terrestres ajoutées par minute sur la fenêtre (1 au minimum : cadence inconnue).
    fn measure_rate(&mut self, now: f64, total: f64) {
        self.hist.push((now, total));
        self.hist.retain(|(t, _)| now - t <= RATE_WINDOW_S);
        let t0 = self.hist[0].0;
        let low = self.hist.iter().map(|(_, n)| *n).fold(f64::MAX, f64::min);
        self.rate = if now - t0 < 30.0 { 1.0 } else { ((total - low) / ((now - t0) / 60.0)).max(1.0) };
    }

    /// Nouveau relevé. `power` = None entre deux mesures de puissance : rien n'est évalué, car `forces` change à chaque
    /// relevé et la puissance par zone date de la dernière mesure (groupe vu dans une zone sans puissance : R = 0 à tort,
    /// partie 28254878). Groupes, déficits et sorties ne bougent donc qu'aux relevés où les deux sont du même instant.
    /// Retourne les replis à terminer ; `self.last` donne l'évaluation de chaque groupe.
    pub fn update(&mut self, now: f64, forces: &[ZoneForce], power: Option<Power>, killed: i64, lost: i64) -> Update {
        let Some(p) = power else {
            return Update::default();
        };
        self.power = Some(p.clone());
        let gs = if self.air {
            air_groups(forces, &p)
        } else if self.navy {
            navy::fleets(&p)
        } else {
            groups(forces, &p)
        };
        let total: f64 = gs.iter().map(|g| g.land as f64).sum();
        self.measure_rate(now, total);
        let press = pressure(killed, lost);
        let flips = self.flips(now);
        let th = thresholds(self.conf_of(&p), press, flips);
        let mut up = Update::default();
        let mut evals = Vec::new();
        let mut keep = Vec::new();
        let mut streaks = HashMap::new();
        for g in &gs {
            if g.land < self.min_units() {
                continue;
            }
            // déficit = mesuré ET réalisable : le pont ne propose jamais un repli que le sim ne peut pas exécuter
            let deficit = g.ratio < th.enter && g.seen.n > 0.0 && g.free >= self.min_units() && self.blocked.get(&g.id) != Some(&g.free);
            let streak = if deficit { self.streak.get(&g.id).copied().unwrap_or(0) + 1 } else { 0 };
            streaks.insert(g.id.clone(), streak);
            let md = self.merge_dist() * 1.5;
            let act = self.active.iter().position(|a| a.id == g.id || (a.role == g.role && a.axis.is_empty() == g.axis.is_empty() && dist(a.x, a.z, g.x, g.z) < md));
            if let Some(k) = act {
                let mut a = self.active.remove(k);
                a.x = g.x;
                a.z = g.z;
                let mut reason = None;
                if !a.acked {
                    // le sim n'a rien répondu depuis l'ordre : on renonce au bout de 2 mesures
                    a.waited += 1;
                    if a.waited >= CONFIRM {
                        reason = Some("sans accusé du sim");
                    }
                } else {
                    // la menace figée ne change que si de l'ennemi est revu autour de la zone d'origine
                    let e = p.seen_near(&a.near);
                    if e.n > 0.0 {
                        a.threat = e.scale(1.0 / self.conf_of(&p).clamp(CONF_FLOOR, 1.0));
                    }
                    let own = match a.axis {
                        "sea" => g.own_sea,
                        "asw" => g.own_sub,
                        _ => g.own,
                    };
                    let r = ratio(own, a.threat);
                    a.ok = if r >= th.exit { a.ok + 1 } else { 0 };
                    reason = if now - a.since >= a.cap_s {
                        Some("plafond de sécurité")
                    } else if a.ok >= CONFIRM {
                        Some("force reconstituée")
                    } else if r >= th.enter && killed >= lost && lost + killed > 0 {
                        Some("bilan renversé")
                    } else {
                        None
                    };
                }
                match reason {
                    Some(r) => up.ends.push(End { id: a.id.clone(), reason: r }),
                    None => keep.push(a),
                }
            }
            let before = self.last.iter().any(|e| e.id == g.id && e.deficit);
            if deficit && !before {
                up.entered.push(g.id.clone());
            }
            if !deficit && before {
                up.left.push(g.id.clone());
            }
            evals.push(Eval {
                id: g.id.clone(),
                role: g.role,
                axis: g.axis,
                pond: g.pond,
                x: g.x,
                z: g.z,
                r: g.r,
                land: g.land,
                ratio: g.ratio,
                est_n: g.est.n,
                th,
                deficit,
                active: keep.iter().any(|a| a.id == g.id),
                streak,
                free: g.free,
                est: g.est,
                near: g.near.clone(),
            });
        }
        // repli dont le groupe n'existe plus (détruit ou sous le minimum) : on le clôt
        for a in std::mem::take(&mut self.active) {
            up.ends.push(End { id: a.id, reason: "groupe disparu" });
        }
        // une levée de blocage : le groupe a changé de taille libre, ou n'existe plus
        let sizes: HashMap<String, i64> = evals.iter().map(|e| (e.id.clone(), e.free)).collect();
        self.blocked.retain(|id, f| sizes.get(id) == Some(f));
        self.active = keep;
        self.streak = streaks;
        let total: f64 = evals.iter().map(|e| e.land as f64).sum();
        let def: f64 = evals.iter().filter(|e| e.deficit).map(|e| e.land as f64).sum();
        self.share = if total > 0.0 { def / total } else { 0.0 };
        (self.share_in, self.share_out) = general_thresholds(self.conf_of(&p), press, flips);
        if let Some((since, calm)) = self.general {
            let calm = if self.share <= self.share_out { calm + 1 } else { 0 };
            self.general = Some((since, calm));
            up.general_end = if evals.is_empty() {
                Some("groupe disparu")
            } else if calm >= CONFIRM {
                Some("forces reconstituées")
            } else if now - since >= GENERAL_CAP_S {
                Some("plafond de sécurité")
            } else {
                None
            };
            if up.general_end.is_some() {
                self.general = None;
            }
        }
        // existence des groupes : comparaison des deux derniers relevés. Un groupe garde son uid s'il est, au relevé suivant,
        // le plus proche (même rôle, à moins de `merge_dist × 1,5`) d'un groupe connu : le nom, lui, suit la zone la plus lourde.
        let cur: Vec<&Group> = gs.iter().filter(|g| g.land >= self.min_units()).collect();
        let md = self.merge_dist() * 1.5;
        let mut pairs: Vec<(f64, &String, usize)> = Vec::new();
        for (uid, k) in &self.known {
            for (i, g) in cur.iter().enumerate() {
                let d = dist(k.x, k.z, g.x, g.z);
                if k.role == g.role && d < md {
                    pairs.push((d, uid, i));
                }
            }
        }
        pairs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.1.cmp(b.1)));
        let mut cur_uid: Vec<Option<String>> = vec![None; cur.len()];
        let mut taken: Vec<&String> = Vec::new();
        for (_, uid, i) in pairs {
            if cur_uid[i].is_none() && !taken.contains(&uid) {
                cur_uid[i] = Some(uid.clone());
                taken.push(uid);
            }
        }
        let prefix = if self.air {
            'A'
        } else if self.navy {
            'N'
        } else {
            'G'
        };
        for u in cur_uid.iter_mut() {
            if u.is_none() {
                self.next_uid += 1;
                *u = Some(format!("{prefix}{}", self.next_uid));
            }
        }
        let cur_uid: Vec<String> = cur_uid.into_iter().flatten().collect();
        let mut gone: Vec<(&String, &Known)> = self.known.iter().filter(|(u, _)| !cur_uid.contains(u)).collect();
        gone.sort_by(|a, b| a.0.cmp(b.0));
        // successeur d'un disparu : groupe de même rôle encore présent à proximité (renommage, dispersion, absorption)
        let succ: Vec<Option<usize>> = gone
            .iter()
            .map(|(_, k)| {
                (0..cur.len())
                    .filter(|&i| cur[i].role == k.role)
                    .map(|i| (i, dist(k.x, k.z, cur[i].x, cur[i].z)))
                    .filter(|(_, d)| *d < md)
                    .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
                    .map(|(i, _)| i)
            })
            .collect();
        for (i, g) in cur.iter().enumerate() {
            let prev = self.known.get(&cur_uid[i]);
            let kind = match prev {
                None => Some("formé"),
                Some(k) if g.absorbed > 0 && k.absorbed == 0 => Some("fusion"),
                _ => None,
            };
            if let Some(kind) = kind {
                let from = gone.iter().zip(&succ).filter(|(_, s)| **s == Some(i)).map(|((u, _), _)| (*u).clone()).collect();
                up.changes.push(Change { id: g.id.clone(), uid: cur_uid[i].clone(), from, kind, n: g.land, absorbed: g.absorbed, x: g.x, z: g.z, successor: None, successor_uid: None });
            }
        }
        for ((uid, k), s) in gone.iter().zip(&succ) {
            let (successor, successor_uid) = match s {
                Some(i) => (Some(cur[*i].id.clone()), Some(cur_uid[*i].clone())),
                None => (None, None),
            };
            up.changes.push(Change { id: k.name.clone(), uid: (*uid).clone(), from: Vec::new(), kind: "disparu", n: k.n, absorbed: k.absorbed, x: k.x, z: k.z, successor, successor_uid });
        }
        let mut uids: HashMap<String, String> = gone.iter().map(|(u, k)| (k.name.clone(), (*u).clone())).collect();
        for (g, u) in cur.iter().zip(&cur_uid) {
            uids.insert(g.id.clone(), u.clone());
        }
        let now_known: HashMap<String, Known> =
            cur.iter().zip(&cur_uid).map(|(g, u)| (u.clone(), Known { name: g.id.clone(), role: g.role, absorbed: g.absorbed, n: g.land, x: g.x, z: g.z })).collect();
        self.uids = uids;
        self.known = now_known;
        self.last = evals;
        up
    }

    /// uid du groupe de ce nom (ou « ? » s'il n'est pas suivi) pour les lignes du journal.
    pub fn uid(&self, name: &str) -> &str {
        self.uids.get(name).map_or("?", |u| u.as_str())
    }

    pub fn general_active(&self) -> bool {
        self.general.is_some()
    }

    /// Le repli général est-il justifié maintenant ? (part en déficit au-dessus du seuil d'entrée)
    pub fn general_feasible(&self) -> bool {
        self.general.is_none() && !self.deficits().is_empty() && self.share >= self.share_in
    }

    /// Passe en repli général. Err = raison du refus.
    pub fn start_general(&mut self, now: f64) -> Result<(), String> {
        if self.general.is_some() {
            return Err("l'armée est déjà en repli général".into());
        }
        if !self.general_feasible() {
            return Err(format!(
                "repli général injustifié : {:.0} % des unités en déficit, seuil {:.0} %",
                100.0 * self.share,
                100.0 * self.share_in
            ));
        }
        self.general = Some((now, 0));
        Ok(())
    }

    /// Groupes en déficit (candidats au repli, dans l'ordre : le plus faible rapport d'abord).
    pub fn deficits(&self) -> Vec<&Eval> {
        let mut v: Vec<&Eval> = self.last.iter().filter(|e| e.deficit && !e.active).collect();
        v.sort_by(|a, b| a.ratio.partial_cmp(&b.ratio).unwrap_or(std::cmp::Ordering::Equal));
        v
    }

    /// Commence le repli du groupe `id` (ou, sans nom, du plus faible en déficit). Err = raison du refus.
    pub fn start(&mut self, now: f64, id: Option<&str>) -> Result<Eval, String> {
        let cand = match id {
            Some(id) => self
                .last
                .iter()
                .find(|e| e.id.eq_ignore_ascii_case(id))
                .ok_or_else(|| format!("aucun groupe {} de {} unités ou plus nommé {id}", if self.air { "aérien" } else if self.navy { "naval" } else { "terrestre" }, self.min_units()))?,
            None => *self.deficits().first().ok_or("aucun groupe en déficit")?,
        };
        if cand.active {
            return Err(format!("le groupe {} est déjà en repli", cand.id));
        }
        if !cand.deficit {
            return Err(format!(
                "le groupe {} n'est pas en déficit (rapport {:.2} ≥ seuil {:.2}) : pas de repli",
                cand.id, cand.ratio, cand.th.enter
            ));
        }
        let e = cand.clone();
        let cap_s = safety_cap(e.land as f64, e.ratio, e.th.exit, self.rate);
        self.active.push(Active {
            id: e.id.clone(),
            role: e.role,
            axis: e.axis,
            x: e.x,
            z: e.z,
            since: now,
            cap_s,
            ok: 0,
            threat: e.est,
            near: e.near.clone(),
            acked: false,
            waited: 0,
        });
        self.starts.push(now);
        if let Some(l) = self.last.iter_mut().find(|l| l.id == e.id) {
            l.active = true;
        }
        Ok(e)
    }

    /// Le sim a accepté le repli : les conditions de sortie s'évaluent à partir de maintenant.
    pub fn ack(&mut self, id: &str) {
        if let Some(a) = self.active.iter_mut().find(|a| a.id == id) {
            a.acked = true;
        }
    }

    /// Le sim a refusé le repli : il n'a jamais eu lieu. Le groupe n'est reproposé que si son nombre d'unités libres change.
    pub fn refuse(&mut self, id: &str) {
        if let Some(k) = self.active.iter().position(|a| a.id == id) {
            self.active.remove(k);
            self.starts.pop();
            if let Some(l) = self.last.iter_mut().find(|l| l.id == id) {
                l.active = false;
                self.blocked.insert(id.to_string(), l.free);
            }
        }
    }

    /// Plafond de sécurité du repli en cours d'un groupe (s), pour le sim.
    pub fn cap_of(&self, id: &str) -> Option<f64> {
        self.active.iter().find(|a| a.id == id).map(|a| a.cap_s)
    }

    #[cfg(test)]
    pub fn is_active(&self, id: &str) -> bool {
        self.active.iter().any(|a| a.id == id)
    }

    /// Groupes à replier sans LLM : en déficit depuis `CONFIRM` relevés.
    pub fn auto_candidates(&self) -> Vec<String> {
        self.deficits().iter().filter(|e| e.streak >= CONFIRM).map(|e| e.id.clone()).collect()
    }
}

#[cfg(test)]
mod tests;
