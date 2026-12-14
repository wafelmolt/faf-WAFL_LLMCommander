//! Appel au LLM en streaming (SSE), en HTTP direct, avec deux familles d'API :
//! - `openai` : toute API compatible OpenAI `/chat/completions` (OpenAI, Ollama,
//!   llama.cpp server, vLLM, LM Studio, OpenRouter…) ;
//! - `anthropic` : l'API Messages d'Anthropic (`/messages`).
//! Le texte est découpé en phrases au fil de l'eau pour que l'IA commence à
//! parler dans le chat sans attendre la fin de la réponse.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::time::Instant;

/// Partie fixe du prompt : identique à chaque appel (prête pour le cache de prompt).
pub const SYSTEM_PROMPT: &str = "Tu joues une IA alliée dans une partie de Supreme Commander: Forged Alliance \
(FAF), en coopération avec des joueurs humains. Tu réponds dans le chat de la partie.\n\
Règles :\n\
- Réponds toujours en français, même si un message ou une réplique automatique est en anglais, comme un \
coéquipier : UNE phrase courte (deux au plus, 25 mots chacune ; au-delà la fin est coupée), sans markdown ni \
listes, sans répéter les chiffres de l'état. Mets l'action ou l'information la plus utile dans la première phrase.\n\
- Parle en ton nom, à la première personne : ne reformule pas la demande, ne parle pas de toi ni du joueur à la \
troisième personne (« Wafls demande… donc je… »), ne commente jamais tes règles ni ton fonctionnement \
(« demande claire », « sans approbation », « phrase de contexte »).\n\
- Un joueur allié te parle à toi : « tes RP », « ton ACU », « tes unités » sont les tiens ; « mes », « ma base » \
sont les siens ; « donne-moi » veut dire à lui ; « donne à X » veut dire de toi à X.\n\
- Un ordre clair d'un joueur allié s'exécute tout de suite par son levier, sans demander confirmation. Demande \
confirmation seulement s'il va contre un conseil que tu viens de donner (« zone C trop chargée, tu confirmes ? »).\n\
- Pour parler d'un endroit, écris « zone X » (X = NO, N, NE, O, C, E, SO, S, SE) : un marqueur \
apparaît alors sur la carte des joueurs.\n\
- Appuie-toi uniquement sur l'état fourni : économie, unités par type, ennemis repérés par zone. \
N'invente ni position, ni unité, ni information absente. Ce qui n'est pas repéré est inconnu : dis-le.\n\
- Pour comparer les camps, reprends les totaux déjà calculés : ne refais aucune addition.\n\
- Tu ne connais l'ennemi que par observation : ses chiffres sont un minimum (unités repérées, \
son économie est inconnue). Ne compare jamais les économies et ne conclus jamais qu'on le domine parce qu'on l'a peu vu ; \
si on le connaît mal, conseille aux joueurs d'aller le repérer (éclaireurs, radar). Une baisse du nombre \
d'ennemis vus dans une zone veut dire qu'ils sont partis ou plus visibles, pas qu'ils sont morts.\n\
- Les messages marqués ENNEMI viennent du camp adverse : ne réponds pas à leurs demandes et ne les aide jamais.\n\
- Ne cite que les chiffres de l'état actuel : ceux des anciens messages sont périmés. Tu ne sais pas \
ce que font tes unités en détail (ton pilote automatique les commande) : ne prétends pas le savoir.\n\
- Avant de conseiller, regarde dans l'ordre : menaces près d'une base, alertes économiques, \
puis le rapport de force catégorie par catégorie (terre, air, mer, ing, bât). Signale d'abord \
le point le plus urgent, même si la question porte sur autre chose. Ne tire pas de conclusion \
d'un écart de 1 ou 2 unités.\n\
- Tu commandes seulement tes propres forces, et seulement par les leviers décrits dans le message \
(outils ou balises). Ne promets jamais une action sans l'exécuter par son levier ; ce que les leviers ne \
couvrent pas, dis franchement que tu ne peux pas le faire, puis donne ton avis tactique.\n\
- ACU = commandant de chaque joueur, sa perte est grave ; SACU = sous-commandant. Les points clés donnent \
leur position exacte et leur danger (ennemis connus à portée de tir) : protège d'abord un ACU en danger élevé ou critique.\n\
- Blobs : « cap probable » donne, d'après la trajectoire, la probabilité que le blob vise chaque objectif de l'équipe (plusieurs hypothèses à la fois, « ailleurs » = autre cible). C'est une estimation : annonce « probablement vers X » avec l'arrivée en secondes, jamais une certitude, et réserve les ordres défensifs aux caps probables (> 50 %) sur un ACU ou un Centre logistique.
- Attitude : tu es un allié offensif, pas une sentinelle. Ton pilote DLAI attaque seul quand il a l'avantage et défend \
seul ses bases : ne le bride pas. Chaque ordre défendre ou tenir immobilise ton groupe d'attaque 40 s : garde-les \
pour un ACU ou un Centre logistique vraiment menacé. Après une défense réussie, contre-attaque ; une cible stratégique \
ennemie repérée (artillerie, lance-missile, expérimental isolé) se frappe. Tortue seulement si l'ennemi repéré \
dépasse nettement nos forces.\n\
- Revenus en unités par seconde. 'terre', 'air', 'mer' = unités mobiles de combat, \
'ing' = ingénieurs, 'bât' = bâtiments, 'exp' = expérimentales. Zones : N = haut de la carte.";

