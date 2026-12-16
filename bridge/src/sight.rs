//! Fraîcheur du renseignement d'équipe et éclairage automatique (issue « cibles vues »).
//!
//! Tout est dans le pont : le sim n'envoie que des relevés instantanés (blobs vus depuis moins de 10 s,
//! mobiles par zone vus depuis moins de 30 s). Le pont en tire :
//! 1. un âge et un état par zone et par blob, affichés dans le prompt ;
//! 2. une vérification d'une frappe décidée seule contre le DERNIER relevé, avec repli sur la zone voisine ;
//! 3. une machine à états d'éclairage de la part de l'air mal connue.
//!
//! Aucun bruit artificiel : le flou ne vient que de l'intel incomplète.
//!
//! Zone (mobiles ennemis) : Frais → Périmé → Absent.
//!   confirmée  = un blob s'y trouve au relevé, OU le nombre de mobiles y a augmenté, OU elle apparaît ;
//!                un relevé qui ne confirme pas laisse la dernière confirmation en place.
//!   Frais      = dernière confirmation ≤ `stale_after_s` ; Périmé = au-delà ; Absent = 0 mobile au relevé.
//!   stale_after_s = clamp(1.5·période d'état + 10, 15, 30) : un relevé + une marge pour la réponse du modèle.
//!                   30 s = fenêtre du sim (RECENT), plafond de sécurité : au-delà le sim lui-même refuse.
//!   Limite connue : un petit groupe stable (sous le seuil de blob) n'est jamais « reconfirmé » et passe
//!   Périmé ; le refus propose alors la zone voisine ou un blob.
//! Blob : présent au dernier relevé ou absent (refus immédiat).
//!
//! Éclairage (par IA, état Repos → Éclaire(zone) → Repos), déclenché par `share.air` (part vue de l'air) :
//!   entrée = clamp(0.3 + 0.3·q, 0.3, 0.6)   q = clamp(air ennemi vu ÷ notre air, 0, 1)
//!   marge  = clamp(0.1 + 0.05·éclairages sur 10 min, 0.1, 0.3)    sortie = entrée + marge
//!   Éclaire(Z) finit quand : part ≥ sortie (la liste des zones essayées est vidée), OU Z est vue (Frais,
//!   mobiles > 0), OU plafond `LIGHT_CAP_S` (= durée maximale d'un trajet d'éclaireur du sim).
//!   Une zone déjà éclairée sans amélioration n'est pas relancée tant que la part reste sous la sortie.
//!   Choix de la zone : zones déjà vues avec ennemis et ni Fraîches ni confirmées, air d'abord, puis les
//!   plus récentes ; à défaut, voisines (grille 3×3) d'une zone Fraîche jamais vue.

use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};

pub const STALE_MIN_S: f64 = 15.0;
pub const STALE_MAX_S: f64 = 30.0;
pub const LIGHT_CAP_S: f64 = 240.0;
const LIGHT_WINDOW_S: f64 = 600.0;
const ZONES: [&str; 9] = ["NO", "N", "NE", "O", "C", "E", "SO", "S", "SE"];

fn ival(v: &Value, k: &str) -> i64 {
    v[k].as_i64().unwrap_or(0)
}

/// (colonne, ligne) d'une zone de la grille 3×3.
fn cell(z: &str) -> Option<(i64, i64)> {
    ZONES.iter().position(|n| *n == z).map(|i| ((i % 3) as i64, (i / 3) as i64))
}

