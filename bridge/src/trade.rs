//! Bilan des échanges en direct : masse détruite contre masse perdue sur une fenêtre glissante,
//! et diversité des cibles des ordres de combat (une IA qui s'acharne sur la même zone).
//!
//! Source : le compteur du moteur « masse ennemie détruite » (`kmass`) de chaque armée. Les
//! pertes d'un camp valent donc la masse détruite par l'autre camp. Calcul fait ici, en code :
//! les petits modèles se trompent dans les soustractions.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Fenêtre du bilan.
pub const WINDOW: Duration = Duration::from_secs(180);
/// Masse échangée (perdue + détruite) sous laquelle le bilan n'est pas montré.
pub const MIN_EXCHANGE: i64 = 1500;
/// Masse perdue sous laquelle on ne parle pas de pertes défavorables.
pub const MIN_LOSS: i64 = 1500;
/// Ordres comptés pour la diversité : fenêtre, minimum et part maximale sur une seule cible.
pub const ORDER_WINDOW: Duration = Duration::from_secs(900);
pub const ORDER_MIN: usize = 6;
pub const ORDER_SHARE: f64 = 0.6;

#[derive(Debug, PartialEq)]
pub struct Trade {
    pub secs: u64,
    pub killed: i64,
    pub lost: i64,
}

#[derive(Default)]
pub struct TradeTrack {
    samples: VecDeque<(Instant, Vec<(i64, i64)>)>,
}

impl TradeTrack {
    /// Nouvel état : (armée, masse ennemie détruite depuis le début) pour chaque armée.
    pub fn push(&mut self, now: Instant, kmass: Vec<(i64, i64)>) {
        self.samples.push_back((now, kmass));
        while self
            .samples
            .get(1)
            .is_some_and(|(t, _)| now.duration_since(*t) >= WINDOW)
        {
            self.samples.pop_front();
        }
    }

    /// Bilan de l'équipe `team` : détruit par elle, perdu (détruit par toutes les autres armées).
    /// `None` tant qu'il n'y a pas ~3 min d'historique.
    pub fn trade(&self, team: &[i64]) -> Option<Trade> {
        let (t0, old) = self.samples.front()?;
        let (t1, new) = self.samples.back()?;
        let span = t1.duration_since(*t0);
        if span < WINDOW.mul_f64(0.8) {
            return None;
        }
        let (mut killed, mut lost) = (0, 0);
        for (i, k) in new {
            let Some((_, k0)) = old.iter().find(|(j, _)| j == i) else {
                continue;
            };
            let d = (k - k0).max(0);
            if team.contains(i) {
                killed += d;
            } else {
                lost += d;
            }
        }
        Some(Trade { secs: span.as_secs(), killed, lost })
    }
}

/// Phrase du bilan à donner au LLM, ou `None` si rien n'a été échangé.
pub fn trade_line(t: &Trade) -> Option<String> {
    if t.lost + t.killed < MIN_EXCHANGE {
        return None;
    }
    let min = (t.secs + 30) / 60;
    let ratio = if t.killed == 0 {
        "sans rien détruire".to_string()
    } else {
        format!("≈ {:.1} perdue pour 1 détruite", t.lost as f64 / t.killed as f64)
    };
    if t.lost >= MIN_LOSS && t.lost * 2 > t.killed * 3 {
        Some(format!(
            "PERTES DÉFAVORABLES : sur {min} min, ton camp a perdu {} de masse et en a détruit {} chez l'ennemi ({ratio}). \
Ce combat te coûte plus qu'il ne rapporte : replie le groupe (ordre defendre sur une base) ou change d'objectif \
(autre zone, base ennemie, expérimental, lance-missiles) au lieu de relancer la même frappe.",
            t.lost, t.killed
        ))
    } else {
        Some(format!(
            "Bilan des échanges sur {min} min : ton camp a perdu {} de masse et en a détruit {} chez l'ennemi ({ratio}).",
            t.lost, t.killed
        ))
    }
}

/// Cible la plus visée parmi les ordres récents : (cible, nombre sur cette cible, total) si
/// elle dépasse ORDER_SHARE d'au moins ORDER_MIN ordres.
pub fn dominant_target(
    orders: &VecDeque<(Instant, String)>,
    now: Instant,
) -> Option<(String, usize, usize)> {
    let recent: Vec<&String> = orders
        .iter()
        .filter(|(t, _)| now.duration_since(*t) <= ORDER_WINDOW)
        .map(|(_, k)| k)
        .collect();
    if recent.len() < ORDER_MIN {
        return None;
    }
    let mut best: (&String, usize) = (recent[0], 0);
    for k in &recent {
        let n = recent.iter().filter(|x| *x == k).count();
        if n > best.1 {
            best = (k, n);
        }
    }
    (best.1 as f64 >= ORDER_SHARE * recent.len() as f64)
        .then(|| (best.0.clone(), best.1, recent.len()))
}

pub fn diversity_line(target: &str, n: usize, total: usize) -> String {
    format!(
        "OBJECTIFS TROP UNIFORMES : {n} de tes {total} derniers ordres visaient {target}. Vise autre chose : une base ennemie, \
un expérimental ou un lance-missiles listés dans les points clés ennemis, plutôt que de t'acharner sur la même cible."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(t0: Instant, steps: &[(u64, [(i64, i64); 2])]) -> TradeTrack {
        let mut tr = TradeTrack::default();
        for (s, k) in steps {
            tr.push(t0 + Duration::from_secs(*s), k.to_vec());
        }
        tr
    }

    #[test]
    fn needs_history() {
        let t0 = Instant::now();
        let tr = track(t0, &[(0, [(1, 0), (2, 0)]), (60, [(1, 500), (2, 900)])]);
        assert_eq!(tr.trade(&[1]), None);
    }

    #[test]
    fn mcs500_like_two_for_one() {
        let t0 = Instant::now();
        let tr = track(
            t0,
            &[
                (0, [(1, 1000), (2, 5000)]),
                (90, [(1, 1500), (2, 7000)]),
                (180, [(1, 2000), (2, 9000)]),
            ],
        );
        let t = tr.trade(&[1]).unwrap();
        assert_eq!(t, Trade { secs: 180, killed: 1000, lost: 4000 });
        let l = trade_line(&t).unwrap();
        assert!(l.starts_with("PERTES DÉFAVORABLES"));
        assert!(l.contains("4.0 perdue pour 1"));
    }

    #[test]
    fn window_slides_and_favourable_is_info() {
        let t0 = Instant::now();
        let tr = track(
            t0,
            &[
                (0, [(1, 0), (2, 0)]),
                (200, [(1, 100), (2, 9000)]),
                (400, [(1, 4100), (2, 9500)]),
            ],
        );
        let t = tr.trade(&[1]).unwrap();
        assert_eq!((t.killed, t.lost), (4000, 500));
        assert!(trade_line(&t).unwrap().starts_with("Bilan"));
        assert_eq!(trade_line(&Trade { secs: 180, killed: 100, lost: 200 }), None);
    }

    #[test]
    fn diversity() {
        let now = Instant::now();
        let mut o = VecDeque::new();
        for (i, z) in ["zone C", "zone C", "zone B", "zone C", "zone C", "zone C", "zone A"]
            .iter()
            .enumerate()
        {
            o.push_back((now - Duration::from_secs(60 * (7 - i as u64)), z.to_string()));
        }
        assert_eq!(dominant_target(&o, now), Some(("zone C".into(), 5, 7)));
        o.truncate(5);
        assert_eq!(dominant_target(&o, now), None);
    }
}
