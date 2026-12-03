//! Base de connaissances du pont : glossaire, règles des mods et fiches d'unités, cherchés en
//! plein texte (SQLite FTS5, classement bm25, sans accents). Rien n'entre dans le contexte de
//! départ : le pont cherche ce qui touche la question d'un joueur et n'ajoute que ces extraits.

use rusqlite::{params, Connection};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const GLOSSAIRE: &str = include_str!("../kb/glossaire.md");
const REGLES: &str = include_str!("../kb/regles.md");

/// Mots trop courants pour chercher (questions, consignes de jeu, zones).
const STOP: &[&str] = &[
    "ia",
    "ai",
    "le",
    "la",
    "les",
    "un",
    "une",
    "des",
    "de",
    "du",
    "d",
    "l",
    "et",
    "ou",
    "a",
    "au",
    "aux",
    "en",
    "pour",
    "par",
    "avec",
    "sur",
    "sous",
    "dans",
    "tu",
    "te",
    "toi",
    "ton",
    "ta",
    "tes",
    "je",
    "j",
    "me",
    "moi",
    "mon",
    "ma",
    "mes",
    "il",
    "elle",
    "on",
    "nous",
    "vous",
    "ils",
    "est",
    "c",
    "ce",
    "cet",
    "cette",
    "ces",
    "qu",
    "que",
    "qui",
    "quoi",
    "quel",
    "quelle",
    "quels",
    "quelles",
    "comment",
    "combien",
    "pourquoi",
    "ou",
    "peux",
    "peut",
    "fais",
    "fait",
    "faire",
    "donne",
    "donner",
    "envoie",
    "envoyer",
    "va",
    "vas",
    "y",
    "ne",
    "pas",
    "plus",
    "moins",
    "bien",
    "tout",
    "tous",
    "the",
    "is",
    "what",
    "of",
    "base",
    "zone",
    "no",
    "n",
    "so",
    "s",
    "se",
    "e",
    "o",
    "c",
    "sud",
    "nord",
    "est",
    "ouest",
    "stp",
    "svp",
    "merci",
    "masse",
    "energie",
    "ok",
    "oui",
    "non",
    "si",
    "mais",
    "alors",
    "aussi",
    "encore",
    "deja",
    "là",
    "ici",
    "maintenant",
];

/// Catégories FA → mots français cherchables.
const ROLES: &[(&str, &str)] = &[
    ("COMMAND", "acu commandant"),
    ("SUBCOMMANDER", "sacu sous-commandant"),
    ("EXPERIMENTAL", "expérimental exp t4"),
    ("TECH1", "t1"),
    ("TECH2", "t2"),
    ("TECH3", "t3"),
    ("LAND", "terrestre"),
    ("AIR", "aérien avion"),
    ("NAVAL", "naval bateau"),
    ("STRUCTURE", "bâtiment"),
    ("ENGINEER", "ingénieur"),
    ("FACTORY", "usine"),
    ("ANTIAIR", "anti-aérien aa"),
    ("ANTINAVY", "anti-naval torpille"),
    ("ARTILLERY", "artillerie"),
    ("BOMBER", "bombardier"),
    ("GROUNDATTACK", "gunship attaque au sol"),
    ("DIRECTFIRE", "tir direct"),
    ("INDIRECTFIRE", "tir indirect"),
    ("SHIELD", "bouclier"),
    ("MASSEXTRACTION", "extracteur masse"),
    ("ENERGYPRODUCTION", "énergie générateur"),
    ("RADAR", "radar"),
    ("SONAR", "sonar"),
    ("STEALTH", "furtif"),
    ("TRANSPORTATION", "transport"),
    ("SCOUT", "éclaireur"),
    ("SUBMERSIBLE", "sous-marin"),
    ("COUNTERINTELLIGENCE", "brouillage"),
    ("NUKE", "nucléaire"),
    ("ANTIMISSILE", "antimissile"),
    ("TACTICALMISSILEPLATFORM", "missile tactique"),
    ("SNIPER", "sniper"),
    ("DEFENSE", "défense"),
];

/// Un extrait trouvé : sa source (glossaire, règle, unité), son titre et son texte.
#[derive(Debug, Clone)]
pub struct Hit {
    pub kind: String,
    pub title: String,
    pub body: String,
}