fn dist(a: &str, b: &str) -> i64 {
    match (cell(a), cell(b)) {
        (Some(p), Some(q)) => (p.0 - q.0).abs().max((p.1 - q.1).abs()),
        _ => 9,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ZoneState {
    Fresh,
    Stale,
    Absent,
}

#[derive(Clone, Debug, Default)]
struct ZoneSeen {
    mob: i64,
    air: i64,
    land: i64,
    naval: i64,
    confirmed: i64,
    /// jamais vue avec des ennemis mobiles : faux ; sert à choisir où éclairer
    ever: bool,
    air_ever: i64,
}

#[derive(Clone, Debug)]
struct BlobSeen {
    first: i64,
    zone: String,
}

#[derive(Clone, Debug, Default)]
pub struct Sight {
    tick: i64,
    period_s: f64,
    zones: HashMap<String, ZoneSeen>,
    blobs: HashMap<i64, BlobSeen>,
    /// dernière zone connue des blobs disparus (pour proposer le voisinage)
    lost: HashMap<i64, String>,
}

/// Refus d'une frappe sur une cible plus vue, avec la proposition de repli.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal {
    pub why: String,
    pub alt: Option<String>,
}

impl Refusal {
    pub fn text(&self) -> String {
        match &self.alt {
            Some(a) => format!("{} ; à la place : {a}", self.why),
            None => self.why.clone(),
        }
    }
}

pub fn stale_after_s(period_s: f64) -> f64 {
    (1.5 * period_s + 10.0).clamp(STALE_MIN_S, STALE_MAX_S)
}

impl Sight {
    /// Intègre un relevé d'équipe (`intel` d'une IA) pris au tick `tick`, période d'état `period_s`.
    pub fn update(&mut self, tick: i64, period_s: f64, intel: &Value) {
        if tick < self.tick {
            return;
        }
        self.period_s = period_s;
        let mut blob_zones: HashSet<String> = HashSet::new();
        let mut seen_blobs: HashMap<i64, BlobSeen> = HashMap::new();
        for b in intel["blobs"].as_array().into_iter().flatten() {
            let id = ival(b, "id");
            let zone = b["zone"].as_str().unwrap_or("").to_string();
            blob_zones.insert(zone.clone());
            let first = self.blobs.get(&id).map_or(tick, |p| p.first);
            seen_blobs.insert(id, BlobSeen { first, zone });
        }
        for (id, b) in &self.blobs {
            if !seen_blobs.contains_key(id) {
                self.lost.insert(*id, b.zone.clone());
            }
        }
        self.blobs = seen_blobs;
        let mut present: HashSet<String> = HashSet::new();
        for z in intel["zones"].as_array().into_iter().flatten() {
            let name = z["z"].as_str().unwrap_or("").to_string();
            let mob = z["mob"].as_i64().unwrap_or_else(|| {
                ival(z, "land") + ival(z, "air") + ival(z, "naval") + ival(z, "eng") + ival(z, "exp")
            });
            let e = self.zones.entry(name.clone()).or_default();
            if mob > 0 {
                present.insert(name.clone());
                if mob > e.mob || !e.ever || blob_zones.contains(&name) || e.mob == 0 {
                    e.confirmed = tick;
                }
                e.ever = true;
                e.air_ever = e.air_ever.max(ival(z, "air"));
            }
            e.mob = mob;
            e.air = ival(z, "air");
            e.land = ival(z, "land");
            e.naval = ival(z, "naval");
        }
        for (name, e) in self.zones.iter_mut() {
            if !present.contains(name) {
                e.mob = 0;
                e.air = 0;
                e.land = 0;
                e.naval = 0;
            }
        }
        self.tick = tick;
    }

    pub fn zone_state(&self, zone: &str) -> ZoneState {
        match self.zones.get(zone) {
            Some(e) if e.mob > 0 => {
                if self.zone_age_s(zone) <= stale_after_s(self.period_s) {
                    ZoneState::Fresh
                } else {
                    ZoneState::Stale
                }
            }
            _ => ZoneState::Absent,
        }
    }

    /// Secondes de jeu depuis la dernière confirmation de la zone.
    pub fn zone_age_s(&self, zone: &str) -> f64 {
        self.zones.get(zone).map_or(0.0, |e| (self.tick - e.confirmed).max(0) as f64 / 10.0)
    }

    pub fn blob_present(&self, id: i64) -> bool {
        self.blobs.contains_key(&id)
    }

    /// Secondes de suivi continu d'un blob.
    pub fn blob_tracked_s(&self, id: i64) -> Option<f64> {
        self.blobs.get(&id).map(|b| (self.tick - b.first).max(0) as f64 / 10.0)
    }

    /// Mention ajoutée à la ligne d'une zone dans le prompt.
    pub fn zone_note(&self, zone: &str) -> String {
        match self.zone_state(zone) {
            ZoneState::Absent => String::new(),
            ZoneState::Fresh => format!(" [confirmée il y a {:.0} s]", self.zone_age_s(zone)),
            ZoneState::Stale => format!(
                " [PÉRIMÉE : aucune confirmation depuis {:.0} s, ne la frappe pas]",
                self.zone_age_s(zone)
            ),
        }
    }

    /// Mention ajoutée à la ligne d'un blob dans le prompt.
    pub fn blob_note(&self, id: i64) -> String {
        match self.blob_tracked_s(id) {
            Some(s) => format!(" [vu au dernier relevé, suivi depuis {s:.0} s]"),
            None => String::new(),
        }
    }

    /// Meilleure zone de repli : la plus proche de `from` parmi les zones Fraîches avec mobiles.
    fn nearest_fresh(&self, from: &str, skip: &str) -> Option<String> {
        let mut c: Vec<(&String, i64)> = self
            .zones
            .keys()
            .filter(|n| n.as_str() != skip && self.zone_state(n) == ZoneState::Fresh)
            .map(|n| (n, dist(from, n)))
            .collect();
        c.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(b.0)));
        let (n, _) = c.first()?;
        let e = &self.zones[*n];
        Some(format!(
            "zone {n} ({} mobile(s) vus : terre {}, air {}, mer {})",
            e.mob, e.land, e.air, e.naval
        ))
    }

    pub fn check_blob(&self, id: i64) -> Result<(), Refusal> {
        if self.blob_present(id) {
            return Ok(());
        }
        Err(Refusal {
            why: format!("blob {id} absent du dernier relevé d'équipe (disparu ou plus vu)"),
            alt: self.nearest_fresh(self.lost.get(&id).map_or("C", |z| z.as_str()), ""),
        })
    }

    pub fn check_zone(&self, zone: &str) -> Result<(), Refusal> {
        match self.zone_state(zone) {
            ZoneState::Fresh => Ok(()),
            ZoneState::Stale => Err(Refusal {
                why: format!(
                    "zone {zone} périmée : aucune confirmation depuis {:.0} s (seuil {:.0} s)",
                    self.zone_age_s(zone),
                    stale_after_s(self.period_s)
                ),
                alt: self.nearest_fresh(zone, zone),
            }),
            ZoneState::Absent => Err(Refusal {
                why: format!("zone {zone} : aucun ennemi mobile au dernier relevé d'équipe"),
                alt: self.nearest_fresh(zone, zone),
            }),
        }
    }
}

