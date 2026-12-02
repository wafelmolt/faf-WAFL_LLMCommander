//! Leviers de l'IA (étape 3) : le modèle les demande par des balises `[[...]]`
//! dans sa réponse. Le pont les retire du texte dit dans le chat, vérifie
//! qu'elles sont permises dans ce contexte, et les traduit en actions du mod.

use crate::inbox::Action;

pub const ZONES: [&str; 9] = ["NO", "N", "NE", "O", "C", "E", "SO", "S", "SE"];

/// Ce que le modèle peut faire selon la raison de l'appel.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Scope {
    /// Un joueur humain a demandé : tous les leviers.
    Request,
    /// Alerte automatique (menace près d'une base) : défendre ou tenir seulement.
    Alert,
    /// Point stratégique périodique : production et posture, sans demande d'un joueur.
    Review,
    /// Signal (Attaque, Alerte, Déplacement) d'un joueur humain allié : son pilote DLAI l'exécute
    /// déjà ; l'IA le commente et peut ajuster sa production ou sa posture.
    Signal,
}

#[derive(Debug, PartialEq)]
pub struct Tag {
    pub action: Action,
    /// Description lisible, pour le journal et l'historique du chat.
    pub label: String,
}

/// Retire les balises `[[...]]` d'un texte : (texte restant, contenus des balises).
/// Une balise non fermée reste dans le texte rendu (rare : le flux est découpé en phrases).
pub fn extract(text: &str) -> (String, Vec<String>) {
    let mut out = String::new();
    let mut tags = Vec::new();
    let mut rest = text;
    while let Some(a) = rest.find("[[") {
        let Some(b) = rest[a + 2..].find("]]") else { break };
        out.push_str(&rest[..a]);
        tags.push(rest[a + 2..a + 2 + b].trim().to_string());
        rest = &rest[a + 2 + b + 2..];
    }
    out.push_str(rest);
    let clean = out.split_whitespace().collect::<Vec<_>>().join(" ");
    (clean, tags)
}

fn minutes(w: Option<&&str>) -> String {
    w.and_then(|m| m.parse::<u32>().ok()).unwrap_or(5).clamp(1, 10).to_string()
}

/// Traduit une balise en action. `requester` = joueur humain qui a parlé (cible
/// d'un don, base à défendre). Err = raison du refus, à montrer dans le terminal.
/// `players` = joueurs à qui l'IA peut donner : (pseudo, armée), pour « donner masse 500 AzKite ».
pub fn parse(tag: &str, army: i64, requester: Option<i64>, scope: Scope, players: &[(String, i64)]) -> Result<Tag, String> {
    let lower = tag.to_lowercase();
    let w: Vec<&str> = lower.split_whitespace().collect();
    let verb = *w.first().ok_or("balise vide")?;
    let combat = match verb {
        "defendre" | "défendre" => Some("defend"),
        "tenir" => Some("hold"),
        "frapper" | "attaquer" => Some("strike"),
        _ => None,
    };
    if let Some(kind) = combat {
        if scope == Scope::Review {
            return Err("au point stratégique, seules la production et la posture sont permises".into());
        }
        if scope == Scope::Signal {
            return Err("ton pilote exécute déjà le signal du joueur : pas d'ordre en double".into());
        }
        if scope == Scope::Alert && kind == "strike" {
            return Err("en alerte automatique, l'IA peut seulement défendre ou tenir".into());
        }
        let target = w.get(1).ok_or("zone manquante")?;
        if *target == "base" {
            let base = requester.ok_or("base de qui ? (pas de demandeur)")?;
            return Ok(Tag {
                action: Action::Lever { army, kind: "order", fields: vec![("kind", kind.into()), ("base", base.to_string())] },
                label: format!("{verb} la base du demandeur"),
            });
        }
        let zone = target.to_uppercase();
        if !ZONES.contains(&zone.as_str()) {
            return Err(format!("zone inconnue : {zone}"));
        }
        return Ok(Tag {
            action: Action::Lever { army, kind: "order", fields: vec![("kind", kind.into()), ("zone", zone.clone())] },
            label: format!("{verb} zone {zone}"),
        });
    }
    if scope == Scope::Alert {
        return Err(format!("« {verb} » n'est permis que sur demande d'un joueur"));
    }
    if (scope == Scope::Review || scope == Scope::Signal) && verb == "donner" {
        return Err("un don ne se fait que sur demande d'un joueur".into());
    }
    match verb {
        "donner" => {
            let res = match w.get(1).copied() {
                Some("masse") => "mass",
                Some("energie") | Some("énergie") => "energy",
                Some("recherche") | Some("rp") => "rp",
                _ => return Err("ressource inconnue (masse, energie ou recherche)".into()),
            };
            let mut amount = None;
            let mut named = None;
            for word in &w[2..] {
                if let Ok(n) = word.parse::<u32>() {
                    amount = Some(n);
                } else if !matches!(*word, "à" | "a" | "pour" | "au" | "joueur") {
                    let found = players.iter().find(|(nick, _)| {
                        let nick = nick.to_lowercase();
                        nick == *word || nick.starts_with(word) && word.chars().count() >= 3
                    });
                    match found {
                        Some((_, i)) => named = Some(*i),
                        None => return Err(format!("joueur inconnu : {word}")),
                    }
                }
            }
            let to = named.or(requester).ok_or("don à qui ? (pas de demandeur)")?;
            let mut fields = vec![("res", res.to_string()), ("to", to.to_string())];
            if let Some(n) = amount {
                fields.push(("amount", n.to_string()));
            }
            let who = players.iter().find(|(_, i)| *i == to).map(|(n, _)| n.as_str()).unwrap_or("?");
            let what = match res { "mass" => "masse", "energy" => "energie", _ => "recherche" };
            let label = match amount {
                Some(n) => format!("donner {what} {n} à {who}"),
                None => format!("donner {what} à {who}"),
            };
            Ok(Tag { action: Action::Lever { army, kind: "give", fields }, label })
        }
        "production" => {
            let focus = match w.get(1).copied() {
                Some("terre") => "land",
                Some("air") => "air",
                Some("mer") => "navy",
                Some("tech") => "tech",
                Some("rush") => "rush",
                Some("defense") | Some("défense") => "defence",
                Some("normale") => "none",
                _ => return Err("production inconnue (terre, air, mer, tech, rush, defense, normale)".into()),
            };
            let m = minutes(w.get(2));
            Ok(Tag {
                action: Action::Lever { army, kind: "focus", fields: vec![("focus", focus.into()), ("minutes", m.clone())] },
                label: format!("production {} ({m} min)", w[1]),
            })
        }
        "posture" => {
            let phase = match w.get(1).copied() {
                Some("rush") => "RUSH",
                Some("tech") => "TECH",
                Some("tortue") | Some("turtle") => "TURTLE",
                Some("contre") | Some("counter") => "COUNTER",
                _ => return Err("posture inconnue (rush, tech, tortue, contre)".into()),
            };
            let m = minutes(w.get(2));
            Ok(Tag {
                action: Action::Lever { army, kind: "posture", fields: vec![("phase", phase.into()), ("minutes", m.clone())] },
                label: format!("posture {} ({m} min)", w[1]),
            })
        }
        _ => Err(format!("levier inconnu : {verb}")),
    }
}