pub struct Kb {
    db: Connection,
    units: usize,
    /// texte russe exact → français (T.exact du mod WAFL_DarkSideI18n)
    fr: HashMap<String, String>,
}

impl Kb {
    pub fn new() -> rusqlite::Result<Self> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE VIRTUAL TABLE doc USING fts5(kind UNINDEXED, title, keys, body, \
             tokenize = 'unicode61 remove_diacritics 2');",
        )?;
        let kb = Kb {
            db,
            units: 0,
            fr: HashMap::new(),
        };
        for (kind, text) in [("glossaire", GLOSSAIRE), ("règle", REGLES)] {
            for (title, keys, body) in sections(text) {
                kb.insert(kind, &title, &keys, &body)?;
            }
        }
        Ok(kb)
    }

    fn insert(&self, kind: &str, title: &str, keys: &str, body: &str) -> rusqlite::Result<()> {
        self.db.execute(
            "INSERT INTO doc(kind, title, keys, body) VALUES (?1, ?2, ?3, ?4)",
            params![kind, title, keys, body],
        )?;
        Ok(())
    }

    /// Lit les traductions du mod WAFL_DarkSideI18n installé à côté (dossier dont le nom contient
    /// « DarkSideI18n »). Le sim garde les textes russes (Research Mode s'en sert) : seule
    /// l'interface est traduite, le pont refait la même chose pour ses fiches.
    pub fn load_translations(&mut self, mods: &Path) -> Option<(PathBuf, usize)> {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(mods)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.contains("DarkSideI18n"))
            })
            .collect();
        dirs.sort();
        for d in dirs {
            let f = d.join("lua/i18n/fr/blueprints.lua");
            if let Ok(text) = std::fs::read_to_string(&f) {
                self.fr = parse_exact(&text);
                return Some((f, self.fr.len()));
            }
        }
        None
    }

    fn tr<'a>(&'a self, s: &'a str) -> &'a str {
        let t = s.trim();
        // « <LOC clé>texte » : la traduction porte sur le texte
        let t = match t.strip_prefix("<LOC") {
            Some(r) => r.split_once('>').map_or(t, |(_, x)| x.trim()),
            None => t,
        };
        self.fr.get(t).map_or(t, |x| x.as_str())
    }

    /// Nombre de fiches d'unités chargées pour la partie en cours.
    pub fn units(&self) -> usize {
        self.units
    }

    /// Nouvelle partie : les fiches d'unités viennent des blueprints de cette partie.
    pub fn clear_units(&mut self) {
        let _ = self.db.execute("DELETE FROM doc WHERE kind = 'unité'", []);
        self.units = 0;
    }

    /// Fiches d'unités envoyées par le sim (ligne `bp`).
    pub fn add_units(&mut self, list: &[Value]) {
        for u in list {
            let id = u["id"].as_str().unwrap_or("?");
            // Dark Legacy génère des descriptions en russe : inutilisables pour l'IA, on les
            // écarte (la fiche garde l'id, les rôles et les chiffres).
            let name = latin(self.tr(u["name"].as_str().unwrap_or(""))).to_string();
            let desc = latin(self.tr(u["desc"].as_str().unwrap_or(""))).to_string();
            let (name, desc) = (name.as_str(), desc.as_str());
            let cats: Vec<&str> = u["roles"]
                .as_str()
                .unwrap_or("")
                .split_whitespace()
                .collect();
            let roles: Vec<&str> = ROLES
                .iter()
                .filter(|(c, _)| cats.contains(c))
                .map(|(_, fr)| *fr)
                .collect();
            let faction = u["f"].as_str().unwrap_or("");
            let title = if !name.is_empty() {
                name
            } else if !desc.is_empty() {
                desc
            } else {
                id
            };
            let keys = format!("{id} {name} {desc} {faction} {}", roles.join(" "));
            let mut body = format!("{title} ({id}, {faction}")
                + &if desc.is_empty() || desc == title {
                    String::new()
                } else {
                    format!(", {desc}")
                }
                + ")";
            if !roles.is_empty() {
                body.push_str(&format!(" : {}", roles.join(", ")));
            }
            body.push_str(&format!(
                ". Coût {} masse, {} énergie ; {} PV",
                ival(u, "m"),
                ival(u, "e"),
                ival(u, "hp")
            ));
            if ival(u, "r") > 0 {
                body.push_str(&format!(" ; portée {}", ival(u, "r")));
            }
            if ival(u, "v") > 0 {
                body.push_str(&format!(" ; vitesse {}", ival(u, "v")));
            }
            body.push('.');
            if self.insert("unité", title, &keys, &body).is_ok() {
                self.units += 1;
            }
        }
    }

    /// Extraits liés au texte : un terme de la question doit apparaître dans le titre ou les
    /// mots-clés d'une entrée. Au plus 2 entrées du glossaire et des règles, et 2 unités, sans
    /// doublon de titre (variantes d'une même unité).
    pub fn search(&self, text: &str) -> Vec<Hit> {
        let terms = terms(text);
        if terms.is_empty() {
            return Vec::new();
        }
        let q = format!("{{title keys}} : ({})", terms.join(" OR "));
        let mut out: Vec<Hit> = Vec::new();
        for (kinds, limit) in [("kind != 'unité'", 2), ("kind = 'unité'", 2)] {
            let sql = format!(
                "SELECT kind, title, body FROM doc WHERE doc MATCH ?1 AND {kinds} \
                 ORDER BY bm25(doc, 0.0, 10.0, 4.0, 1.0) LIMIT 12"
            );
            let Ok(mut st) = self.db.prepare(&sql) else {
                continue;
            };
            let rows = st.query_map(params![q], |r| {
                Ok(Hit {
                    kind: r.get(0)?,
                    title: r.get(1)?,
                    body: r.get(2)?,
                })
            });
            if let Ok(rows) = rows {
                let mut n = 0;
                for h in rows.flatten() {
                    if n >= limit || out.iter().any(|o| o.title.eq_ignore_ascii_case(&h.title)) {
                        continue;
                    }
                    out.push(h);
                    n += 1;
                }
            }
        }
        out
    }
}

