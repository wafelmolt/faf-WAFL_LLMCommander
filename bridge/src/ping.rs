//! Réponse aux signaux (pings) des joueurs : logique pure, testable hors jeu (issue #122).
//!
//! - A : l'ordre réellement pris par le pilote DLAI est lu dans sa propre phrase de chat ;
//!   le LLM le décrit sans le contredire.
//! - B : l'IA qui répond est l'alliée dont les forces sont les plus proches de la zone signalée.
//! - C : un signal (zone, type) est « traité » tant que la situation de la zone n'a pas changé ;
//!   plafond de sécurité seul en durée.

use std::time::Duration;

/// Sans réponse de DLAI après ce délai (cooldown de 30 s de DLAI, aucune force libre, pas allié
/// éligible), on conclut « aucun ordre observé ». Plafond de sécurité : une absence ne s'observe pas.
pub const OBSERVE_CAP: Duration = Duration::from_secs(4);
/// Un signal traité est oublié au bout de ce plafond de sécurité, même si rien n'a changé.
pub const HANDLED_CAP: Duration = Duration::from_secs(300);
/// Écart d'ennemis vus (absolu et relatif) qui rouvre un signal traité.
const ENEMY_SHIFT_MIN: f64 = 5.0;
const ENEMY_SHIFT_REL: f64 = 0.5;

use crate::retreat::ZONE_GRID as GRID;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    Strike,
    Defend,
    Refuse,
}

/// Ordre pris par un pilote DLAI, d'après sa phrase de chat. `None` : ce n'est pas une réponse à un signal.
pub fn classify(text: &str) -> Option<Outcome> {
    let t = text.to_lowercase();
    if t.contains("cannot spare") || t.contains("can't spare") {
        Some(Outcome::Refuse)
    } else if t.contains("striking at your signal") {
        Some(Outcome::Strike)
    } else if t.contains("coming to defend") || t.contains("defending at your signal") {
        Some(Outcome::Defend)
    } else {
        None
    }
}

fn pos(zone: &str) -> Option<(i32, i32)> {
    for (r, row) in GRID.iter().enumerate() {
        if let Some(c) = row.iter().position(|z| *z == zone) {
            return Some((r as i32, c as i32));
        }
    }
    None
}

/// Distance sur la grille 3x3 (une diagonale compte 1).
pub fn dist(a: &str, b: &str) -> Option<i32> {
    let ((ar, ac), (br, bc)) = (pos(a)?, pos(b)?);
    Some((ar - br).abs().max((ac - bc).abs()))
}

/// Allié le plus proche de `zone`. `cands` : (armée, zones où elle a des forces, à défaut sa base).
/// Égalité : le premier de la liste (ordre stable).
pub fn nearest(zone: &str, cands: &[(i64, Vec<String>)]) -> Option<i64> {
    cands
        .iter()
        .filter_map(|(a, zs)| zs.iter().filter_map(|z| dist(zone, z)).min().map(|d| (d, *a)))
        .min_by_key(|(d, _)| *d)
        .map(|(_, a)| a)
}

/// Dernière décision sur un signal (zone, type).
#[derive(Clone, Copy, Debug)]
pub struct Handled {
    pub outcome: Option<Outcome>,
    pub enemy: f64,
}

/// Un signal traité se rouvre si l'ordre de DLAI a changé, si les ennemis vus ont nettement bougé,
/// ou (plafond de sécurité) après `HANDLED_CAP`.
pub fn reopen(h: &Handled, outcome: Option<Outcome>, enemy: f64, age: Duration) -> bool {
    age >= HANDLED_CAP
        || h.outcome != outcome
        || (enemy - h.enemy).abs() >= ENEMY_SHIFT_MIN.max(ENEMY_SHIFT_REL * h.enemy.max(enemy))
}

