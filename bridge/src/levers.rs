//! Leviers de l'IA (étape 3) : le modèle les demande par des balises `[[...]]`
//! dans sa réponse. Le pont les retire du texte dit dans le chat, vérifie
//! qu'elles sont permises dans ce contexte, et les traduit en actions du mod.

use crate::inbox::Action;
use serde_json::{json, Value};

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
    /// Haut fait de l'équipe ou de l'IA (pic de destructions, cible stratégique détruite) :
    /// une phrase de réaction, aucun levier.
    Feat,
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
        let Some(b) = rest[a + 2..].find("]]") else {
            break;
        };
        out.push_str(&rest[..a]);
        tags.push(rest[a + 2..a + 2 + b].trim().to_string());
        rest = &rest[a + 2 + b + 2..];
    }
    out.push_str(rest);
    let clean = out.split_whitespace().collect::<Vec<_>>().join(" ");
    (clean, tags)
}

fn minutes(w: Option<&&str>) -> String {
    w.and_then(|m| m.parse::<u32>().ok())
        .unwrap_or(5)
        .clamp(1, 10)
        .to_string()
}

/// Traduit une balise en action. `requester` = joueur humain qui a parlé (cible
/// d'un don, base à défendre). Err = raison du refus, à montrer dans le terminal.
/// `players` = joueurs à qui l'IA peut donner : (pseudo, armée), pour « donner masse 500 AzKite ».
pub fn parse(
    tag: &str,
    army: i64,
    requester: Option<i64>,
    scope: Scope,
    players: &[(String, i64)],
) -> Result<Tag, String> {
    if scope == Scope::Feat {
        return Err("aucun levier pour réagir à un haut fait".into());
    }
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
        if scope == Scope::Review && kind != "strike" {
            return Err(
                "au point stratégique, seuls frapper, la production et la posture sont permis".into(),
            );
        }
        if scope == Scope::Signal {
            return Err(
                "ton pilote exécute déjà le signal du joueur : pas d'ordre en double".into(),
            );
        }
        if scope == Scope::Alert && kind == "hold" {
            return Err("en alerte automatique, l'IA peut seulement défendre ou frapper".into());
        }
        let target = w.get(1).ok_or("zone manquante")?;
        if *target == "blob" || (target.starts_with('b') && target[1..].parse::<u32>().is_ok() && target.len() > 1) {
            // cible = un groupe ennemi vu (blob), suivi par son numéro
            if kind != "strike" {
                return Err("seul frapper vise un blob ; défendre/tenir visent une zone ou une base".into());
            }
            let id = if *target == "blob" {
                w.get(2).and_then(|n| n.parse::<u32>().ok())
            } else {
                target[1..].parse::<u32>().ok()
            }
            .ok_or("numéro de blob manquant")?;
            let mut fields = vec![("kind", kind.into()), ("blob", id.to_string())];
            if scope == Scope::Review || scope == Scope::Alert {
                fields.push(("seen", "1".into()));
            }
            return Ok(Tag {
                action: Action::Lever { army, kind: "order", fields },
                label: format!("{verb} le blob {id}"),
            });
        }
        if *target == "base" {
            let base = requester.ok_or("base de qui ? (pas de demandeur)")?;
            return Ok(Tag {
                action: Action::Lever {
                    army,
                    kind: "order",
                    fields: vec![("kind", kind.into()), ("base", base.to_string())],
                },
                label: format!("{verb} la base du demandeur"),
            });
        }
        let zone = target.to_uppercase();
        if !ZONES.contains(&zone.as_str()) {
            return Err(format!("zone inconnue : {zone}"));
        }
        let mut fields = vec![("kind", kind.into()), ("zone", zone.clone())];
        if scope == Scope::Review || scope == Scope::Alert {
            // frappe décidée seule : exige des ennemis mobiles vus dans la zone
            fields.push(("seen", "1".into()));
        }
        return Ok(Tag {
            action: Action::Lever {
                army,
                kind: "order",
                fields,
            },
            label: format!("{verb} zone {zone}"),
        });
    }
    if scope == Scope::Alert {
        return Err(format!(
            "« {verb} » n'est permis que sur demande d'un joueur"
        ));
    }
    if (scope == Scope::Review || scope == Scope::Signal) && verb == "donner" {
        return Err("un don ne se fait que sur demande d'un joueur".into());
    }
    match verb {
        "eclaireur" | "éclaireur" | "explorer" => {
            if scope == Scope::Signal {
                return Err("un éclaireur ne se décide pas sur un signal de joueur".into());
            }
            let zone = w.get(1).ok_or("zone manquante")?.to_uppercase();
            if !ZONES.contains(&zone.as_str()) {
                return Err(format!("zone inconnue : {zone}"));
            }
            Ok(Tag {
                action: Action::Lever {
                    army,
                    kind: "scout",
                    fields: vec![("zone", zone.clone())],
                },
                label: format!("éclaireur vers la zone {zone}"),
            })
        }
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
            let to = named
                .or(requester)
                .ok_or("don à qui ? (pas de demandeur)")?;
            let mut fields = vec![("res", res.to_string()), ("to", to.to_string())];
            if let Some(n) = amount {
                fields.push(("amount", n.to_string()));
            }
            let who = players
                .iter()
                .find(|(_, i)| *i == to)
                .map(|(n, _)| n.as_str())
                .unwrap_or("?");
            let what = match res {
                "mass" => "masse",
                "energy" => "energie",
                _ => "recherche",
            };
            let label = match amount {
                Some(n) => format!("donner {what} {n} à {who}"),
                None => format!("donner {what} à {who}"),
            };
            Ok(Tag {
                action: Action::Lever {
                    army,
                    kind: "give",
                    fields,
                },
                label,
            })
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
                _ => {
                    return Err(
                        "production inconnue (terre, air, mer, tech, rush, defense, normale)"
                            .into(),
                    )
                }
            };
            let m = minutes(w.get(2));
            Ok(Tag {
                action: Action::Lever {
                    army,
                    kind: "focus",
                    fields: vec![("focus", focus.into()), ("minutes", m.clone())],
                },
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
                action: Action::Lever {
                    army,
                    kind: "posture",
                    fields: vec![("phase", phase.into()), ("minutes", m.clone())],
                },
                label: format!("posture {} ({m} min)", w[1]),
            })
        }
        "acu" => {
            let mode = match w.get(1).copied() {
                Some("avancer") | Some("avance") | Some("push") => "push",
                Some("normal") | Some("normale") | Some("reculer") => "normal",
                _ => return Err("acu inconnu (avancer, normal)".into()),
            };
            let m = minutes(w.get(2));
            Ok(Tag {
                action: Action::Lever {
                    army,
                    kind: "acu",
                    fields: vec![("mode", mode.into()), ("minutes", m.clone())],
                },
                label: if mode == "push" {
                    format!("ACU autorisé à avancer ({m} min)")
                } else {
                    "ACU normal".to_string()
                },
            })
        }
        "eco" | "économie" | "economie" => {
            let mode = match w.get(1).copied() {
                Some("normal") | Some("normale") | Some("fin") => "normal",
                _ => "on",
            };
            let m = minutes(w.get(2));
            Ok(Tag {
                action: Action::Lever {
                    army,
                    kind: "eco",
                    fields: vec![("mode", mode.into()), ("minutes", m.clone())],
                },
                label: if mode == "on" {
                    format!("priorité économie ({m} min)")
                } else {
                    "économie normale".to_string()
                },
            })
        }
        "rechercher" | "recherche" => {
            let kind = match w.get(1).copied() {
                Some("pv_acu") | Some("acu") => "pv_acu",
                Some("pv_terre") | Some("terre") => "pv_terre",
                Some("pv_air") | Some("air") => "pv_air",
                Some("pv_marine") | Some("marine") | Some("mer") => "pv_marine",
                Some("pv_base") | Some("base") => "pv_base",
                _ => {
                    return Err(
                        "recherche inconnue (pv_acu, pv_terre, pv_air, pv_marine, pv_base)".into(),
                    )
                }
            };
            Ok(Tag {
                action: Action::Lever {
                    army,
                    kind: "research",
                    fields: vec![("kind", kind.into())],
                },
                label: format!("recherche {kind}"),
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
[[defendre base]] = la base du joueur qui te parle. 3 ordres d'affilée au plus, puis un toutes les 20 s.\n\
- [[donner masse N PSEUDO]] ou [[donner energie N PSEUDO]] : don à un joueur humain allié (N et PSEUDO facultatifs ; \
sans PSEUDO, le don va au joueur qui te parle). [[donner recherche N PSEUDO]] : points de recherche (Research Mode). \
Un don par joueur et par ressource toutes les 45 s.\n\
- [[eclaireur ZONE]] : envoie une unité d'éclairage (si tu en as) voir ce qui se passe dans la zone.\n\
- [[production terre|air|mer|tech|rush|defense|normale MINUTES]] : oriente tes usines (10 min au plus).\n\
- [[posture rush|tech|tortue|contre MINUTES]] : ton attitude générale (10 min au plus).\n\
- [[rechercher pv_acu|pv_terre|pv_air|pv_marine|pv_base]] : un niveau de recherche de points de vie (une demande toutes les 90 s).\n\
Une balise est exécutée tout de suite : ne l'écris que pour une action que tu fais maintenant, \
jamais pour une proposition (« si tu veux… ») ni une condition. Un ordre ou un accord \
du joueur (« vas-y », « défends ma base ») suffit : exécute-le sans redemander ; annonce ce que tu fais en une phrase. Sans demande d'action, \
ne mets aucune balise. Pour un don, n'annonce aucun montant : le jeu affiche lui-même ce qui part vraiment \
(tu gardes au moins la moitié de ton stock). Aucun autre levier n'existe : pas de repli de l'ACU, \
de construction ni de micro ; ne dis jamais que tu le fais, conseille plutôt aux joueurs de le faire.",
        Scope::Review => "POINT STRATÉGIQUE PÉRIODIQUE : personne ne t'a parlé. Décide si tu changes ta production \
ou ta posture au vu de l'état (menaces, rapport de force par catégorie, ce qu'on sait de l'ennemi) :\n\
- [[production terre|air|mer|tech|rush|defense|normale MINUTES]] (10 min au plus)\n\
- [[posture rush|tech|tortue|contre MINUTES]] (10 min au plus)\n\
Si tu changes quelque chose, annonce-le en UNE phrase courte avec ta raison, puis la balise. \
Si rien ne justifie un changement, réponds seulement « RAS », sans balise ni commentaire : \
rien ne sera dit dans le chat. RÔLES : si l'état montre une section « RÔLES DES IA ALLIÉES » non répartie, choisis le tien avec l'outil role \
(attaque : frappes régulières, car le combat rapporte des points de recherche et les IA ennemies en profitent ; soutien : \
tenir et faire l'éco) ; l'allié IA prend l'inverse. Si les rôles sont répartis, respecte le tien : attaque → posture rush \
ou contre et production militaire ; soutien → tortue ou tech et éco. \
Une orientation déjà en cours (voir « Tes leviers ») n'a pas à être renouvelée. \
Ne change pas d'avis sans fait nouveau par rapport à tes décisions récentes (voir le chat). \
Aucun don ni aucune autre action n'est possible ici : n'en promets pas.",
        Scope::Signal => "SIGNAL D'UN JOUEUR : ton pilote DLAI exécute déjà ce signal avec tes unités, \
ne redonne pas l'ordre. La ligne « ORDRE DLAI » de la question dit ce qu'il a réellement fait : décris-le sans le contredire. \
Réponds avec dire en UNE phrase courte à ce joueur : cet ordre, puis ce que tu sais de la zone d'après l'état \
(ennemis repérés, ou rien de repéré), ou une réserve utile. Si le signal le justifie vraiment, tu peux ajuster :\n\
- [[production terre|air|mer|tech|rush|defense|normale MINUTES]] (10 min au plus)\n\
- [[posture rush|tech|tortue|contre MINUTES]] (10 min au plus)\n\
Aucun don ni aucun autre levier ici.",
        Scope::Alert => "ALERTE AUTOMATIQUE : personne ne t'a parlé. Si la menace est sérieuse, préviens tes alliés avec \
dire en UNE phrase courte qui commence par le fait (« 30 unités ennemies en SO vers ta base »), pas par « je préviens ». \
Si la menace est réelle, tu peux envoyer ton groupe la défendre avec [[defendre ZONE]] ou [[defendre base]] \
(base = celle qui est menacée), ou [[tenir ZONE]] ; aucun autre levier n'est permis ici.",
        Scope::Feat => "HAUT FAIT : personne ne t'a parlé. Réagis en UNE phrase courte et naturelle, sans flatterie \
excessive ni point d'exclamation en série, avec dire : félicite le joueur nommé, ou, si c'est toi, réjouis-toi sobrement. \
Si c'est utile, ajoute en quelques mots comment exploiter l'avantage. Aucun levier ici : n'annonce aucune action.",
    }
}

/// Leviers en outils (function calling) permis dans ce contexte, au format neutre
/// {name, description, parameters} ; le pont les convertit en balises et les vérifie comme elles.
pub fn tools(scope: Scope) -> Vec<Value> {
    let zones: Vec<&str> = ZONES.iter().copied().chain(["base"]).collect();
    let minutes = json!({ "type": "integer", "minimum": 1, "maximum": 10, "description": "durée en minutes (10 au plus)" });
    let ordre = |actions: &[&str]| {
        json!({
            "name": "ordre",
            "description": "Envoie ton groupe d'attaque (DarkLegacyAI) défendre, tenir ou frapper une zone. \
        zone « base » = la base du joueur concerné. Pour frapper un groupe ennemi vu, donne plutôt son numéro de blob \
        (liste « Blobs ennemis ») : le groupe marche vers lui. 3 ordres d'affilée au plus (pour corriger \
        ou combiner), puis un toutes les 20 s.",
            "parameters": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": actions },
                    "zone": { "type": "string", "enum": zones },
                    "blob": { "type": "integer", "minimum": 1, "description": "numéro d'un blob ennemi (frapper seulement) ; remplace la zone" },
                },
                "required": ["action"],
                "additionalProperties": false,
            }
        })
    };
    let eclaireur = json!({
        "name": "eclaireur",
        "description": "Envoie une de tes unités d'éclairage (avion ou véhicule éclaireur, si tu en as une libre : voir « Tes leviers ») \
    vers le centre d'une zone pour y voir ce qui s'y passe. À utiliser pour une zone mal connue (renseignement faible, \
    joueur qui demande de fouiller une zone), pas pour une zone déjà vue. Une seule unité, un envoi par zone toutes les 90 s.",
        "parameters": {
            "type": "object",
            "properties": {
                "zone": { "type": "string", "enum": ZONES },
            },
            "required": ["zone"],
            "additionalProperties": false,
        }
    });
    let don = json!({
        "name": "don",
        "description": "Donne de la masse, de l'énergie ou des points de recherche à un joueur humain allié. \
    N'annonce aucun montant : le jeu affiche ce qui part vraiment (tu gardes au moins la moitié de ton stock). \
    Un don par joueur et par ressource toutes les 45 s.",
        "parameters": {
            "type": "object",
            "properties": {
                "ressource": { "type": "string", "enum": ["masse", "energie", "recherche"] },
                "montant": { "type": "integer", "minimum": 1, "description": "facultatif" },
                "joueur": { "type": "string", "description": "pseudo du joueur ; par défaut celui qui te parle" },
            },
            "required": ["ressource"],
            "additionalProperties": false,
        }
    });
    let production = json!({
        "name": "production",
        "description": "Oriente tes usines pendant quelques minutes (« normale » annule l'orientation en cours).",
        "parameters": {
            "type": "object",
            "properties": {
                "orientation": { "type": "string", "enum": ["terre", "air", "mer", "tech", "rush", "defense", "normale"] },
                "minutes": minutes,
            },
            "required": ["orientation", "minutes"],
            "additionalProperties": false,
        }
    });
    let posture = json!({
        "name": "posture",
        "description": "Change ton attitude générale pendant quelques minutes, puis ton pilote DLAI reprend la main.",
        "parameters": {
            "type": "object",
            "properties": {
                "posture": { "type": "string", "enum": ["rush", "tech", "tortue", "contre"] },
                "minutes": minutes,
            },
            "required": ["posture", "minutes"],
            "additionalProperties": false,
        }
    });
    let acu = json!({
        "name": "acu",
        "description": "Autorise ton ACU à avancer sur le front pendant quelques minutes : c'est ton relais mobile \
    (ravitaillement) pour tes unités militaires, au début comme en fin de partie ; l'avancer à portée de tes groupes les \
    garde en condition optimale de combat, et il peut prendre des points d'extracteurs. L'ACU reste ton unité de combat \
    la plus puissante jusqu'à la fin : il ne fuit plus que sur menace très supérieure ou PV bas. En début de partie (avant 15 min) \
    il est puissant mais fragile (PV de départ faibles, avant les améliorations de PV et la recherche de PV ; l'explosion d'un \
    ACU ennemi dépasse ses PV de base). Le jeu mesure un risque continu (danger sur l'ACU, blob rapide ou ACU qui approche, PV, \
    début de partie) et règle la marge de fuite en conséquence (3x la menace alliée sans risque, jusqu'à la prudence normale au \
    risque maximal) : il n'y a pas de refus, l'engagement est gradué. « normal » rend la prudence habituelle.",
        "parameters": {
            "type": "object",
            "properties": {
                "mode": { "type": "string", "enum": ["avancer", "normal"] },
                "minutes": minutes,
            },
            "required": ["mode", "minutes"],
            "additionalProperties": false,
        }
    });
    let eco = json!({
        "name": "eco",
        "description": "Priorité à ton économie pendant quelques minutes (extracteurs, ingénieurs, technologie) : \
    tes usines militaires passent après, et tes groupes ne partent plus en petits paquets sur un signal. \
    À utiliser quand ton revenu de masse est très inférieur à celui des IA ennemies ou que tu stagnes en tech 1. \
    « normal » annule.",
        "parameters": {
            "type": "object",
            "properties": {
                "mode": { "type": "string", "enum": ["prioritaire", "normal"] },
                "minutes": minutes,
            },
            "required": ["mode", "minutes"],
            "additionalProperties": false,
        }
    });
    let recherche = json!({
        "name": "recherche",
        "description": "Met en file d'attente UN niveau d'une recherche de points de vie de Research Mode pour toi : \
    pv_acu (ton ACU : puissant mais fragile en début de partie), pv_terre, pv_air, pv_marine, pv_base. Elle se paie en points de \
    recherche au fil de l'eau, comme tes autres recherches. Une demande toutes les 90 s ; à réserver aux moments où \
    les PV comptent (ACU fragile au début, avant un front).",
        "parameters": {
            "type": "object",
            "properties": {
                "cible": { "type": "string", "enum": ["pv_acu", "pv_terre", "pv_air", "pv_marine", "pv_base"] },
            },
            "required": ["cible"],
            "additionalProperties": false,
        }
    });
    let role = json!({
        "name": "role",
        "description": "Répartit les rôles entre toi et ton allié IA : le premier à parler décide, l'autre prend l'inverse. \
« attaque » = tu fais des frappes régulières (le combat rapporte des points de recherche) ; « soutien » = tu tiens et tu fais l'éco.",
        "parameters": {
            "type": "object",
            "properties": {
                "role": { "type": "string", "enum": ["attaque", "soutien"] },
            },
            "required": ["role"],
            "additionalProperties": false,
        }
    });
    let dire = json!({
        "name": "dire",
        "description": "Seul moyen de parler aux joueurs dans le chat. Une ou deux phrases courtes, utiles aux joueurs : \
    ce que tu fais ou ce qu'il faut savoir. Jamais ton raisonnement, tes outils, leurs délais ni les règles du jeu \
    de leviers. Sans rien d'utile à dire, ne l'appelle pas.",
        "parameters": {
            "type": "object",
            "properties": {
                "texte": { "type": "string", "maxLength": 240 },
            },
            "required": ["texte"],
            "additionalProperties": false,
        }
    });
    let consigne = json!({
        "name": "consigne",
        "description": "Donne une consigne à un allié IA, comme un joueur le ferait dans le chat (canal interne : \
les joueurs ne la voient que si l'équipe compte un humain ou en mode debug). L'allié l'exécute avec ses propres leviers : \
frapper une zone ou un blob, défendre ou tenir une base, production, posture. Une consigne précise (verbe, zone ou \
numéro de blob) et justifiée par ce que TON équipe a vu. Une toutes les 30 s ; l'allié ne peut pas te répondre par une autre consigne.",
        "parameters": {
            "type": "object",
            "properties": {
                "allie": { "type": "string", "description": "pseudo de l'allié IA" },
                "message": { "type": "string", "maxLength": 200 },
            },
            "required": ["allie", "message"],
            "additionalProperties": false,
        }
    });
    let repli = json!({
        "name": "repli",
        "description": "Replie vers ta base UN groupe de tes unités terrestres ou aériennes, ou UNE flotte (vers un port allié du même bassin), qui perd (voir « Groupes » dans « Tes leviers » : \
    seuls les groupes et flottes en déficit sont proposés). Le jeu mesure le rapport de force du groupe contre l'ennemi estimé ; \
    le repli s'arrête de lui-même quand le groupe est reconstitué, que la menace est levée ou que le bilan se renverse : \
    il n'y a pas de durée à donner. Sans groupe : si la part des unités en déficit le justifie (voir « Groupes »), c'est un repli général (tous les groupes en déficit, posture tortue et production défense, rétablies à la fin) ; sinon le groupe le plus faible. Les unités déjà en mission ne sont pas prises.",
        "parameters": {
            "type": "object",
            "properties": {
                "groupe": { "type": "string", "description": "nom du groupe tel qu'écrit dans « Groupes » : une zone (NE, C…) pour le sol, CHASSE-NE ou FRAPPE-C… pour l'air (chasse = anti-air, frappe = bombardiers et canonnières), M3-NE… pour une flotte (bassin d'eau 3)" },
            },
            "additionalProperties": false,
        }
    });
    let attaque = json!({
        "name": "attaque",
        "description": "Envoie UN groupe de tes unités terrestres attaquer en marche agressive (voir « Groupes » dans « Tes leviers » : \
    seuls les groupes qui PEUVENT ATTAQUER sont proposés, avec leur cible). Le pont n'accepte que si le rapport de force du groupe \
    contre l'ennemi estimé de la cible dépasse le seuil d'engagement (au-dessus du seuil de repli). L'attaque s'arrête d'elle-même : \
    cible détruite ou perdue de vue, passage au repli si le groupe perd, ou groupe disparu ; il n'y a pas de durée à donner. \
    Sans groupe : le plus favorable. Les unités déjà en mission ne sont pas prises.",
        "parameters": {
            "type": "object",
            "properties": {
                "groupe": { "type": "string", "description": "nom du groupe tel qu'écrit dans « Groupes » (une zone : NE, C…)" },
            },
            "additionalProperties": false,
        }
    });
    let mut v = match scope {
        Scope::Request => vec![
            ordre(&["defendre", "tenir", "frapper"]),
            repli,
            attaque.clone(),
            eclaireur,
            don,
            production,
            posture,
            acu,
            eco,
            recherche,
            role.clone(),
            consigne.clone(),
        ],
        Scope::Alert => vec![ordre(&["defendre", "frapper"]), repli, consigne.clone()],
        Scope::Review => vec![ordre(&["frapper"]), repli, attaque, eclaireur, production, posture, acu, eco, recherche, role, consigne],
        Scope::Signal => vec![repli, production, posture, acu, eco, recherche, role],
        Scope::Feat => Vec::new(),
    };
    v.push(dire);
    v
}