/// Seuil d'entrée de l'éclairage (voir l'en-tête).
pub fn light_enter(enemy_air: i64, our_air: i64) -> f64 {
    let q = (enemy_air as f64 / our_air.max(1) as f64).clamp(0.0, 1.0);
    (0.3 + 0.3 * q).clamp(0.3, 0.6)
}

pub fn light_exit(enter: f64, recent: usize) -> f64 {
    enter + (0.1 + 0.05 * recent as f64).clamp(0.1, 0.3)
}

#[derive(Clone, Debug, PartialEq)]
pub enum LightEvent {
    /// envoyer un éclaireur vers `zone` (part, seuil d'entrée)
    Start { zone: String, share: f64, enter: f64 },
    End { zone: String, reason: &'static str },
}

#[derive(Clone, Debug, Default)]
pub struct Lighting {
    active: Option<(String, f64)>,
    tried: HashSet<String>,
    sent: VecDeque<f64>,
}

impl Lighting {
    #[cfg(test)]
    pub fn active(&self) -> Option<&str> {
        self.active.as_ref().map(|a| a.0.as_str())
    }

    /// Un pas à chaque relevé. `share` = `share.air` ; `scouts` = éclaireurs libres de l'IA.
    pub fn step(
        &mut self,
        sight: &Sight,
        now_s: f64,
        share: Option<f64>,
        enemy_air: i64,
        our_air: i64,
        scouts: i64,
    ) -> Vec<LightEvent> {
        let mut out = Vec::new();
        let Some(share) = share else {
            return out;
        };
        while self.sent.front().is_some_and(|t| now_s - t > LIGHT_WINDOW_S) {
            self.sent.pop_front();
        }
        let enter = light_enter(enemy_air, our_air);
        let exit = light_exit(enter, self.sent.len());
        if let Some((zone, since)) = self.active.clone() {
            let reason = if share >= exit {
                Some("part vue rétablie")
            } else if sight.zone_state(&zone) == ZoneState::Fresh && sight.zone_age_s(&zone) < now_s - since {
                Some("zone vue")
            } else if now_s - since >= LIGHT_CAP_S {
                Some("plafond de sécurité")
            } else {
                None
            };
            if let Some(reason) = reason {
                self.active = None;
                if share >= exit {
                    self.tried.clear();
                } else {
                    self.tried.insert(zone.clone());
                }
                out.push(LightEvent::End { zone, reason });
            }
            return out;
        }
        if share >= exit {
            self.tried.clear();
            return out;
        }
        if share < enter && scouts > 0 {
            if let Some(zone) = self.pick(sight) {
                self.active = Some((zone.clone(), now_s));
                self.sent.push_back(now_s);
                out.push(LightEvent::Start { zone, share, enter });
            }
        }
        out
    }