/// Entrées `["russe"] = "français",` du bloc T.exact d'un fichier de traduction Lua.
fn parse_exact(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(start) = text.find("T.exact") else {
        return out;
    };
    let body = &text[start..];
    let body = &body[..body.find("\n}").unwrap_or(body.len())];
    for line in body.lines() {
        let l = line.trim();
        let Some(rest) = l.strip_prefix("[\"") else {
            continue;
        };
        let Some((k, rest)) = lua_str(rest) else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix(']') else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix('"') else {
            continue;
        };
        if let Some((v, _)) = lua_str(rest) {
            out.insert(k, v);
        }
    }
    out
}

/// Chaîne Lua entre guillemets (déjà ouverte) : son texte et la suite après le guillemet fermant.
fn lua_str(s: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut it = s.char_indices();
    while let Some((i, c)) = it.next() {
        match c {
            '"' => return Some((out, &s[i + 1..])),
            '\\' => match it.next()?.1 {
                'n' => out.push('\n'),
                o => out.push(o),
            },
            o => out.push(o),
        }
    }
    None
}

/// Texte vidé s'il contient du cyrillique (descriptions russes de Dark Legacy).
fn latin(s: &str) -> &str {
    if s.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)) {
        ""
    } else {
        s.trim()
    }
}

fn ival(v: &Value, k: &str) -> i64 {
    v[k].as_i64().unwrap_or(0)
}

/// Sections « ## Titre » : 1re ligne = mots-clés, le reste = texte.
fn sections(text: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for part in text.split("\n## ").skip(1) {
        let mut lines = part.lines();
        let title = lines.next().unwrap_or("").trim().to_string();
        let keys = lines.next().unwrap_or("").trim().to_string();
        let body = lines.collect::<Vec<_>>().join(" ").trim().to_string();
        out.push((title, keys, body));
    }
    out
}