/// Ligne de contexte donnée au LLM : ce que DLAI a réellement fait.
pub fn order_line(outcome: Option<Outcome>, others: &str) -> String {
    let main = match outcome {
        Some(Outcome::Strike) => "ORDRE DLAI : ton pilote frappe vers cette zone avec tes unités libres. Dis que tu y envoies des unités ; ne dis jamais que tu les gardes sur place.",
        Some(Outcome::Defend) => "ORDRE DLAI : ton pilote envoie tes unités défendre cette zone. Dis que tu y vas ; ne dis jamais que tu restes sur place.",
        Some(Outcome::Refuse) => "ORDRE DLAI : ton pilote n'a AUCUNE force libre pour ce signal (refus). Dis-le honnêtement ; n'affirme pas que des unités y vont.",
        None => "ORDRE DLAI : aucun ordre observé (pilote occupé ou en attente). N'affirme rien sur les mouvements de tes unités.",
    };
    if others.is_empty() {
        main.to_string()
    } else {
        format!("{main} Alliés : {others}.")
    }
}

/// Phrase de secours sans LLM (appel échoué, saturé ou budget épuisé).
pub fn fallback(kind: &str, from: &str, zone: &str, outcome: Option<Outcome>) -> String {
    match outcome {
        Some(Outcome::Strike) => format!("Reçu {from}, j'envoie des unités en {zone}."),
        Some(Outcome::Defend) => format!("Reçu {from}, je défends {zone}."),
        Some(Outcome::Refuse) => format!("{from}, je n'ai aucune force libre pour {zone} pour l'instant."),
        None => format!("Reçu {from}, {} en {zone} noté.", kind.to_lowercase()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_dlai_lines() {
        assert_eq!(classify("Striking at your signal"), Some(Outcome::Strike));
        assert_eq!(classify("Coming to defend your position!"), Some(Outcome::Defend));
        assert_eq!(classify("I cannot spare a force for that right now"), Some(Outcome::Refuse));
        assert_eq!(classify("je garde mes unités"), None);
    }

    #[test]
    fn grid_distance() {
        assert_eq!(dist("NO", "SE"), Some(2));
        assert_eq!(dist("C", "NE"), Some(1));
        assert_eq!(dist("C", "ZZ"), None);
    }

    #[test]
    fn nearest_picks_closest_forces() {
        let c = vec![
            (3, vec!["SO".to_string()]),
            (5, vec!["NE".to_string(), "E".to_string()]),
        ];
        assert_eq!(nearest("SE", &c), Some(5)); // E à 1 de SE, SO à 2
        assert_eq!(nearest("O", &c), Some(3));
        assert_eq!(nearest("N", &[]), None);
        assert_eq!(nearest("N", &[(1, vec![])]), None);
    }

    #[test]
    fn nearest_tie_keeps_first() {
        let c = vec![(1, vec!["NO".to_string()]), (2, vec!["NE".to_string()])];
        assert_eq!(nearest("N", &c), Some(1));
    }

    #[test]
    fn handled_until_situation_changes() {
        let h = Handled { outcome: Some(Outcome::Strike), enemy: 20.0 };
        let young = Duration::from_secs(60);
        assert!(!reopen(&h, Some(Outcome::Strike), 22.0, young));
        assert!(reopen(&h, Some(Outcome::Refuse), 20.0, young)); // l'ordre a changé
        assert!(reopen(&h, Some(Outcome::Strike), 45.0, young)); // +25 >= 50 % de 45
        assert!(!reopen(&h, Some(Outcome::Strike), 3.0 + 20.0, young)); // +3 < 5
        assert!(reopen(&h, Some(Outcome::Strike), 20.0, HANDLED_CAP)); // plafond
    }

    #[test]
    fn empty_zone_small_shift_ignored() {
        let h = Handled { outcome: None, enemy: 0.0 };
        assert!(!reopen(&h, None, 2.0, Duration::from_secs(10)));
        assert!(reopen(&h, None, 6.0, Duration::from_secs(10)));
    }

    #[test]
    fn order_line_never_contradicts() {
        assert!(order_line(Some(Outcome::Strike), "").contains("jamais"));
        assert!(order_line(Some(Outcome::Refuse), "").contains("AUCUNE"));
        assert!(order_line(None, "Gong frappe").contains("Alliés : Gong frappe"));
    }
}