/// Zones citées dans une phrase sous la forme « zone X » (dans l'ordre, sans doublon).
pub fn zones_in(text: &str) -> Vec<&'static str> {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .filter(|w| !w.is_empty())
        .map(|w| w.to_string())
        .collect();
    let mut out = Vec::new();
    for pair in words.windows(2) {
        if pair[0].eq_ignore_ascii_case("zone") || pair[0].eq_ignore_ascii_case("zones") {
            if let Some(z) = ZONES.iter().find(|z| **z == pair[1].as_str()) {
                if !out.contains(z) {
                    out.push(*z);
                }
            }
        }
    }
    out
}

/// Mode d'emploi des leviers, ajouté au message envoyé au modèle.
pub fn help(scope: Scope) -> &'static str {
    match scope {
        Scope::Request => "Leviers (tu commandes tes propres forces) : pour agir, ajoute une balise à la fin de ta réponse, \
par exemple [[defendre SO]]. Balises possibles :\n\
- [[defendre ZONE]], [[tenir ZONE]], [[frapper ZONE]] : envoie ton groupe d'attaque (ZONE = NO, N, NE, O, C, E, SO, S, SE) ; \
[[defendre base]] = la base du joueur qui te parle. Un ordre toutes les 30 s au plus.\n\
- [[donner masse N PSEUDO]] ou [[donner energie N PSEUDO]] : don à un joueur humain allié (N et PSEUDO facultatifs ; \
sans PSEUDO, le don va au joueur qui te parle). [[donner recherche N PSEUDO]] : points de recherche (Research Mode). \
Un don par joueur et par ressource toutes les 45 s.\n\
- [[production terre|air|mer|tech|rush|defense|normale MINUTES]] : oriente tes usines (10 min au plus).\n\
- [[posture rush|tech|tortue|contre MINUTES]] : ton attitude générale (10 min au plus).\n\
Une balise est exécutée tout de suite : ne l'écris que pour une action que tu fais maintenant, \
jamais pour une proposition (« si tu veux… ») ni une condition. N'utilise un levier que si le joueur \
le demande ou l'approuve clairement ; annonce ce que tu fais en une phrase. Sans demande d'action, \
ne mets aucune balise. Pour un don, n'annonce aucun montant : le jeu affiche lui-même ce qui part vraiment \
(tu gardes au moins la moitié de ton stock). Aucun autre levier n'existe : pas d'éclaireur, de repli, \
de construction ni de micro ; ne dis jamais que tu le fais, conseille plutôt aux joueurs de le faire.",
        Scope::Review => "POINT STRATÉGIQUE PÉRIODIQUE : personne ne t'a parlé. Décide si tu changes ta production \
ou ta posture au vu de l'état (menaces, rapport de force par catégorie, ce qu'on sait de l'ennemi) :\n\
- [[production terre|air|mer|tech|rush|defense|normale MINUTES]] (10 min au plus)\n\
- [[posture rush|tech|tortue|contre MINUTES]] (10 min au plus)\n\
Si tu changes quelque chose, annonce-le en UNE phrase courte avec ta raison, puis la balise. \
Si rien ne justifie un changement, réponds seulement « RAS », sans balise ni commentaire : \
rien ne sera dit dans le chat. Une orientation déjà en cours (voir « Tes leviers ») n'a pas à être renouvelée. \
Ne change pas d'avis sans fait nouveau par rapport à tes décisions récentes (voir le chat). \
Aucun don ni aucune autre action n'est possible ici : n'en promets pas.",
        Scope::Signal => "SIGNAL D'UN JOUEUR : ton pilote DLAI exécute déjà ce signal avec tes unités, \
ne redonne pas l'ordre. Réponds en UNE phrase courte à ce joueur : ce que tu sais de la zone d'après l'état \
(ennemis repérés, ou rien de repéré), ou une réserve utile. Si le signal le justifie vraiment, tu peux ajuster :\n\
- [[production terre|air|mer|tech|rush|defense|normale MINUTES]] (10 min au plus)\n\
- [[posture rush|tech|tortue|contre MINUTES]] (10 min au plus)\n\
Aucun don ni aucun autre levier ici.",
        Scope::Alert => "ALERTE AUTOMATIQUE : personne ne t'a parlé. Préviens tes alliés en une phrase courte. \
Si la menace est réelle, tu peux envoyer ton groupe la défendre avec [[defendre ZONE]] ou [[defendre base]] \
(base = celle qui est menacée), ou [[tenir ZONE]] ; aucun autre levier n'est permis ici.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_tags() {
        let (t, tags) = extract("Je viens t'aider. [[defendre SO]]");
        assert_eq!(t, "Je viens t'aider.");
        assert_eq!(tags, vec!["defendre SO"]);
        let (t, tags) = extract("Rien à faire [[ouvert");
        assert_eq!(t, "Rien à faire [[ouvert");
        assert!(tags.is_empty());
    }

    #[test]
    fn finds_zones() {
        assert_eq!(zones_in("Menace en zone N et zone SO, rien en zone N."), vec!["N", "SO"]);
        assert!(zones_in("Le nord bouge, zone x").is_empty());
    }

    #[test]
    fn parses_and_gates() {
        let p = vec![("Wafls".to_string(), 1), ("AzKite".to_string(), 3)];
        let t = parse("défendre so", 2, Some(1), Scope::Alert, &p).unwrap();
        assert!(matches!(t.action, Action::Lever { kind: "order", .. }));
        assert!(parse("frapper C", 2, Some(1), Scope::Alert, &p).is_err());
        assert!(parse("production air 3", 2, Some(1), Scope::Alert, &p).is_err());
        let t = parse("production air 30", 2, Some(1), Scope::Request, &p).unwrap();
        assert_eq!(t.label, "production air (10 min)");
        let t = parse("donner masse 500", 2, Some(1), Scope::Request, &p).unwrap();
        match t.action {
            Action::Lever { fields, .. } => assert!(fields.contains(&("to", "1".to_string()))),
            _ => panic!(),
        }
        let t = parse("donner masse 1000 azkite", 2, Some(1), Scope::Request, &p).unwrap();
        assert_eq!(t.label, "donner masse 1000 à AzKite");
        match t.action {
            Action::Lever { fields, .. } => assert!(fields.contains(&("to", "3".to_string()))),
            _ => panic!(),
        }
        let t = parse("donner recherche 200 AzKite", 2, Some(1), Scope::Request, &p).unwrap();
        assert_eq!(t.label, "donner recherche 200 à AzKite");
        assert!(parse("donner energie à Inconnu", 2, Some(1), Scope::Request, &p).is_err());
        assert!(parse("defendre XX", 2, Some(1), Scope::Request, &p).is_err());
        assert!(parse("posture tortue", 2, None, Scope::Request, &p).is_ok());
        assert!(parse("posture tortue 4", 2, None, Scope::Review, &p).is_ok());
        assert!(parse("defendre SO", 2, None, Scope::Review, &p).is_err());
        assert!(parse("donner masse", 2, Some(1), Scope::Review, &p).is_err());
    }
}