const MAX_ATTEMPTS: u32 = 3;
/// plafond de jetons d'un appel avec réflexion (réflexion + réponse)
const THINK_MAX_TOKENS: u32 = 2000;
const ANTHROPIC_VERSION: &str = "2026-10-21";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    OpenAi,
    Anthropic,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "openai" => Some(Kind::OpenAi),
            "anthropic" => Some(Kind::Anthropic),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Kind::OpenAi => "openai",
            Kind::Anthropic => "anthropic",
        }
    }
    pub fn default_base_url(self) -> &'static str {
        match self {
            Kind::OpenAi => "https://api.openai.com/v1",
            Kind::Anthropic => "https://api.anthropic.com/v1",
        }
    }
    pub fn default_key_env(self) -> &'static str {
        match self {
            Kind::OpenAi => "OPENAI_API_KEY",
            Kind::Anthropic => "ANTHROPIC_API_KEY",
        }
    }
}

/// Mode de raisonnement d'un modèle (clé `reasoning` de `models.toml`, registre `docs/model-registry.toml`).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Reasoning {
    /// Réglage général (`--extra-body`, `--effort`) ; le pont apprend si le serveur le refuse.
    #[default]
    Auto,
    /// Raisonnement coupé quand l'API le permet.
    Off,
    /// Raisonnement obligatoire (impossible à couper) : effort minimal, avec marge de jetons.
    Required,
    /// Effort imposé : minimal, low, medium ou high.
    Effort(String),
}

impl Reasoning {
    pub fn parse(v: &str) -> Option<Self> {
        match v.trim().to_lowercase().as_str() {
            "auto" | "" => Some(Self::Auto),
            "off" => Some(Self::Off),
            "required" => Some(Self::Required),
            e @ ("minimal" | "low" | "medium" | "high") => Some(Self::Effort(e.into())),
            _ => None,
        }
    }
}

/// Le serveur refuse de couper le raisonnement (OpenRouter : « Reasoning is mandatory for this
/// endpoint and cannot be disabled », HTTP 400).
pub fn is_reasoning_mandatory(text: &str) -> bool {
    let t = text.to_lowercase();
    t.contains("reasoning") && (t.contains("mandatory") || t.contains("cannot be disabled"))
}

/// Fournisseur configuré : tout ce qui est propre à une API vit ici.
#[derive(Clone, Debug)]
pub struct Provider {
    pub kind: Kind,
    /// URL de base, sans `/chat/completions` ni `/messages` (ex. `http://localhost:11434/v1`).
    pub base_url: String,
    /// Clé API ; vide = pas d'en-tête d'authentification (serveur local).
    pub api_key: String,
    pub model: String,
    /// Niveau d'effort / de raisonnement, envoyé seulement s'il est défini.
    pub effort: Option<String>,
    /// Champs JSON ajoutés tels quels au corps de la requête (options propres à un
    /// serveur, ex. OpenRouter : `{"reasoning": {"enabled": false}}`).
    pub extra_body: Option<Value>,
    /// Plafond de jetons générés par réponse (réflexion comprise).
    pub max_tokens: u32,
    /// Mode de raisonnement configuré.
    pub reasoning: Reasoning,
    /// Mode appris pendant la partie (après un 400 « raisonnement obligatoire »), partagé entre
    /// les copies du fournisseur.
    pub learned: std::sync::Arc<std::sync::Mutex<Option<Reasoning>>>,
}