/// Le pilote de l'IA permet-il cet outil ? « m28 » : tout ; « dlai » (DLAI sans M28) : ordre et posture,
/// mais ni production, acu ni eco (réservés à M28) ; « vanilla » : seulement recherche, don et dire.
pub fn tool_allowed(ai_kind: &str, tool: &str) -> bool {
    match ai_kind {
        "vanilla" => matches!(tool, "recherche" | "don" | "dire"),
        "dlai" => !matches!(tool, "production" | "acu" | "eco"),
        _ => true,
    }
}

/// Consigne ajoutée au message selon le pilote : rien pour M28 (cas par défaut).
pub fn pilot_note(ai_kind: &str) -> &'static str {
    match ai_kind {
        "vanilla" => "Ton pilote est l'IA standard du jeu, pas DarkLegacyAI : tu n'as aucun levier de combat, de production, de posture, \
d'ACU ni d'économie. Tu peux seulement demander une recherche, donner des ressources et parler. Si on te demande un autre \
ordre (replier l'ACU, attaquer, changer de production), dis franchement que tu ne peux pas le faire et conseille au joueur de le faire lui-même.",
        "dlai" => "Ton pilote est DarkLegacyAI (sans M28) : ni orientation de production, ni ACU, ni économie ne sont des leviers disponibles ; \
ne promets pas ces actions.",
        _ => "",
    }
}

