//! Journal du pont (`bridge.log`, cumulatif entre parties) : section de la partie et statistiques (`parse_bridge`).
use crate::py::{head, median_int};
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct ModelStats {
    pub calls: i64,
    pub ok: i64,
    pub retries: i64,
    pub http: BTreeMap<String, (i64, String)>, // code -> (n, message)
    pub providers: BTreeSet<String>,
}

#[derive(Default)]
pub struct Lat {
    pub first: Vec<i64>,
    pub prompt: Vec<i64>,
    pub billed: Vec<i64>,
}

pub struct Target {
    pub equipe: i64,
    pub id: String,
    pub detail: String,
    pub etat: String,
}

#[derive(Default)]
pub struct Bridge {
    pub calls: BTreeMap<String, i64>,
    pub ras: i64,
    pub said: Vec<String>,
    pub removed: i64,
    pub r429: i64,
    pub cost: f64,
    pub first_ms: Vec<i64>,
    pub lat: BTreeMap<(String, bool), Lat>,
    pub providers: BTreeMap<String, i64>,
    pub retreats: Vec<String>,
    pub models: BTreeMap<String, ModelStats>,
    pub ia_model: BTreeMap<String, BTreeSet<String>>,
    /// Fournisseurs par IA (0.3 : la ligne « fini » porte le nom de l'IA ; vide pour un journal plus ancien).
    pub ia_providers: BTreeMap<String, BTreeMap<String, i64>>,
    pub targets: Vec<Target>,
    pub sights: Vec<String>,
    /// Une entrée par ligne `[appel]` (0.3) : IA, modèle, type, seconde de jeu, jetons entrée, sortie, coût (`?` si inconnu).
    pub spend: Vec<[String; 7]>,
    /// versionPont, commit, branche (dernière bannière du journal entier).
    pub banner: Vec<(&'static str, String)>,
}

/// Lignes de la partie `gid` : de `[pont] === partie : …game_N.log ===` à la prochaine ligne `===`.
/// Sans identifiant (nom de log sans `game_N`), tout le journal est gardé.
pub fn cut_bridge<'a>(log: &'a str, gid: Option<&str>) -> Vec<&'a str> {
    let sep = Regex::new(r"^(\[pont\] )?=== ").unwrap();
    let game = gid.map(|g| Regex::new(&format!(r"game_{}\.log", regex::escape(g))).unwrap());
    let (mut lines, mut keep) = (vec![], gid.is_none());
    for line in log.lines() {
        if sep.is_match(line) {
            keep = game.as_ref().is_some_and(|rx| line.contains("=== partie :") && rx.is_match(line));
            continue;
        }
        if keep {
            lines.push(line);
        }
    }
    lines
}

fn banner(log: &str) -> Vec<(&'static str, String)> {
    let rx = Regex::new(r"\[WAFL\] pont LLM v(\S+)(?: \(commit (\S+), branche (.+?)\))?").unwrap();
    let mut out = vec![];
    for l in log.lines() {
        if let Some(m) = rx.captures(l) {
            out = vec![("versionPont", m[1].to_string())];
            if let Some(c) = m.get(2) {
                out.push(("commit", c.as_str().to_string()));
                out.push(("branche", m[3].to_string()));
            }
        }
    }
    out
}

fn norm(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit()).collect()
}

type Call = (String, (String, bool)); // (modèle, (type, réflexion))
type Pending = (Call, String); // (appel, nom de l'IA)

/// L'appel que ce « fini » termine : par le fournisseur (« Nom / vendeur/id-du-modèle »), sinon le plus ancien.
fn pop_call(pending: &mut Vec<Pending>, provider: Option<&str>) -> Option<Pending> {
    if pending.is_empty() {
        return None;
    }
    if let Some(p) = provider.filter(|p| p.contains('/')) {
        let tail = norm(p.rsplit('/').next().unwrap_or(""));
        let hit: BTreeSet<&String> = pending
            .iter()
            .map(|((lab, _), _)| lab)
            .filter(|lab| !lab.is_empty() && !tail.is_empty() && (tail.contains(&norm(lab)) || norm(lab).contains(&tail)))
            .collect();
        if hit.len() == 1 {
            let h = hit.into_iter().next().unwrap().clone();
            let i = pending.iter().position(|((lab, _), _)| *lab == h).unwrap();
            return Some(pending.remove(i));
        }
    }
    Some(pending.remove(0))
}

pub fn parse_target(l: &str) -> Option<Target> {
    let rx = Regex::new(r"^\[cible\] équipe (\d+) cible (\S+)\s*(.*)$").unwrap();
    let m = rx.captures(l)?;
    let rest = m[3].trim();
    let etat = if rest.contains(" : ") { rest.rsplit(" : ").next().unwrap_or("").trim() } else { "" };
    Some(Target {
        equipe: m[1].parse().ok()?,
        id: m[2].to_string(),
        detail: head(rest, 200),
        etat: etat.split_whitespace().next().unwrap_or("").to_string(),
    })
}