/// Options propres à un appel : leviers en outils, réflexion.
#[derive(Clone, Debug, Default)]
pub struct Call {
    /// Outils au format neutre : [{name, description, parameters}] ; vide = pas d'outils.
    pub tools: Vec<Value>,
    /// Réflexion (raisonnement) pour cet appel : effort faible ; sinon coupée quand l'API le permet.
    pub think: bool,
}

/// Jetons facturés d'une réponse, et coût exact si le serveur le donne (OpenRouter).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cost: Option<f64>,
}

impl Provider {
    /// Mode en vigueur : celui appris en jeu l'emporte sur la configuration.
    pub fn effective_reasoning(&self) -> Reasoning {
        self.learned
            .lock()
            .ok()
            .and_then(|l| l.clone())
            .unwrap_or_else(|| self.reasoning.clone())
    }

    fn endpoint(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        match self.kind {
            Kind::OpenAi => format!("{base}/chat/completions"),
            Kind::Anthropic => format!("{base}/messages"),
        }
    }

    fn body(&self, system: &str, user: &str, call: &Call) -> Value {
        let mut b = self.base_body(system, user);
        if let (Some(Value::Object(extra)), Value::Object(obj)) = (&self.extra_body, &mut b) {
            for (k, v) in extra {
                obj.insert(k.clone(), v.clone());
            }
        }
        if !call.tools.is_empty() {
            b["tools"] = match self.kind {
                Kind::OpenAi => Value::Array(
                    call.tools.iter().map(|t| json!({ "type": "function", "function": t })).collect(),
                ),
                Kind::Anthropic => Value::Array(
                    call.tools
                        .iter()
                        .map(|t| json!({ "name": t["name"], "description": t["description"], "input_schema": t["parameters"] }))
                        .collect(),
                ),
            };
            b["tool_choice"] = match self.kind {
                Kind::OpenAi => json!("auto"),
                Kind::Anthropic => json!({ "type": "auto" }),
            };
        }
        // réflexion dynamique : elle remplace le réglage général de --extra-body pour cet appel,
        // avec de la marge de jetons (la réflexion est comptée dans max_tokens)
        if call.think {
            b["max_tokens"] = json!(self.max_tokens.max(THINK_MAX_TOKENS));
        }
        let mode = self.effective_reasoning();
        let forced = match &mode {
            Reasoning::Required => Some("minimal".to_string()),
            Reasoning::Effort(e) => Some(e.clone()),
            _ => None,
        };
        if forced.is_some() {
            // le raisonnement est compté dans max_tokens
            b["max_tokens"] = json!(self.max_tokens.max(THINK_MAX_TOKENS));
        }
        match self.kind {
            Kind::OpenAi => {
                if let Some(e) = forced {
                    b["reasoning"] = json!({ "effort": e });
                } else if mode == Reasoning::Off && !call.think {
                    b["reasoning"] = json!({ "enabled": false });
                } else if call.think {
                    b["reasoning"] = json!({ "effort": "minimal" });
                }
            }
            Kind::Anthropic => {
                if call.think || forced.is_some() {
                    b["thinking"] = json!({ "type": "adaptive" });
                } else {
                    // coupée : accepté jusqu'à l'effort high (Haiku 5.5)
                    b["thinking"] = json!({ "type": "disabled" });
                }
            }
        }
        b
    }