    fn pick(&self, sight: &Sight) -> Option<String> {
        let ok = |n: &str| !self.tried.contains(n) && sight.zone_state(n) != ZoneState::Fresh;
        let mut hist: Vec<(&String, &ZoneSeen)> =
            sight.zones.iter().filter(|(n, e)| e.ever && ok(n)).collect();
        hist.sort_by(|a, b| {
            b.1.air_ever
                .cmp(&a.1.air_ever)
                .then(b.1.confirmed.cmp(&a.1.confirmed))
                .then(a.0.cmp(b.0))
        });
        if let Some((n, _)) = hist.first() {
            return Some((*n).clone());
        }
        let fresh: Vec<&String> = sight
            .zones
            .keys()
            .filter(|n| sight.zone_state(n) == ZoneState::Fresh)
            .collect();
        ZONES
            .iter()
            .filter(|n| ok(n) && !sight.zones.get(**n).is_some_and(|e| e.ever))
            .find(|n| fresh.iter().any(|f| dist(f, n) == 1))
            .map(|n| n.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn z(name: &str, land: i64, air: i64) -> Value {
        json!({"z": name, "land": land, "air": air, "naval": 0, "eng": 0, "exp": 0, "struct": 0, "mob": land + air})
    }

    #[test]
    fn stale_threshold_is_bounded_and_scales_with_period() {
        assert_eq!(stale_after_s(5.0), 17.5);
        assert_eq!(stale_after_s(10.0), 25.0);
        assert_eq!(stale_after_s(15.0), 30.0);
        assert_eq!(stale_after_s(60.0), 30.0);
        assert_eq!(stale_after_s(0.0), 15.0);
    }

    #[test]
    fn blob_gone_is_refused_with_fresh_neighbour() {
        let mut s = Sight::default();
        s.update(100, 10.0, &json!({"blobs": [{"id": 3, "zone": "E"}], "zones": [z("E", 10, 0), z("NE", 4, 0)]}));
        assert!(s.check_blob(3).is_ok());
        s.update(200, 10.0, &json!({"blobs": [], "zones": [z("NE", 6, 0)]}));
        let r = s.check_blob(3).unwrap_err();
        assert!(r.why.contains("blob 3"));
        assert!(r.alt.unwrap().starts_with("zone NE"));
    }

    #[test]
    fn zone_goes_stale_without_confirmation_then_absent() {
        let mut s = Sight::default();
        s.update(0, 10.0, &json!({"zones": [z("O", 5, 0)]}));
        assert_eq!(s.zone_state("O"), ZoneState::Fresh);
        // même effectif, pas de blob : pas de confirmation
        for t in [100, 200] {
            s.update(t, 10.0, &json!({"zones": [z("O", 5, 0)]}));
        }
        assert_eq!(s.zone_state("O"), ZoneState::Fresh); // 20 s ≤ 25 s
        s.update(300, 10.0, &json!({"zones": [z("O", 5, 0)]}));
        assert_eq!(s.zone_state("O"), ZoneState::Stale); // 30 s
        assert!(s.check_zone("O").unwrap_err().why.contains("périmée"));
        // une arrivée confirme de nouveau
        s.update(400, 10.0, &json!({"zones": [z("O", 7, 0)]}));
        assert_eq!(s.zone_state("O"), ZoneState::Fresh);
        s.update(500, 10.0, &json!({"zones": []}));
        assert_eq!(s.zone_state("O"), ZoneState::Absent);
        assert!(s.check_zone("O").unwrap_err().why.contains("aucun ennemi"));
    }

    #[test]
    fn blob_in_zone_keeps_it_fresh() {
        let mut s = Sight::default();
        for t in (0..=500).step_by(100) {
            s.update(t, 10.0, &json!({"blobs": [{"id": 1, "zone": "C"}], "zones": [z("C", 12, 0)]}));
        }
        assert_eq!(s.zone_state("C"), ZoneState::Fresh);
        assert_eq!(s.blob_tracked_s(1), Some(50.0));
    }

    #[test]
    fn light_thresholds_bounded() {
        assert_eq!(light_enter(0, 10), 0.3);
        assert_eq!(light_enter(50, 10), 0.6);
        assert!((light_enter(5, 10) - 0.45).abs() < 1e-9);
        assert!((light_exit(0.3, 0) - 0.4).abs() < 1e-9);
        assert!((light_exit(0.3, 99) - 0.6).abs() < 1e-9);
    }

    #[test]
    fn lighting_state_machine_until_share_recovers() {
        let mut s = Sight::default();
        s.update(0, 10.0, &json!({"zones": [z("E", 5, 3), z("N", 2, 0)]}));
        s.update(100, 10.0, &json!({"zones": [z("N", 2, 0)]})); // E n'est plus vue
        let mut l = Lighting::default();
        // part basse, éclaireur libre : on éclaire E (air déjà vu)
        let ev = l.step(&s, 10.0, Some(0.2), 4, 10, 1);
        assert!(matches!(&ev[0], LightEvent::Start { zone, .. } if zone == "E"));
        // tant que rien ne change : état conservé, aucun nouvel envoi
        assert!(l.step(&s, 20.0, Some(0.2), 4, 10, 1).is_empty());
        assert_eq!(l.active(), Some("E"));
        // la part remonte au-dessus de la sortie : fin, essais vidés
        let ev = l.step(&s, 30.0, Some(0.9), 4, 10, 1);
        assert_eq!(ev, vec![LightEvent::End { zone: "E".into(), reason: "part vue rétablie" }]);
        assert_eq!(l.active(), None);
    }

    #[test]
    fn lighting_cap_and_no_repeat_on_same_zone() {
        let mut s = Sight::default();
        s.update(0, 10.0, &json!({"zones": [z("E", 5, 3)]}));
        s.update(100, 10.0, &json!({"zones": []}));
        let mut l = Lighting::default();
        assert_eq!(l.step(&s, 10.0, Some(0.1), 0, 10, 1).len(), 1);
        let ev = l.step(&s, 10.0 + LIGHT_CAP_S, Some(0.1), 0, 10, 1);
        assert_eq!(ev, vec![LightEvent::End { zone: "E".into(), reason: "plafond de sécurité" }]);
        // E est dans les zones essayées : plus de candidat, rien n'est relancé
        assert!(l.step(&s, 300.0, Some(0.1), 0, 10, 1).is_empty());
    }

    #[test]
    fn no_scout_or_no_share_means_no_lighting() {
        let mut s = Sight::default();
        s.update(0, 10.0, &json!({"zones": [z("E", 5, 3)]}));
        s.update(100, 10.0, &json!({"zones": []}));
        let mut l = Lighting::default();
        assert!(l.step(&s, 10.0, Some(0.1), 0, 10, 0).is_empty());
        assert!(l.step(&s, 10.0, None, 0, 10, 1).is_empty());
        // part correcte : pas d'éclairage
        assert!(l.step(&s, 10.0, Some(0.8), 0, 10, 1).is_empty());
    }
}