fn stats<'a>(b: &'a mut Bridge, label: &str) -> &'a mut ModelStats {
    b.models.entry(label.to_string()).or_default()
}

pub fn parse_bridge(log: &str, gid: Option<&str>) -> Bridge {
    let lines = cut_bridge(log, gid);
    let mut b = Bridge { banner: banner(log), ..Default::default() };
    let rx = |p: &str| Regex::new(p).unwrap();
    let think = rx(r"^\[llm\] (.+?)(?: \[([^\]]+)\])? réfléchit…(?: \((.+)\))?$");
    let prompt_rx = rx(r"^\[jetons\] prompt ≈(\d+)");
    let billed_rx = rx(r"^\[jetons\] facturés : (\d+) en entrée");
    let done = rx(r"^\[llm\] fini \((.*?)\) : premier texte (\S+) ms, total (\d+) ms(?:, IA (.+?))?(?:, fournisseur (.+))?$");
    let spend = rx(r"^\[appel\] (.+?) \[(.*?)\] (\S+) t=(\d+) in=(\d+) out=(\d+) cout=(\S+)$");
    let cost = rx(r"^\[llm\] coût ([\d.]+) \$");
    let ras = rx(r"^\[llm\] .+ : RAS$");
    let err = rx(r"^\[llm\] erreur : (?:quota journalier atteint \()?(?:HTTP (\d+)\)?\s*:?\s*)?(.*)$");
    let said = rx(r"^\[llm\] (.+?) : (.+)$");
    let not_said = rx(r"\((?:point|promesse|coupé|alerte|signal)[^()]*\)$");
    let (mut cur, mut prompt, mut model): (Option<(String, bool)>, Option<i64>, String) = (None, None, String::new());
    let mut pending: Vec<Pending> = vec![];
    let mut pend_err: Option<(String, String)> = None;
    for l in lines {
        if let Some(m) = think.captures(l) {
            let label = m.get(3).map_or("", |x| x.as_str());
            model = m.get(2).map_or("", |x| x.as_str()).to_string();
            stats(&mut b, &model).calls += 1;
            if !model.is_empty() {
                b.ia_model.entry(m[1].to_string()).or_default().insert(model.clone());
            }
            let kind = if label.starts_with("alerte") {
                "alerte"
            } else if label.starts_with("point") {
                "point"
            } else if label.starts_with("signal") {
                "signal"
            } else if label.starts_with("haut fait") {
                "fait"
            } else {
                "demande"
            };
            *b.calls.entry(kind.into()).or_default() += 1;
            let c = (kind.to_string(), label.contains("réflexion"));
            cur = Some(c.clone());
            prompt = None;
            pending.push(((model.clone(), c.clone()), m[1].to_string()));
            b.lat.entry(c).or_default();
            continue;
        }
        if let Some(m) = prompt_rx.captures(l) {
            prompt = m[1].parse().ok();
            continue;
        }
        if let Some(m) = billed_rx.captures(l) {
            if let (Some(c), Ok(n)) = (&cur, m[1].parse()) {
                b.lat.entry(c.clone()).or_default().billed.push(n);
            }
            continue;
        }
        if let Some(m) = spend.captures(l) {
            b.spend.push(std::array::from_fn(|i| m[i + 1].to_string()));
            continue;
        }
        if let Some(m) = done.captures(l) {
            let prov = m.get(5).map(|x| x.as_str());
            let ia = m.get(4).map(|x| x.as_str());
            // 0.3 : le nom de l'IA désigne l'appel exact ; journal plus ancien : par modèle (fournisseur), sinon le plus ancien
            let by_ia = ia.and_then(|n| pending.iter().position(|(_, p)| p == n)).map(|i| pending.remove(i));
            let (fmodel, fcur) = match by_ia.or_else(|| pop_call(&mut pending, prov)) {
                Some(((mo, c), _)) => (mo, Some(c)),
                None => (String::new(), None),
            };
            if fcur.is_some() {
                cur = fcur.clone();
            }
            let st = stats(&mut b, &fmodel);
            if &m[1] == "error" {
                let (code, msg) = pend_err.take().unwrap_or(("autre".into(), String::new()));
                let slot = st.http.entry(code.clone()).or_default();
                slot.0 += 1;
                if slot.1.is_empty() {
                    slot.1 = msg;
                }
                if code == "429" {
                    b.r429 += 1;
                }
            } else {
                st.ok += 1;
            }
            pend_err = None;
            if let Some(p) = prov {
                stats(&mut b, &fmodel).providers.insert(p.split(" / ").next().unwrap_or("").to_string());
            }
            if &m[2] != "-" {
                if let Ok(first) = m[2].parse::<i64>() {
                    b.first_ms.push(first);
                    if let Some(c) = &fcur {
                        let lat = b.lat.entry(c.clone()).or_default();
                        lat.first.push(first);
                        if let Some(p) = prompt.filter(|p| *p != 0) {
                            lat.prompt.push(p);
                        }
                    }
                }
            }
            if let Some(p) = prov {
                *b.providers.entry(p.to_string()).or_default() += 1;
                if let Some(n) = ia {
                    *b.ia_providers.entry(n.to_string()).or_default().entry(p.to_string()).or_default() += 1;
                }
            }
            continue;
        }
        if let Some(m) = cost.captures(l) {
            b.cost += m[1].parse::<f64>().unwrap_or(0.0);
            continue;
        }
        if ras.is_match(l) {
            b.ras += 1;
        } else if l.contains("promesse de don retirée") {
            b.removed += 1;
        } else if l.starts_with("[llm] erreur :") {
            if let Some(e) = err.captures(l) {
                pend_err = Some((e.get(1).map_or("autre", |x| x.as_str()).to_string(), head(e[2].trim(), 140)));
            }
        } else if l.contains("HTTP 429") {
            b.r429 += 1;
            let who = pending.first().map_or(model.clone(), |p| p.0 .0.clone());
            stats(&mut b, &who).retries += 1;
        } else if l.starts_with("[llm] serveur occupé (HTTP") {
            let who = pending.first().map_or(model.clone(), |p| p.0 .0.clone());
            stats(&mut b, &who).retries += 1;
        } else if l.starts_with("[alerte]") {
        } else if let Some(r) = l.strip_prefix("[repli]") {
            b.retreats.push(r.trim().to_string());
        } else if let Some(v) = l.strip_prefix("[vue]") {
            b.sights.push(v.trim().to_string());
        } else if l.starts_with("[cible]") {
            if let Some(t) = parse_target(l) {
                b.targets.push(t);
            }
        } else if l.contains("balise [[") && l.contains("refusée") {
        } else if let Some(m) = said.captures(l) {
            if !not_said.is_match(&m[1]) {
                b.said.push(m[2].to_string());
            }
        }
    }
    b
}