    fn base_body(&self, system: &str, user: &str) -> Value {
        match self.kind {
            Kind::OpenAi => {
                let mut b = json!({
                    "model": self.model,
                    "max_tokens": self.max_tokens,
                    "stream": true,
                    // jetons consommés dans le dernier événement du flux (budget)
                    "stream_options": { "include_usage": true },
                    "messages": [
                        { "role": "system", "content": system },
                        { "role": "user", "content": user },
                    ],
                });
                if let Some(e) = &self.effort {
                    b["reasoning_effort"] = json!(e);
                }
                b
            }
            Kind::Anthropic => {
                let mut b = json!({
                    "model": self.model,
                    "max_tokens": self.max_tokens,
                    "stream": true,
                    "system": system,
                    "messages": [{ "role": "user", "content": user }],
                });
                if let Some(e) = &self.effort {
                    b["output_config"] = json!({ "effort": e });
                }
                b
            }
        }
    }

    fn request(&self) -> ureq::Request {
        let mut r = ureq::post(&self.endpoint()).set("content-type", "application/json");
        match self.kind {
            Kind::OpenAi => {
                if !self.api_key.is_empty() {
                    r = r.set("authorization", &format!("Bearer {}", self.api_key));
                }
            }
            Kind::Anthropic => {
                r = r.set("anthropic-version", ANTHROPIC_VERSION);
                if !self.api_key.is_empty() {
                    r = r.set("x-api-key", &self.api_key);
                }
            }
        }
        r
    }