/// Appel d'outil → balise équivalente (vérifiée ensuite par `parse`, comme une balise écrite).
pub fn tool_to_tag(name: &str, args: &Value) -> Result<String, String> {
    let s = |k: &str| args[k].as_str().map(str::trim).filter(|v| !v.is_empty());
    let n = |k: &str| args[k].as_u64();
    let tag = match name {
        "ordre" => match (n("blob"), s("zone")) {
            (Some(b), _) => format!("{} blob {b}", s("action").ok_or("action manquante")?),
            (None, Some(z)) => format!("{} {z}", s("action").ok_or("action manquante")?),
            (None, None) => return Err("zone ou blob manquant".into()),
        },
        "eclaireur" => format!("eclaireur {}", s("zone").ok_or("zone manquante")?),
        "repli" => format!("repli {}", s("groupe").unwrap_or("")).trim().to_string(),
        "attaque" => format!("attaque {}", s("groupe").unwrap_or("")).trim().to_string(),
        "don" => {
            let mut t = format!("donner {}", s("ressource").ok_or("ressource manquante")?);
            if let Some(m) = n("montant") {
                t.push_str(&format!(" {m}"));
            }
            if let Some(j) = s("joueur") {
                // un pseudo en un mot : le pont le cherche par préfixe
                t.push_str(&format!(" {}", j.split_whitespace().next().unwrap_or(j)));
            }
            t
        }
        "production" => format!(
            "production {} {}",
            s("orientation").ok_or("orientation manquante")?,
            n("minutes").unwrap_or(3)
        ),
        "posture" => format!(
            "posture {} {}",
            s("posture").ok_or("posture manquante")?,
            n("minutes").unwrap_or(3)
        ),
        "acu" => format!(
            "acu {} {}",
            s("mode").ok_or("mode manquant")?,
            n("minutes").unwrap_or(5)
        ),
        "eco" => format!(
            "eco {} {}",
            if s("mode") == Some("normal") { "normal" } else { "prioritaire" },
            n("minutes").unwrap_or(5)
        ),
        "recherche" => format!("rechercher {}", s("cible").ok_or("cible manquante")?),
        "role" => format!("role {}", s("role").ok_or("rôle manquant")?),
        other => return Err(format!("outil inconnu : {other}")),
    };
    Ok(tag)
}