/// Médiane de premier texte, tous appels confondus.
pub fn first_median(b: &Bridge) -> Option<i64> {
    (!b.first_ms.is_empty()).then(|| median_int(&b.first_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_per_ia_with_same_model() {
        let log = "[llm] A [Haiku 5.5] réfléchit…\n[llm] B [Haiku 5.5] réfléchit…\n\
                   [llm] fini (tool_calls) : premier texte 9 ms, total 9 ms, IA B, fournisseur P1 / anthropic/claude-haiku-5.5\n\
                   [llm] fini (tool_calls) : premier texte 9 ms, total 9 ms, IA A, fournisseur P2 / anthropic/claude-haiku-5.5\n";
        let b = parse_bridge(log, None);
        assert_eq!(b.ia_providers["A"]["P2 / anthropic/claude-haiku-5.5"], 1);
        assert_eq!(b.ia_providers["B"]["P1 / anthropic/claude-haiku-5.5"], 1);
        assert_eq!(b.models["Haiku 5.5"].ok, 2);
    }

    #[test]
    fn old_log_has_no_ia_providers() {
        let b = parse_bridge("[llm] A [M] réfléchit…\n[llm] fini (stop) : premier texte 9 ms, total 9 ms, fournisseur P / m\n", None);
        assert!(b.ia_providers.is_empty());
        assert_eq!(b.providers["P / m"], 1);
    }

    #[test]
    fn spend_lines() {
        let b = parse_bridge("[appel] IA2 (AI: X) [Haiku 5.5] demande t=120 in=5121 out=80 cout=0.000912\n[appel] IA3 [G] point t=300 in=1 out=2 cout=?\n", None);
        assert_eq!(b.spend.len(), 2);
        assert_eq!(b.spend[0], ["IA2 (AI: X)", "Haiku 5.5", "demande", "120", "5121", "80", "0.000912"].map(String::from));
        assert_eq!(b.spend[1][6], "?");
    }

    #[test]
    fn daily_limit_error_keeps_its_http_code() {
        let b = parse_bridge(
            "[llm] A [M] réfléchit…\n[llm] erreur : quota journalier atteint (HTTP 403) : Key limit exceeded (daily limit).\n[llm] fini (error) : premier texte - ms, total 5 ms\n",
            None,
        );
        let st = b.models.values().next().expect("un modèle");
        assert_eq!(st.http["403"].0, 1);
        assert!(st.http["403"].1.starts_with("Key limit"));
    }
}