/// Termes de recherche FTS5 : mots utiles de la question, entre guillemets (préfixe pour les
/// mots longs : « missiles » trouve « missile »).
fn terms(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let mut out: Vec<String> = Vec::new();
    for w in lower.split(|c: char| !c.is_alphanumeric()) {
        if w.chars().count() < 2 || STOP.contains(&w) {
            continue;
        }
        let w: String = w.chars().take(24).collect();
        let base: String = if w.chars().count() >= 5 {
            // pluriel et terminaisons courtes : « bombardiers » → « bombardier* »
            w.trim_end_matches(['s', 'x']).to_string()
        } else {
            w.clone()
        };
        let t = if base.chars().count() >= 5 {
            format!("\"{base}\"*")
        } else {
            format!("\"{base}\"")
        };
        if !out.contains(&t) {
            out.push(t);
        }
        if out.len() >= 12 {
            break;
        }
    }
    out
}

/// Extraits mis en forme pour le prompt (vide si rien ne touche la question).
pub fn render(hits: &[Hit]) -> String {
    if hits.is_empty() {
        return String::new();
    }
    let mut s = String::from(
        "Base de connaissances (extraits liés au message, à utiliser seulement s'ils servent la réponse) :\n",
    );
    for h in hits {
        s.push_str(&format!("- [{}] {} : {}\n", h.kind, h.title, h.body));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn glossary_and_units() {
        let mut kb = Kb::new().unwrap();
        let h = kb.search("ia c'est quoi une SMD ?");
        assert_eq!(h.first().map(|h| h.title.as_str()), Some("SMD"), "{h:?}");
        let h = kb.search("mes unités sont à sec, je fais quoi ?");
        assert!(h.iter().any(|h| h.title == "Unités à sec"), "{h:?}");
        assert!(kb.search("ia défends ma base").is_empty());
        kb.add_units(&[
            json!({"id": "url0402", "name": "Monkeylord", "desc": "Experimental Spiderbot", "f": "Cybran",
                   "roles": "EXPERIMENTAL LAND DIRECTFIRE", "m": 20000, "e": 300000, "hp": 45000, "r": 40, "v": 3}),
            json!({"id": "uaa0304", "name": "Shimmer", "desc": "Strategic Bomber", "f": "Aeon",
                   "roles": "TECH3 AIR BOMBER", "m": 2100, "e": 105000, "hp": 3800, "r": 0, "v": 18}),
        ]);
        assert_eq!(kb.units(), 2);
        let h = kb.search("quelle est la portée du monkeylord ?");
        assert!(h.iter().any(|h| h.body.contains("portée 40")), "{h:?}");
        let h = kb.search("il me faut des bombardiers");
        assert!(h.iter().any(|h| h.title == "Shimmer"), "{h:?}");
        kb.add_units(&[
            json!({"id": "ana_uaa305", "name": "", "desc": "штурмовой лёгкий штурмовик", "f": "Aeon",
                   "roles": "TECH3 AIR GROUNDATTACK", "m": 900, "e": 20000, "hp": 2000}),
            json!({"id": "url0402b", "name": "Monkeylord", "desc": "", "f": "Cybran",
                   "roles": "EXPERIMENTAL LAND", "m": 20000, "e": 300000, "hp": 45000}),
        ]);
        let h = kb.search("un gunship d'attaque au sol");
        assert!(
            h.iter()
                .any(|h| h.title == "ana_uaa305" && !h.body.contains('ш')),
            "{h:?}"
        );
        let h = kb.search("monkeylord");
        assert_eq!(
            h.iter().filter(|h| h.title == "Monkeylord").count(),
            1,
            "{h:?}"
        );
        kb.clear_units();
        assert_eq!(kb.units(), 0);
        kb.fr = parse_exact(
            "T = {}\nT.exact = {\n    [\"Аэродром\"] = \"Aérodrome\",\n    [\"Мина \\\"X\\\"\"] = \"Mine \\\"X\\\"\",\n}\nT.patterns = {}\n",
        );
        assert_eq!(
            kb.fr.get("Мина \"X\"").map(String::as_str),
            Some("Mine \"X\"")
        );
        kb.add_units(&[
            json!({"id": "bab5205", "name": "<LOC x>Аэродром", "desc": "", "f": "UEF",
                              "roles": "STRUCTURE AIR FACTORY", "m": 500, "e": 5000, "hp": 9000}),
        ]);
        let h = kb.search("un aérodrome ?");
        assert!(h.iter().any(|h| h.title == "Aérodrome"), "{h:?}");
        assert!(!kb.search("monkeylord").iter().any(|h| h.kind == "unité"));
    }
}