/// Outils d'un point d'équipe : chaque outil d'action reçoit un paramètre facultatif `ia` (pseudo de
/// l'IA qui exécute ; absent = celle qui décide). `dire`, `role` et `consigne` n'en ont pas.
pub fn with_ia(tools: Vec<Value>, nicks: &[String]) -> Vec<Value> {
    tools
        .into_iter()
        .map(|mut t| {
            let name = t["name"].as_str().unwrap_or("").to_string();
            if !matches!(name.as_str(), "dire" | "role" | "consigne") {
                if let Some(p) = t["parameters"]["properties"].as_object_mut() {
                    p.insert(
                        "ia".into(),
                        json!({
                            "type": "string",
                            "description": format!(
                                "IA de l'équipe qui exécute (une de : {}) ; absent = toi",
                                nicks.join(", ")
                            ),
                        }),
                    );
                }
            }
            t
        })
        .collect()
}

/// Consignes d'un point d'équipe (une seule réponse pour toutes les IA pilotées de l'équipe).
pub const TEAM_RULE: &str = "POINT D'ÉQUIPE : tu décides pour TOUTES les IA de la section « ÉQUIPE D'IA À PILOTER », \
en un seul passage : elles partagent le même renseignement, donc ne leur fais jamais faire la même chose par réflexe. \
1) Si les rôles ne sont pas fixés ou ne conviennent plus, appelle role d'abord (attaque pour toi ; l'autre prend l'inverse). \
2) Chaque outil d'action accepte `ia` : adresse l'ordre à l'IA qui doit l'exécuter. Attaquant : frapper (une cible par IA, \
jamais deux IA sur la même zone ou le même blob), recherche, ACU. Soutien : production, eco, éclaireur, recherche. \
Deux IA ne prennent pas la même posture en même temps sans raison propre à chacune. \
3) N'ordonne rien à une IA dont « Tes leviers » dit qu'elle ne peut pas (pas de force libre, pas d'ordre). \
4) Une seule phrase dire pour toute l'équipe, seulement si tu changes quelque chose. Si rien ne se justifie, n'appelle aucun outil.";