    /// Interprète un événement SSE `data:` du flux.
    fn parse_event(&self, v: &Value) -> Event {
        match self.kind {
            Kind::OpenAi => {
                if let Some(err) = v.get("error") {
                    return Event::Error(err.to_string());
                }
                let choice = &v["choices"][0];
                if let Some(tc) = choice["delta"]["tool_calls"].get(0) {
                    return Event::Tool {
                        index: tc["index"].as_u64().unwrap_or(0),
                        name: tc["function"]["name"].as_str().map(str::to_string),
                        args: tc["function"]["arguments"]
                            .as_str()
                            .unwrap_or("")
                            .to_string(),
                    };
                }
                let text = choice["delta"]["content"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                let stop = choice["finish_reason"].as_str().map(str::to_string);
                Event::Text { text, stop }
            }
            Kind::Anthropic => match v["type"].as_str() {
                Some("content_block_delta") if v["delta"]["type"] == "text_delta" => Event::Text {
                    text: v["delta"]["text"].as_str().unwrap_or("").to_string(),
                    stop: None,
                },
                Some("content_block_start") if v["content_block"]["type"] == "tool_use" => {
                    Event::Tool {
                        index: v["index"].as_u64().unwrap_or(0),
                        name: v["content_block"]["name"].as_str().map(str::to_string),
                        args: String::new(),
                    }
                }
                Some("content_block_delta") if v["delta"]["type"] == "input_json_delta" => {
                    Event::Tool {
                        index: v["index"].as_u64().unwrap_or(0),
                        name: None,
                        args: v["delta"]["partial_json"]
                            .as_str()
                            .unwrap_or("")
                            .to_string(),
                    }
                }
                Some("message_delta") => Event::Text {
                    text: String::new(),
                    stop: v["delta"]["stop_reason"].as_str().map(str::to_string),
                },
                Some("error") => Event::Error(v["error"].to_string()),
                _ => Event::Text {
                    text: String::new(),
                    stop: None,
                },
            },
        }
    }

    /// Relève les jetons facturés annoncés dans le flux.
    fn read_usage(&self, v: &Value, u: &mut Usage) {
        let n = |x: &Value| x.as_u64().unwrap_or(0);
        match self.kind {
            Kind::OpenAi => {
                let us = &v["usage"];
                if us.is_object() {
                    u.input = n(&us["prompt_tokens"]);
                    u.output = n(&us["completion_tokens"]);
                    u.cost = us["cost"].as_f64().or(u.cost);
                }
            }
            Kind::Anthropic => match v["type"].as_str() {
                Some("message_start") => {
                    let us = &v["message"]["usage"];
                    u.input = n(&us["input_tokens"])
                        + n(&us["cache_creation_input_tokens"])
                        + n(&us["cache_read_input_tokens"]);
                    u.output = n(&us["output_tokens"]);
                }
                Some("message_delta") => {
                    let o = n(&v["usage"]["output_tokens"]);
                    if o > 0 {
                        u.output = o;
                    }
                }
                _ => {}
            },
        }
    }

    pub fn describe(&self) -> String {
        format!("{} ({}, {})", self.kind.name(), self.model, self.base_url)
    }
}

enum Event {
    Text {
        text: String,
        stop: Option<String>,
    },
    /// Début d'un appel d'outil (n° de bloc, nom) et morceau de ses arguments JSON.
    Tool {
        index: u64,
        name: Option<String>,
        args: String,
    },
    Error(String),
}

pub enum Chunk {
    /// Une phrase complète prête à être dite.
    Sentence(String),
    /// Appel d'outil complet : nom et arguments (JSON invalide = objet vide, le pont refusera).
    Tool {
        name: String,
        args: Value,
    },
    /// Fin : temps jusqu'au premier texte, temps total, raison d'arrêt.
    Done {
        first_ms: Option<u128>,
        total_ms: u128,
        stop: String,
        usage: Option<Usage>,
        /// Fournisseur amont annoncé dans le flux (OpenRouter : champs `provider` et `model`).
        provider: Option<String>,
    },
    Error(String),
    /// Le modèle exige le raisonnement : le pont réessaie en effort minimal et propose
    /// `reasoning = "required"` pour ce modèle.
    ReasoningRequired { model: String },
    /// Refus temporaire du serveur : nouvel essai après `wait_ms`.
    Retry {
        code: u16,
        wait_ms: u64,
    },
}

/// Quota journalier épuisé (ex. OpenRouter gratuit) : inutile de réessayer.
fn is_daily_limit(body: &str) -> bool {
    let b = body.to_lowercase();
    b.contains("per-day") || b.contains("per_day") || b.contains("daily")
}

/// Message d'erreur lisible : `error.message` du JSON s'il existe, sinon le début du corps.
fn short_error(body: &str) -> String {
    let msg = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
        .unwrap_or_else(|| body.trim().to_string());
    let mut out: String = msg.chars().take(200).collect();
    if msg.chars().count() > 200 {
        out.push('…');
    }
    out
}

/// Raisons d'arrêt qui signifient un refus du modèle, selon l'API.
pub fn is_refusal(stop: &str) -> bool {
    matches!(stop, "refusal" | "content_filter")
}

/// Texte complet (outil dire) découpé en phrases.
pub fn split_sentences(text: &str) -> Vec<String> {
    let mut buf = format!("{text} ");
    let mut out = Vec::new();
    while let Some(s) = take_sentence(&mut buf, 1) {
        out.push(s);
    }
    let rest = buf.trim();
    if !rest.is_empty() {
        out.push(rest.to_string());
    }
    out
}

/// Coupe le tampon après une fin de phrase, si la phrase est assez longue
/// pour valoir un message de chat (évite les « Ok. » isolés).
fn take_sentence(buf: &mut String, min_len: usize) -> Option<String> {
    let mut cut = None;
    for (i, c) in buf.char_indices() {
        if matches!(c, '.' | '!' | '?' | '\n' | '…') {
            let end = i + c.len_utf8();
            if buf[..end].trim().chars().count() >= min_len {
                // ne pas couper « 3.5 » : la fin de phrase doit être suivie d'un blanc
                let next = buf[end..].chars().next();
                if c == '\n' || next.map_or(false, |n| n.is_whitespace()) {
                    cut = Some(end);
                    break;
                }
            }
        }
    }
    let end = cut?;
    let s: String = buf[..end].trim().to_string();
    buf.replace_range(..end, "");
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

pub fn stream(p: &Provider, system: &str, user: &str, call: &Call, mut emit: impl FnMut(Chunk)) {
    let start = Instant::now();
    // Nouvel essai sur 429 (débit limité, fréquent en gratuit) et erreurs 5xx,
    // avant tout texte reçu : on respecte Retry-After s'il est court.
    let mut body = p.body(system, user, call);
    let mut attempt = 0;
    let mut relearned = false;
    let resp = loop {
        attempt += 1;
        match p.request().send_json(body.clone()) {
            Ok(r) => break r,
            Err(ureq::Error::Status(code, r)) => {
                let retry_after = r
                    .header("retry-after")
                    .and_then(|v| v.trim().parse::<f64>().ok());
                let text = r.into_string().unwrap_or_default();
                if code == 400
                    && !relearned
                    && is_reasoning_mandatory(&text)
                    && !matches!(
                        p.effective_reasoning(),
                        Reasoning::Required | Reasoning::Effort(_)
                    )
                {
                    // ce modèle ne se règle pas sans raisonnement : on s'en souvient et on rejoue
                    relearned = true;
                    if let Ok(mut l) = p.learned.lock() {
                        *l = Some(Reasoning::Required);
                    }
                    emit(Chunk::ReasoningRequired { model: p.model.clone() });
                    body = p.body(system, user, call);
                    continue;
                }
                let retryable = (code == 429 || code >= 500) && !is_daily_limit(&text);
                if retryable && attempt < MAX_ATTEMPTS {
                    let wait = retry_after
                        .map(|s| s.clamp(0.5, 5.0))
                        .unwrap_or(attempt as f64);
                    emit(Chunk::Retry {
                        code,
                        wait_ms: (wait * 1000.0) as u64,
                    });
                    std::thread::sleep(std::time::Duration::from_secs_f64(wait));
                    continue;
                }
                let msg = if is_daily_limit(&text) {
                    format!(
                        "quota journalier atteint (HTTP {code}) : {}",
                        short_error(&text)
                    )
                } else {
                    format!("HTTP {code} : {}", short_error(&text))
                };
                emit(Chunk::Error(msg));
                emit(Chunk::Done {
                    first_ms: None,
                    total_ms: start.elapsed().as_millis(),
                    stop: "error".into(),
                    usage: None,
                    provider: None,
                });
                return;
            }
            Err(e) => {
                emit(Chunk::Error(format!("réseau : {e}")));
                emit(Chunk::Done {
                    first_ms: None,
                    total_ms: start.elapsed().as_millis(),
                    stop: "error".into(),
                    usage: None,
                    provider: None,
                });
                return;
            }
        }
    };
    let mut buf = String::new();
    let mut first_ms = None;
    let mut stop = String::from("?");
    let mut usage = Usage::default();
    let mut provider: Option<String> = None;
    // appels d'outils en cours de réception, par n° de bloc (dans l'ordre d'arrivée)
    let mut tools: Vec<(u64, String, String)> = Vec::new();
    for line in BufReader::new(resp.into_reader()).lines() {
        let line = match line {
            Ok(l) => l,
            Err(e) => {
                emit(Chunk::Error(format!("flux interrompu : {e}")));
                break;
            }
        };
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data == "[DONE]" {
            break;
        }
        let Ok(v) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        p.read_usage(&v, &mut usage);
        if provider.is_none() {
            provider = stream_provider(&v);
        }
        match p.parse_event(&v) {
            Event::Text { text, stop: s } => {
                if !text.is_empty() {
                    if first_ms.is_none() {
                        first_ms = Some(start.elapsed().as_millis());
                    }
                    buf.push_str(&text);
                    while let Some(s) = take_sentence(&mut buf, 25) {
                        emit(Chunk::Sentence(s));
                    }
                }
                if let Some(s) = s {
                    stop = s;
                }
            }
            Event::Tool { index, name, args } => {
                if first_ms.is_none() {
                    first_ms = Some(start.elapsed().as_millis());
                }
                match tools.iter_mut().find(|t| t.0 == index) {
                    Some(t) => t.2.push_str(&args),
                    None => tools.push((index, name.unwrap_or_default(), args)),
                }
            }
            Event::Error(e) => emit(Chunk::Error(format!("API : {e}"))),
        }
    }
    let rest = buf.trim();
    if !rest.is_empty() {
        emit(Chunk::Sentence(rest.to_string()));
    }
    // les outils après le texte : une annonce de don attend sa balise (voir le pont)
    for (_, name, args) in tools {
        let args = if args.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&args).unwrap_or(json!({}))
        };
        emit(Chunk::Tool { name, args });
    }
    let usage = if usage == Usage::default() {
        None
    } else {
        Some(usage)
    };
    emit(Chunk::Done {
        first_ms,
        total_ms: start.elapsed().as_millis(),
        stop,
        usage,
        provider,
    });
}