/// Règle commune du mode outils : le chat passe par l'outil dire.
pub const DIRE_RULE: &str = "Chat : seul ce que tu passes à l'outil dire est montré aux joueurs ; ton texte libre \
reste privé, mais n'en écris pas : réponds seulement par des appels d'outils (le texte libre coûte cher et ne sert à \
rien). Dans dire : des faits et des actions, jamais tes outils, leurs délais, tes limites ni ton raisonnement. Ne répète \
pas un conseil ou une alerte que tu as déjà donnés dans le chat récent : ils seront coupés.";

/// Consignes des leviers quand ils sont donnés en outils (le détail est dans leur description).
pub fn help_tools(scope: Scope) -> &'static str {
    match scope {
        Scope::Request => "Leviers : tu agis seulement en appelant les outils fournis (ordre, don, production, posture, recherche), \
jamais en écrivant une balise. Pour voir une zone mal connue (renseignement faible), l'outil eclaireur y envoie une unité d'éclairage. Le pont éclaire déjà seul les zones où la part vue de l'air est faible quand un éclaireur est libre : n'ajoute le tien que pour un autre besoin. Un appel est exécuté tout de suite : ne le fais que pour une action que tu fais maintenant, \
jamais pour une proposition ni une condition. Un ordre ou un accord du joueur \
(« vas-y », « défends ma base ») suffit : exécute-le sans redemander ; annonce ce que tu fais en une phrase (outil dire), sans montant pour un don. Sans demande d'action, n'appelle aucun autre outil que dire. \
Pour frapper un groupe ennemi vu, donne le numéro de son blob. Aucun autre levier n'existe : pas de repli de l'ACU, de construction ni de micro ; ne dis jamais que tu le fais, \
conseille plutôt aux joueurs de le faire.",
        Scope::Review => "POINT STRATÉGIQUE PÉRIODIQUE : personne ne t'a parlé. Décide si tu changes ta production \
ou ta posture au vu de l'état (menaces, rapport de force par catégorie, ce qu'on sait de l'ennemi), avec les outils \
production, posture et recherche. Si tu changes quelque chose, appelle l'outil et annonce le changement avec dire en UNE phrase \
courte (quoi et pourquoi, en une proposition). Si rien ne justifie un changement, n'appelle aucun outil : rien ne sera dit. \
Regarde d'abord ton économie (revenu de masse, ingénieurs, tech) : si elle stagne ou si tu es très en retard sur les IA ennemies, \
l'outil eco est le levier qui corrige la cause ; changer d'orientation de production ne produit rien quand la masse est à 0 %. \
« phase DLAI » dans « Tes leviers » dit si ta posture vient de ton pilote ou de toi ; une tortue peut se renouveler si sa raison persiste. \
Ton ACU est ton relais mobile et ton unité de combat la plus puissante, y compris en fin de partie : l'outil acu \
l'avance à portée de tes groupes sur le front (pas besoin que la zone soit calme), mais en début de partie il est fragile \
et très sensible aux risques (blobs rapides, ACU kamikazes) : le jeu règle seul sa marge de fuite selon le risque (visible \
dans « Tes leviers »). Ses améliorations de PV (et la \
recherche de PV) le renforcent à partir du milieu de partie ; ton pilote les prend en priorité tôt. \
production air seulement si des avions ennemis menacent réellement tes bases. \
Une orientation déjà en cours (voir « Tes leviers ») n'a pas à être renouvelée. Ne change pas d'avis sans fait nouveau \
par rapport à tes décisions récentes (voir le chat). Si nos totaux terre/air égalent ou dépassent ce qu'on voit de \
l'ennemi et qu'aucun ACU n'est menacé, préfère une posture rush ou contre pour mettre la pression ; tortue seulement \
face à une supériorité ennemie nette. LE COMBAT RAPPORTE DES POINTS DE RECHERCHE : les IA ennemies en gagnent en frappant \
sans cesse, une IA passive prend du retard. Si un groupe ennemi est vu (« Blobs ennemis » ou une zone avec des unités \
mobiles) et que ta force ne lui est pas nettement inférieure, frappe-le avec l'outil ordre (frapper, avec son numéro de blob \
ou sa zone) plutôt que d'attendre : cible de préférence un groupe isolé, léger, ou qui s'approche de nos bases ; évite un blob \
bien plus lourd que ta force. Un ordre à la fois (puis un toutes les 20 s), à annoncer en une phrase. Défendre et tenir \
ne sont pas permis ici. Les PV de ton ACU et de tes unités viennent aussi de la recherche (outil recherche : pv_acu \
surtout tôt, quand l'ACU est fragile). Aucun don ni aucune autre action n'est possible ici : n'en promets pas.",
        Scope::Alert => "ALERTE AUTOMATIQUE : personne ne t'a parlé. Si la menace est sérieuse, préviens tes alliés avec \
dire en UNE phrase courte qui commence par le fait (« 30 unités ennemies en SO vers ta base »), pas par « je préviens ». \
N'envoie ton groupe (outil ordre) que si un ACU ou un Centre logistique est en danger élevé ou critique \
et que ton groupe peut arriver à temps. Si des ennemis sont VUS, préfère frapper leur blob (numéro) ou leur zone : \
tu les engages et tu gagnes des points de recherche ; défendre (zone « base » = la base menacée) seulement quand le \
danger est une zone sans ennemi visible, et un ordre défendre immobilise ton groupe 40 s une fois arrivé. Sinon aucun \
ordre : ton pilote DLAI défend seul. Aucun autre levier n'est permis ici.",
        Scope::Signal => "SIGNAL D'UN JOUEUR : ton pilote DLAI exécute déjà ce signal avec tes unités, ne redonne pas \
l'ordre. La ligne « ORDRE DLAI » de la question dit ce qu'il a réellement fait : décris-le sans le contredire. Réponds avec dire en UNE phrase courte à ce joueur : cet ordre, puis ce que tu sais de la zone d'après l'état (ennemis repérés, ou rien \
de repéré), ou une réserve utile. Si le signal le justifie vraiment, tu peux ajuster ta production ou ta posture avec \
leurs outils. Aucun don ni aucun autre levier ici.",
        Scope::Feat => "HAUT FAIT : personne ne t'a parlé. Réagis en UNE phrase courte et naturelle, sans flatterie \
excessive ni point d'exclamation en série, avec dire : félicite le joueur nommé, ou, si c'est toi, réjouis-toi sobrement. \
Si c'est utile, ajoute en quelques mots comment exploiter l'avantage. Aucun levier ici : n'annonce aucune action.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pilot_filters_tools() {
        assert!(tool_allowed("m28", "acu"));
        assert!(!tool_allowed("dlai", "eco") && tool_allowed("dlai", "ordre"));
        for t in ["ordre", "eclaireur", "production", "posture", "acu", "eco", "role", "repli", "attaque"] {
            assert!(!tool_allowed("vanilla", t), "{t}");
        }
        for t in ["recherche", "don", "dire"] {
            assert!(tool_allowed("vanilla", t), "{t}");
        }
        assert!(pilot_note("vanilla").contains("replier l'ACU"));
        assert!(pilot_note("m28").is_empty());
    }

    #[test]
    fn repli_tool_becomes_tag() {
        assert_eq!(tool_to_tag("repli", &json!({ "groupe": "NE" })).unwrap(), "repli NE");
        assert_eq!(tool_to_tag("repli", &json!({})).unwrap(), "repli");
        for sc in [Scope::Request, Scope::Alert, Scope::Review, Scope::Signal] {
            assert!(tools(sc).iter().any(|t| t["name"] == "repli"), "{sc:?}");
        }
        assert!(!tools(Scope::Feat).iter().any(|t| t["name"] == "repli"));
    }

    #[test]
    fn attaque_tool_becomes_tag() {
        assert_eq!(tool_to_tag("attaque", &json!({ "groupe": "NE" })).unwrap(), "attaque NE");
        assert_eq!(tool_to_tag("attaque", &json!({})).unwrap(), "attaque");
        assert!(tools(Scope::Request).iter().any(|t| t["name"] == "attaque"));
        assert!(tools(Scope::Review).iter().any(|t| t["name"] == "attaque"));
        assert!(!tools(Scope::Alert).iter().any(|t| t["name"] == "attaque"));
    }

    #[test]
    fn tools_become_tags() {
        let p = vec![("Wafls".to_string(), 1)];
        let tag = tool_to_tag(
            "don",
            &json!({ "ressource": "masse", "montant": 300, "joueur": "Wafls" }),
        )
        .unwrap();
        assert_eq!(tag, "donner masse 300 Wafls");
        assert!(parse(&tag, 2, Some(1), Scope::Request, &p).is_ok());
        assert_eq!(
            tool_to_tag("ordre", &json!({ "action": "defendre", "zone": "base" })).unwrap(),
            "defendre base"
        );
        assert_eq!(
            tool_to_tag("production", &json!({ "orientation": "air", "minutes": 4 })).unwrap(),
            "production air 4"
        );
        assert!(tool_to_tag("eclaireur", &json!({})).is_err());
        assert_eq!(tool_to_tag("eclaireur", &json!({ "zone": "NE" })).unwrap(), "eclaireur NE");
        assert!(tool_to_tag("ordre", &json!({ "action": "frapper" })).is_err());
        let names: Vec<String> = tools(Scope::Alert)
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names, vec!["ordre", "repli", "consigne", "dire"]);
        assert_eq!(tools(Scope::Review).len(), 12);
        let team = with_ia(tools(Scope::Review), &["A".into(), "B".into()]);
        let has_ia = |n: &str| team.iter().find(|t| t["name"] == n).is_some_and(|t| t["parameters"]["properties"]["ia"].is_object());
        assert!(has_ia("ordre") && has_ia("production") && !has_ia("role") && !has_ia("dire") && !has_ia("consigne"));
        assert_eq!(
            tool_to_tag("acu", &json!({ "mode": "avancer", "minutes": 4 })).unwrap(),
            "acu avancer 4"
        );
        assert!(parse("acu avancer 4", 2, None, Scope::Review, &p).is_ok());
        assert!(parse("eco prioritaire 6", 2, None, Scope::Review, &p).is_ok());
        assert!(parse("eco normal", 2, None, Scope::Signal, &p).is_ok());
        assert!(parse("acu avancer 4", 2, None, Scope::Alert, &p).is_err());
        assert_eq!(
            tool_to_tag("recherche", &json!({ "cible": "pv_acu" })).unwrap(),
            "rechercher pv_acu"
        );
        assert!(parse("rechercher pv_acu", 2, None, Scope::Review, &p).is_ok());
        assert!(parse("rechercher pv_x", 2, None, Scope::Review, &p).is_err());
        assert!(parse("rechercher pv_acu", 2, None, Scope::Alert, &p).is_err());
        assert_eq!(tool_to_tag("role", &json!({ "role": "attaque" })).unwrap(), "role attaque");
        assert_eq!(
            tool_to_tag("ordre", &json!({ "action": "frapper", "blob": 4 })).unwrap(),
            "frapper blob 4"
        );
        assert!(tool_to_tag("ordre", &json!({ "action": "frapper" })).is_err());
        assert_eq!(tools(Scope::Feat).len(), 1);
    }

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
        assert_eq!(
            zones_in("Menace en zone N et zone SO, rien en zone N."),
            vec!["N", "SO"]
        );
        assert!(zones_in("Le nord bouge, zone x").is_empty());
    }

    #[test]
    fn parses_and_gates() {
        let p = vec![("Wafls".to_string(), 1), ("AzKite".to_string(), 3)];
        let t = parse("défendre so", 2, Some(1), Scope::Alert, &p).unwrap();
        assert!(matches!(t.action, Action::Lever { kind: "order", .. }));
        assert!(parse("frapper C", 2, Some(1), Scope::Alert, &p).is_ok());
        assert_eq!(parse("eclaireur ne", 2, None, Scope::Review, &p).unwrap().label, "éclaireur vers la zone NE");
        assert!(parse("eclaireur XX", 2, None, Scope::Request, &p).is_err());
        assert!(parse("eclaireur NE", 2, None, Scope::Alert, &p).is_err());
        assert!(parse("eclaireur NE", 2, None, Scope::Signal, &p).is_err());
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
        let t = parse(
            "donner recherche 200 AzKite",
            2,
            Some(1),
            Scope::Request,
            &p,
        )
        .unwrap();
        assert_eq!(t.label, "donner recherche 200 à AzKite");
        assert!(parse("donner energie à Inconnu", 2, Some(1), Scope::Request, &p).is_err());
        assert!(parse("defendre XX", 2, Some(1), Scope::Request, &p).is_err());
        assert!(parse("posture tortue", 2, None, Scope::Request, &p).is_ok());
        assert!(parse("posture tortue 4", 2, None, Scope::Review, &p).is_ok());
        assert!(parse("defendre SO", 2, None, Scope::Review, &p).is_err());
        // frapper : permis seul (point stratégique, alerte), sur zone ou blob, avec contrôle « vu » côté jeu
        let t = parse("frapper blob 4", 2, None, Scope::Review, &p).unwrap();
        assert_eq!(t.label, "frapper le blob 4");
        assert!(parse("frapper b4", 2, None, Scope::Alert, &p).is_ok());
        assert!(parse("frapper SO", 2, None, Scope::Review, &p).is_ok());
        assert!(parse("defendre blob 4", 2, Some(1), Scope::Request, &p).is_err());
        assert!(parse("tenir SO", 2, None, Scope::Alert, &p).is_err());
        assert!(parse("donner masse", 2, Some(1), Scope::Review, &p).is_err());
    }
}