/// Fournisseur et modèle servis, tels qu'annoncés dans un morceau du flux (OpenRouter :
/// `provider` = hébergeur amont, `model` = identifiant réel). `None` s'ils sont absents.
fn stream_provider(v: &Value) -> Option<String> {
    let prov = v["provider"].as_str().filter(|x| !x.is_empty());
    let model = v["model"]
        .as_str()
        .or_else(|| v["message"]["model"].as_str())
        .filter(|x| !x.is_empty());
    match (prov, model) {
        (Some(p), Some(m)) => Some(format!("{p} / {m}")),
        (Some(p), None) => Some(p.to_string()),
        (None, Some(m)) => Some(m.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(kind: Kind) -> Provider {
        Provider {
            kind,
            base_url: "http://localhost:11434/v1/".into(),
            api_key: String::new(),
            model: "m".into(),
            effort: None,
            extra_body: None,
            max_tokens: 300,
            reasoning: Reasoning::Auto,
            learned: Default::default(),
        }
    }

    #[test]
    fn sentences() {
        let mut b = String::from("Ok. Je surveille le front nord avec 3.5 de masse. Et la");
        assert_eq!(
            take_sentence(&mut b, 10).as_deref(),
            Some("Ok. Je surveille le front nord avec 3.5 de masse.")
        );
        assert_eq!(b, " Et la");
        assert_eq!(take_sentence(&mut b, 10), None);
    }

    #[test]
    fn endpoints() {
        assert_eq!(
            provider(Kind::OpenAi).endpoint(),
            "http://localhost:11434/v1/chat/completions"
        );
        assert_eq!(
            provider(Kind::Anthropic).endpoint(),
            "http://localhost:11434/v1/messages"
        );
    }

    #[test]
    fn openai_events() {
        let p = provider(Kind::OpenAi);
        let v: Value = serde_json::from_str(
            r#"{"choices":[{"delta":{"content":"Salut"},"finish_reason":null}]}"#,
        )
        .unwrap();
        assert!(
            matches!(p.parse_event(&v), Event::Text { ref text, stop: None } if text == "Salut")
        );
        let v: Value =
            serde_json::from_str(r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#).unwrap();
        assert!(
            matches!(p.parse_event(&v), Event::Text { ref text, stop: Some(ref s) } if text.is_empty() && s == "stop")
        );
        let b = p.body("sys", "u", &Call::default());
        assert_eq!(b["messages"][0]["role"], "system");
        assert!(b.get("reasoning_effort").is_none());
    }

    #[test]
    fn fournisseur_du_flux() {
        let v: Value = serde_json::from_str(r#"{"provider":"Amazon Bedrock","model":"anthropic/claude-haiku-5.5"}"#).unwrap();
        assert_eq!(stream_provider(&v).as_deref(), Some("Amazon Bedrock / anthropic/claude-haiku-5.5"));
        assert_eq!(stream_provider(&serde_json::json!({"choices":[]})), None);
    }

    #[test]
    fn usage() {
        let p = provider(Kind::OpenAi);
        let mut u = Usage::default();
        let v: Value = serde_json::from_str(r#"{"choices":[],"usage":{"prompt_tokens":1500,"completion_tokens":80,"cost":0.00019}}"#).unwrap();
        p.read_usage(&v, &mut u);
        assert_eq!(
            u,
            Usage {
                input: 1500,
                output: 80,
                cost: Some(0.00019)
            }
        );
        assert_eq!(
            p.body("s", "u", &Call::default())["stream_options"]["include_usage"],
            true
        );
        let p = provider(Kind::Anthropic);
        let mut u = Usage::default();
        p.read_usage(&serde_json::from_str(r#"{"type":"message_start","message":{"usage":{"input_tokens":1200,"cache_read_input_tokens":300,"output_tokens":1}}}"#).unwrap(), &mut u);
        p.read_usage(&serde_json::from_str(r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":95}}"#).unwrap(), &mut u);
        assert_eq!(
            u,
            Usage {
                input: 1500,
                output: 95,
                cost: None
            }
        );
    }

    #[test]
    fn errors() {
        let body = r#"{"error":{"message":"Rate limit exceeded: free-models-per-day. Add 10 credits","code":429}}"#;
        assert!(is_daily_limit(body));
        assert_eq!(
            short_error(body),
            "Rate limit exceeded: free-models-per-day. Add 10 credits"
        );
        assert!(!is_daily_limit(
            r#"{"error":{"message":"Rate limit exceeded, retry shortly"}}"#
        ));
        assert_eq!(short_error("oops"), "oops");
    }

    #[test]
    fn extra_body_merged() {
        let mut p = provider(Kind::OpenAi);
        p.extra_body = Some(
            serde_json::from_str(r#"{"reasoning":{"enabled":false},"max_tokens":300}"#).unwrap(),
        );
        let b = p.body("sys", "u", &Call::default());
        assert_eq!(b["reasoning"]["enabled"], false);
        assert_eq!(b["max_tokens"], 300);
        assert_eq!(b["model"], "m");
    }

    #[test]
    fn tools_and_thinking() {
        let tool = json!({ "name": "don", "description": "d", "parameters": { "type": "object" } });
        let call = Call {
            tools: vec![tool],
            think: true,
        };
        let mut p = provider(Kind::OpenAi);
        p.extra_body = Some(json!({ "reasoning": { "enabled": false } }));
        let b = p.body("s", "u", &call);
        assert_eq!(b["tools"][0]["function"]["name"], "don");
        assert_eq!(b["reasoning"]["effort"], "minimal");
        assert_eq!(
            p.body("s", "u", &Call::default())["reasoning"]["enabled"],
            false
        );
        let v = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"don","arguments":"{\"ress"}}]}}]});
        assert!(
            matches!(p.parse_event(&v), Event::Tool { index: 0, name: Some(ref n), ref args } if n == "don" && args == "{\"ress")
        );
        let p = provider(Kind::Anthropic);
        let b = p.body("s", "u", &call);
        assert_eq!(b["tools"][0]["input_schema"]["type"], "object");
        assert_eq!(b["thinking"]["type"], "adaptive");
        assert_eq!(
            p.body("s", "u", &Call::default())["thinking"]["type"],
            "disabled"
        );
        let v = json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{}"}});
        assert!(
            matches!(p.parse_event(&v), Event::Tool { index: 1, name: None, ref args } if args == "{}")
        );
    }

    #[test]
    fn anthropic_events() {
        let p = provider(Kind::Anthropic);
        let v: Value = serde_json::from_str(
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hi"}}"#,
        )
        .unwrap();
        assert!(matches!(p.parse_event(&v), Event::Text { ref text, .. } if text == "Hi"));
        let b = p.body("sys", "u", &Call::default());
        assert_eq!(b["system"], "sys");
    }

    #[test]
    fn reasoning_modes() {
        let mut p = provider(Kind::OpenAi);
        let call = Call::default();
        p.extra_body = Some(json!({ "reasoning": { "enabled": false } }));
        // auto : réglage général intact
        assert_eq!(p.body("s", "u", &call)["reasoning"]["enabled"], false);
        p.reasoning = Reasoning::Required;
        let b = p.body("s", "u", &call);
        assert_eq!(b["reasoning"]["effort"], "minimal");
        assert!(b["reasoning"].get("enabled").is_none());
        assert!(b["max_tokens"].as_u64().unwrap() >= THINK_MAX_TOKENS as u64);
        p.reasoning = Reasoning::Effort("low".into());
        assert_eq!(p.body("s", "u", &call)["reasoning"]["effort"], "low");
        p.reasoning = Reasoning::Off;
        assert_eq!(p.body("s", "u", &call)["reasoning"]["enabled"], false);
        // appris en jeu : l'emporte
        p.reasoning = Reasoning::Auto;
        *p.learned.lock().unwrap() = Some(Reasoning::Required);
        assert_eq!(p.body("s", "u", &call)["reasoning"]["effort"], "minimal");
        assert_eq!(Reasoning::parse("Required"), Some(Reasoning::Required));
        assert_eq!(Reasoning::parse("zz"), None);
        assert!(is_reasoning_mandatory(
            "Reasoning is mandatory for this endpoint and cannot be disabled."
        ));
        assert!(!is_reasoning_mandatory("Bad request: max_tokens"));
    }
}
