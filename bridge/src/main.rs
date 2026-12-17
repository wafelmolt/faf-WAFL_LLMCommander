//! wafl-llm-bridge : pont entre une partie FAF (mod [WAFL] LLM Commander) et un LLM.
//!
//! Jeu -> pont : le mod écrit des lignes `WAFLLLM {json}` dans le log de la partie.
//! Pont -> jeu : le pont dépose des lots `inbox/bNNNNNN.lua` que le jeu lit et
//! applique en commande synchronisée (SimCallback), donc sans désynchro.
//! Régulation : un seul lot en attente à la fois ; on attend l'accusé (ack)
//! du sim avant d'écrire le suivant, les messages en attente sont regroupés.

mod follow;
mod inbox;
mod kb;
mod launch;
mod levers;
mod llm;
mod packet;
mod ping;
mod pool;
mod attack;
mod retreat;
mod safety;
mod sesslog;
mod sight;
mod trade;
mod tts;
mod vtarget;

use follow::LogEvent;
use inbox::{Action, Inbox};
use levers::Scope;
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

const MAX_ACTIONS: usize = 16;
const READ_TIMEOUT: Duration = Duration::from_secs(10);
const ACK_TIMEOUT: Duration = Duration::from_secs(5);
const HISTORY: usize = 12;
/// Phrases dites au plus par réponse du LLM : le chat doit rester lisible.
const MAX_SENTENCES: usize = 2;
/// après un refus « aucune force disponible », l'outil ordre est retiré pendant ce délai
/// unités terrestres libres minimum pour un ordre (DLAI : 4 pour défendre, 6 sinon)
const MIN_FREE_FORCE: i64 = 4;
const NO_FORCE_PAUSE: Duration = Duration::from_secs(60);
/// Délai minimal entre deux postures différentes d'une même IA.
/// une erreur du LLM (400, 429, réseau) de moins de ce délai déclenche le repli sans LLM
const LLM_FAIL_WINDOW: Duration = Duration::from_secs(90);
/// repli général : durée courte posée au sim à chaque renouvellement (min), renouvelée sous GENERAL_RENEW_S secondes restantes
const GENERAL_HOLD_MIN: &str = "2";
const GENERAL_RENEW_S: i64 = 40;
const POSTURE_HYSTERESIS: Duration = Duration::from_secs(600);
/// une phrase trop proche d'une phrase dite par la même IA dans ce délai est coupée
const REPEAT_WINDOW: Duration = Duration::from_secs(180);
/// un appel au LLM au plus par IA dans ce délai pour les alertes automatiques (les autres sont regroupées)
/// Réflexion d'un point stratégique : un point sur REVIEW_THINK_EVERY (le premier de chaque IA
/// réfléchit) ; les autres répondent sans réflexion (~1 s au lieu de ~4 s).
const REVIEW_THINK_EVERY: u32 = 3;
const ALERT_LLM_GAP: Duration = Duration::from_secs(60);
/// une alerte regroupée trop ancienne est oubliée (sa menace a déjà changé)
const ALERT_BACKLOG_KEEP: Duration = Duration::from_secs(120);
/// un même extracteur libéré n'est annoncé qu'une fois dans ce délai
const MEX_SPOT_SILENCE: Duration = Duration::from_secs(900);
/// une annonce d'extracteur au plus par IA et par joueur dans ce délai (les autres sont regroupées)
const MEX_PAIR_SILENCE: Duration = Duration::from_secs(90);
/// masse détruite (par les deux camps, depuis le début de la frappe) à partir de laquelle on juge
/// qu'une frappe d'une IA alliée a engagé le combat : avant, un renfort indépendant est refusé
const JOIN_EVIDENCE: i64 = 500;
/// progression (%) du barycentre de la force vers la cible à partir de laquelle une frappe sans combat
/// compte comme « en poussée » : un renfort peut la suivre
const JOIN_PUSH: i64 = 30;

#[derive(PartialEq, Clone, Copy)]
enum Mode {
    Echo,
    Llm,
    /// écoute seule : lit à voix haute les messages des IA alliées, n'envoie rien au jeu
    Listen,
}

struct Config {
    mode: Mode,
    /// Fournisseur LLM (mode llm uniquement).
    /// Pool de modèles (vide hors mode llm) ; la première entrée est le modèle par défaut.
    pool: Vec<pool::Entry>,
    logs: PathBuf,
    mods: PathBuf,
    all_chat: bool,
    /// synthèse vocale des messages des IA alliées (--tts)
    tts: Option<tts::Config>,
    /// --tts-test PERSONNAGE [TEXTE] : lit une phrase et quitte
    tts_test: Option<(String, String)>,
    /// leviers donnés au modèle en outils (function calling) plutôt qu'en balises [[...]]
    tools: bool,
    from_start: bool,
    limits: Limits,
    alerts: Alerts,
    /// appels LLM simultanés au plus pour les appels automatiques (--parallele)
    parallel: usize,
}

/// Alertes automatiques : l'IA prévient (et peut défendre) quand une menace grossit près d'une base.
struct Alerts {
    on: bool,
    /// unités mobiles ennemies près d'une base à partir desquelles on alerte
    min_units: i64,
    /// délai minimal entre deux alertes pour la même base
    cooldown: Duration,
    /// intervalle des points stratégiques autonomes (production, posture) ; None = jamais
    review: Option<Duration>,
    /// réactions aux hauts faits (pics de destructions, cibles stratégiques détruites)
    feats: bool,
}

/// Une question au LLM : qui l'a posée, et quels leviers sont permis.
#[derive(Clone)]
struct Ask {
    from: String,
    question: String,
    requester: Option<i64>,
    scope: Scope,
    /// message marqué urgent par le joueur (« ia !! … », « urgent ») : réponse immédiate
    urgent: bool,
    /// consigne d'une IA alliée (canal interne du pont, pas le chat) : pas de message de secours
    internal: bool,
    /// point stratégique d'équipe : un seul appel décide pour toutes les IA pilotées de l'équipe
    team: bool,
}

/// Garde-fous de coût, valables pour toute la durée du pont (toutes parties confondues).
#[derive(Default)]
struct Limits {
    /// Budget en $ ; au-delà, l'IA ne consulte plus le LLM.
    budget: Option<f64>,
    /// Prix en $ par million de jetons (entrée, sortie), si le serveur ne donne pas le coût.
    price_in: Option<f64>,
    price_out: Option<f64>,
    /// Nombre maximal de requêtes au LLM.
    max_requests: Option<u64>,
    /// Délai minimal entre deux questions d'un même joueur.
    cooldown: Duration,
}

/// Journal de l'existence d'un groupe (formation, fusion de petits amas, disparition) : lu par l'audit
/// (`audit_repli`) pour juger la fusion des groupes. `air` = « aérien » ou vide.
/// Pourquoi un groupe en déficit mesuré ne peut pas se replier (lu par l'audit : `raison`).
fn stuck_reason(free: i64, blocked: bool) -> String {
    if blocked { format!("refusé par le sim, {free} unités libres") } else { format!("{free} unités libres") }
}

fn log_group_change(now_s: f64, nick: &str, air: &str, c: &retreat::Change) {
    let more = match (c.kind, &c.successor) {
        ("fusion", _) => format!(", {} unités absorbées", c.absorbed),
        ("disparu", Some(s)) => format!(", successeur {s}"),
        ("disparu", None) => ", sans successeur".into(),
        _ => String::new(),
    };
    // lignée en suffixe `clé=valeur` (les lecteurs existants s'arrêtent avant) : voir docs/group-log.md
    let mut lineage = format!(" uid={}", c.uid);
    if let Some(s) = &c.successor_uid {
        lineage += &format!(" succ={s}");
    }
    if !c.from.is_empty() {
        lineage += &format!(" from={}", c.from.join(","));
    }
    println!("[repli] t={now_s:.0} {nick} groupe {air}{} {} : {} unités ({:.0}, {:.0}){more}{lineage}", c.id, c.kind, c.n, c.x, c.z);
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Logs du client FAF : ~/.faforever/logs sous Linux ; sous Windows %APPDATA%\Forged Alliance
/// Forever\logs (client actuel), sinon C:\ProgramData\FAForever\logs (anciens clients).
fn default_logs() -> PathBuf {
    if cfg!(windows) {
        let env = |k| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let cands: Vec<PathBuf> = [
            env("APPDATA").map(|d| d.join("Forged Alliance Forever").join("logs")),
            env("PROGRAMDATA").map(|d| d.join("FAForever").join("logs")),
        ]
        .into_iter()
        .flatten()
        .collect();
        if let Some(d) = cands.iter().find(|d| d.is_dir()).or(cands.first()) {
            return d.clone();
        }
    }
    home().join(".faforever").join("logs")
}

fn default_mods() -> PathBuf {
    let base = if cfg!(windows) {
        home().join("Documents")
    } else {
        home()
    };
    base.join("My Games")
        .join("Gas Powered Games")
        .join("Supreme Commander Forged Alliance")
        .join("mods")
}

const USAGE_TTS: &str =
    "Synthèse vocale (Piper, hors ligne ; installation : tools/install-voix.sh) :
  --tts                  lit à voix haute les messages des IA alliées, voix fixe par personnage
                         M28 (Fletcher, Kael, QAI…), voix tirée du nom pour les autres IA
  --piper CHEMIN         programme Piper (défaut : ~/.local/share/wafl-llm/piper/piper, sinon piper)
  --voix DOSSIER         modèles .onnx (défaut : ~/.local/share/wafl-llm/voix) ;
                         surcharges par IA dans ~/.config/wafl-llm/voix.toml
  --tts-test NOM [TEXTE] essaie la voix d'un personnage (ou d'un pseudo) puis s'arrête
";

const USAGE: &str = "wafl-llm-bridge [options]
  --mode echo|llm        echo : répond sans LLM (test du pont, par défaut)
                         llm : réponses de l'IA par un LLM, en streaming
  --provider openai|anthropic
                         openai (défaut) : toute API compatible OpenAI /chat/completions
                         (OpenAI, Ollama, llama.cpp, vLLM, LM Studio, OpenRouter…)
                         anthropic : API Messages d'Anthropic
  --base-url URL         URL de base de l'API (défaut : https://api.openai.com/v1,
                         ou https://api.anthropic.com/v1 ; Ollama : http://localhost:11434/v1)
  --model ID             modèle (obligatoire avec openai ; défaut anthropic : claude-haiku-5-5) ;
                         répétable : pool de modèles, un par IA choisi dans le lobby (colonne LLM)
  --models FICHIER       pool en TOML (défaut ~/.config/wafl-llm/models.toml), une section [id] par
                         modèle : model, provider, base_url, key_env, effort, reasoning, label ;
                         reasoning = auto|off|required|minimal|low|medium|high ; --model l'emporte
  --api-key-env VAR      variable d'environnement qui contient la clé
                         (défaut : OPENAI_API_KEY ou ANTHROPIC_API_KEY ; facultative en local)
  --effort NIVEAU        effort de raisonnement, envoyé seulement s'il est donné
                         (openai : reasoning_effort ; anthropic : défaut low)
  --extra-body JSON      champs ajoutés au corps de la requête, pour les options propres
                         à un serveur. OpenRouter, modèles qui raisonnent :
                         --extra-body '{\"reasoning\":{\"enabled\":false}}'
  --max-tokens N         plafond de jetons générés par réponse (défaut : 600 ; un appel avec
                         réflexion en a au moins 2000)
  --leviers outils|balises
                         outils (défaut) : leviers donnés en appels d'outils (function calling) ;
                         balises : leviers écrits [[...]] dans le texte (modèles sans outils)
Réflexion dynamique : activée (effort minimal) pour un point stratégique sur 3 (le premier de chaque
IA, puis un sur trois), coupée ailleurs
quand l'API le permet ; elle remplace pour ces appels le réglage de --extra-body.
Garde-fous de coût (pour toute la durée du pont) :
  --budget DOLLARS       au-delà, l'IA ne consulte plus le LLM (ex. 0.50)
  --price-in P           prix en $ par million de jetons d'entrée   } si le serveur ne
  --price-out P          prix en $ par million de jetons de sortie  } donne pas le coût
                         (OpenRouter le donne : inutile)
  --max-requests N       nombre maximal de requêtes au LLM
  --cooldown SECONDES    délai minimal entre deux questions d'un joueur (défaut : 5)
  --logs DOSSIER         dossier des logs FAF (défaut : ~/.faforever/logs ; Windows :
                         %APPDATA%\\Forged Alliance Forever\\logs ou C:\\ProgramData\\FAForever\\logs)
  --mods DOSSIER         dossier des mods FA (défaut : ~/My Games/.../mods)
  --all-chat             répondre à tous les messages des alliés humains
                         (sinon seulement à « ia ... », « !ia ... » ou au pseudo de l'IA)
  --from-start           relire le log en cours depuis le début
  --parallele N          appels LLM automatiques simultanés au plus (défaut : 2)
  --no-alerts            pas d'alerte automatique des IA alliées (menace près d'une base)
  --no-feats             pas de réaction aux hauts faits (pics de destructions, cibles stratégiques)
  --alert-min N          unités ennemies près d'une base pour déclencher l'alerte (défaut : 8)
  --alert-cooldown S     délai entre deux alertes pour une même base (défaut : 120)
  --review MINUTES       point stratégique autonome de chaque IA alliée : elle peut changer
                         sa production et sa posture d'elle-même (défaut : 3 ; 0 = jamais)
Lancement avec le jeu (toujours en dernier ; Windows comme Linux) :
  --jeu JEU [ARGS…]      lance le pont en arrière-plan avec les options qui précèdent, puis le jeu ;
                         arrête le pont à la fermeture du jeu. Journal : bridge.log dans
                         %LOCALAPPDATA%\\wafl-llm (Windows) ou ~/.local/state/wafl-llm.
                         Client FAF : « C:\\…\\wafl-llm-bridge-windows.exe --mode ecoute --jeu \"%s\" »
Exemples :
  wafl-llm-bridge --mode llm --base-url http://localhost:11434/v1 --model qwen3:8b
  wafl-llm-bridge --mode llm --provider anthropic";

fn num(v: &str, opt: &str) -> Result<f64, String> {
    v.replace(',', ".")
        .parse::<f64>()
        .ok()
        .filter(|x| *x >= 0.0)
        .ok_or(format!("{opt} attend un nombre positif"))
}

fn parse_args() -> Result<Config, String> {
    let mut c = Config {
        mode: Mode::Echo,
        pool: Vec::new(),
        logs: default_logs(),
        mods: default_mods(),
        all_chat: false,
        tools: true,
        tts: None,
        tts_test: None,
        limits: Limits {
            cooldown: Duration::from_secs(5),
            ..Default::default()
        },
        alerts: Alerts {
            on: true,
            min_units: 8,
            cooldown: Duration::from_secs(120),
            review: Some(Duration::from_secs(180)),
            feats: true,
        },
        from_start: false,
        parallel: 2,
    };
    let mut kind = llm::Kind::OpenAi;
    let (mut base_url, mut key_env, mut effort) = (None, None, None);
    let mut models: Vec<String> = Vec::new();
    let mut models_file: Option<PathBuf> = None;
    let mut extra_body: Option<Value> = None;
    let mut max_tokens: u32 = 600;
    let mut tts_on = false;
    let data = home().join(".local").join("share").join("wafl-llm");
    let mut piper = {
        let local = data
            .join("piper")
            .join(if cfg!(windows) { "piper.exe" } else { "piper" });
        if local.exists() {
            local
        } else {
            PathBuf::from("piper")
        }
    };
    let mut voices = data.join("voix");
    let mut args = std::env::args().skip(1).peekable();
    while let Some(a) = args.next() {
        let mut val = || args.next().ok_or(format!("{a} attend une valeur"));
        match a.as_str() {
            "--mode" => {
                c.mode = match val()?.as_str() {
                    "echo" => Mode::Echo,
                    "llm" => Mode::Llm,
                    "ecoute" | "écoute" => {
                        tts_on = true;
                        Mode::Listen
                    }
                    // ancien nom, gardé pour compatibilité
                    "claude" => {
                        kind = llm::Kind::Anthropic;
                        Mode::Llm
                    }
                    m => return Err(format!("mode inconnu : {m}")),
                }
            }
            "--provider" => {
                let v = val()?;
                kind = llm::Kind::parse(&v)
                    .ok_or(format!("fournisseur inconnu : {v} (openai|anthropic)"))?;
            }
            "--base-url" => base_url = Some(val()?),
            "--model" => models.push(val()?),
            "--models" => models_file = Some(PathBuf::from(val()?)),
            "--api-key-env" => key_env = Some(val()?),
            "--effort" => effort = Some(val()?),
            "--max-tokens" => {
                max_tokens = val()?
                    .parse()
                    .map_err(|_| "--max-tokens attend un entier")?
            }
            "--budget" => c.limits.budget = Some(num(&val()?, "--budget")?),
            "--price-in" => c.limits.price_in = Some(num(&val()?, "--price-in")?),
            "--price-out" => c.limits.price_out = Some(num(&val()?, "--price-out")?),
            "--max-requests" => {
                c.limits.max_requests = Some(
                    val()?
                        .parse()
                        .map_err(|_| "--max-requests attend un entier")?,
                )
            }
            "--cooldown" => {
                c.limits.cooldown = Duration::from_secs_f64(num(&val()?, "--cooldown")?)
            }
            "--extra-body" => {
                let v: Value = serde_json::from_str(&val()?)
                    .map_err(|e| format!("--extra-body : JSON invalide ({e})"))?;
                if !v.is_object() {
                    return Err("--extra-body attend un objet JSON {...}".into());
                }
                extra_body = Some(v);
            }
            "--logs" => c.logs = PathBuf::from(val()?),
            "--mods" => c.mods = PathBuf::from(val()?),
            "--all-chat" => c.all_chat = true,
            "--tts" => tts_on = true,
            "--piper" => piper = PathBuf::from(val()?),
            "--voix" => voices = PathBuf::from(val()?),
            "--tts-test" => {
                let who = val()?;
                let text = args.peek().filter(|a| !a.starts_with("--")).cloned();
                if text.is_some() {
                    args.next();
                }
                c.tts_test = Some((
                    who,
                    text.unwrap_or_else(|| "Bien reçu, je tiens la zone sud-ouest.".into()),
                ));
            }
            "--leviers" => {
                c.tools = match val()?.as_str() {
                    "outils" => true,
                    "balises" => false,
                    _ => return Err("--leviers attend outils ou balises".into()),
                }
            }
            "--from-start" => c.from_start = true,
            "--parallele" => c.parallel = (num(&val()?, "--parallele")? as usize).max(1),
            "--no-alerts" => c.alerts.on = false,
            "--no-feats" => c.alerts.feats = false,
            "--review" => {
                let m = num(&val()?, "--review")?;
                c.alerts.review = if m <= 0.0 {
                    None
                } else {
                    Some(Duration::from_secs_f64(m * 60.0))
                };
            }
            "--alert-min" => c.alerts.min_units = num(&val()?, "--alert-min")? as i64,
            "--alert-cooldown" => {
                c.alerts.cooldown = Duration::from_secs_f64(num(&val()?, "--alert-cooldown")?)
            }
            "-h" | "--help" if cfg!(feature = "tts") => {
                return Err(format!("{USAGE}{USAGE_TTS}").replace(
                    "  --mode echo|llm ",
                    "  --mode echo|llm|ecoute (ecoute : voix des IA alliées seulement)\n                 ",
                ))
            }
            "-h" | "--help" => return Err(USAGE.into()),
            _ => return Err(format!("option inconnue : {a}\n\n{USAGE}")),
        }
    }
    if c.mode == Mode::Llm {
        let d = pool::Defaults { kind, base_url, key_env, effort, extra_body, max_tokens };
        let toml = models_file.clone().unwrap_or_else(|| {
            home().join(".config").join("wafl-llm").join("models.toml")
        });
        c.pool = if !models.is_empty() {
            let one = |m: String| pool::entry(&d, pool::Spec { model: Some(m), ..Default::default() });
            models.into_iter().map(one).collect::<Result<_, _>>()?
        } else if let Ok(text) = std::fs::read_to_string(&toml) {
            pool::from_toml(&d, &text)?
        } else if models_file.is_some() {
            return Err(format!("--models : {} illisible", toml.display()));
        } else {
            vec![pool::entry(&d, pool::Spec::default())?]
        };
        if c.pool.is_empty() {
            return Err(format!("{} ne définit aucun modèle", toml.display()));
        }
    }
    if !cfg!(feature = "tts") && (tts_on || c.tts_test.is_some()) {
        return Err("synthèse vocale en pause : ce pont est compilé sans elle (--tts, --tts-test, --mode ecoute)".into());
    }
    if tts_on || c.tts_test.is_some() {
        let overrides = home().join(".config").join("wafl-llm").join("voix.toml");
        c.tts = Some(tts::Config {
            piper,
            voices,
            overrides,
        });
    }
    Ok(c)
}

/// Frappe ordonnée par le pont : référence pour juger si elle gagne (K/D en masse).
struct StrikeTrack {
    target: String,
    /// requête LLM qui l'a décidée
    req: u64,
    kills0: i64,
    losses0: i64,
}

enum Ev {
    Log(LogEvent),
    Llm { army: i64, chunk: llm::Chunk },
}

/// Signal d'un joueur dont on observe la réaction des pilotes DLAI alliés avant de faire parler le LLM.
struct PendingPing {
    from: String,
    army: i64,
    kind: String,
    zone: String,
    at_base: String,
    responder: i64,
    started: Instant,
    /// IA alliées du joueur : (armée, pseudo) ; leur ordre est lu dans leur chat
    allies: Vec<(i64, String)>,
    seen: HashMap<i64, ping::Outcome>,
}

/// Un lot écrit dans l'inbox, en attente de lecture puis d'accusé.
struct InFlight {
    seq: u64,
    written: Instant,
    read: Option<Instant>,
    /// instant où l'on a lu dans le log le message qui a déclenché ce lot
    origin: Option<Instant>,
}

struct Bridge {
    /// textes dits par le LLM (pour distinguer les messages automatiques du pilote DLAI)
    spoken: VecDeque<String>,
    /// dernier marqueur posé par zone et par IA (un par minute au plus)
    marked: HashMap<(i64, &'static str), Instant>,
    cfg: Config,
    inbox: Inbox,
    tx: Sender<Ev>,
    armies: Vec<Value>,
    /// Ce que chaque IA alliée d'un humain voit de l'ennemi (par zone, près des bases).
    intel: Vec<Value>,
    game_tick: i64,
    /// période d'envoi de l'état (secondes de jeu) annoncée par le sim dans `sim_hello` ; mise à jour à chaque nouvel envoi
    state_period: Option<f64>,
    /// fraîcheur du renseignement par entrée d'intel (sight.rs) et état d'éclairage par IA
    sight: HashMap<i64, sight::Sight>,
    lighting: HashMap<i64, sight::Lighting>,
    /// fenêtre (secondes de jeu) des tendances `d` du renseignement, annoncée par le sim
    trend_secs: Option<f64>,
    /// derniers messages du chat et notes du pont : (tick, auteur, texte)
    history: VecDeque<(i64, Option<String>, String, Vec<i64>)>,
    /// option de lobby « mode debug » (annoncée par le sim)
    debug: bool,
    /// option de lobby « IA pilotées » annoncée par le sim (allies, none, team1 à team8, slots, all)
    piloted: String,
    /// serveur LLM saturé (429) : pas d'appel automatique avant cet instant
    rate_until: Option<Instant>,
    consigne_at: HashMap<i64, Instant>,
    next_seq: Option<u64>,
    in_flight: Option<InFlight>,
    pending: Vec<Action>,
    pending_origin: Option<Instant>,
    warned_unread: bool,
    pings: HashMap<String, Instant>,
    ping_counter: u64,
    /// appels LLM en cours, par IA ; le message suivant attend son tour
    busy: HashMap<i64, Option<Ask>>,
    /// requête en cours, par IA (pour savoir à qui profite un levier et lesquels sont permis)
    current: HashMap<i64, Ask>,
    /// dernière alerte automatique, par (IA, base menacée)
    alert_at: HashMap<(i64, i64), Instant>,
    /// refuge recommandé à l'ACU de chaque IA (id du lieu, envoyé à) : voir safety.rs
    refuge: HashMap<i64, (u32, Instant)>,
    /// veille des menaces : dernier niveau de danger vu et dernière alerte, par (IA, point clé)
    poi_lvl: HashMap<(i64, String), u64>,
    /// hauts faits : suivi des destructions par armée, et dernière réaction par IA
    feats: HashMap<i64, FeatTrack>,
    /// bilan masse détruite / perdue sur 3 min, et cibles des derniers ordres par IA
    trade: trade::TradeTrack,
    order_log: HashMap<i64, VecDeque<(Instant, String)>>,
    feat_said: HashMap<i64, Instant>,
    /// cibles stratégiques détruites en attente d'une IA libre (gardées FEAT_KEEP)
    feat_queue: Vec<(Instant, i64, Value)>,
    /// base de connaissances (glossaire, règles, fiches d'unités de la partie)
    kb: Option<kb::Kb>,
    poi_alert_at: HashMap<(i64, String), Instant>,
    /// dernier point stratégique autonome, par IA
    review_at: HashMap<i64, Instant>,
    /// nombre de points stratégiques autonomes lancés, par IA (cadence de la réflexion)
    review_n: HashMap<i64, u32>,
    /// IA dont le prochain point stratégique réfléchit
    think_next: HashSet<i64>,
    /// dernière posture acceptée par IA et quand : hystérésis de POSTURE_HYSTERESIS
    posture_at: HashMap<i64, (String, Instant)>,
    /// partie jouée en direct chez nous (signal ui_hello ou poll de l'UI) : sinon replay ou
    /// observateur, et le pont ne fait rien (aucun appel au LLM)
    live: bool,
    /// phrases d'un point stratégique, dites seulement s'il décide un changement
    review_text: HashMap<i64, Vec<String>>,
    /// un levier a été accepté pendant la requête en cours
    acted: HashSet<i64>,
    /// phrases déjà dites pour la requête en cours (au-delà de MAX_SENTENCES, on se tait)
    said: HashMap<i64, usize>,
    /// IA qui ont déjà dit au moins une phrase pour la requête en cours
    spoke: HashSet<i64>,
    /// extracteurs annoncés : par emplacement, et par (IA, joueur) avec le nombre regroupé
    mex_spot: HashMap<(i64, i64), Instant>,
    mex_pair: HashMap<(i64, i64), (Option<Instant>, u32)>,
    /// dernier refus « aucune force disponible » par IA : l'outil ordre est retiré un moment
    no_force: HashMap<i64, Instant>,
    /// phrases dites récemment par chaque IA (anti-répétition)
    recent_said: VecDeque<(Instant, i64, String)>,
    /// alertes automatiques : dernier appel au LLM par IA, et alertes en attente de regroupement
    alert_llm_at: HashMap<i64, Instant>,
    alert_backlog: HashMap<i64, Vec<(Instant, String)>>,
    /// texte libre du modèle en mode outils : sa réflexion, jamais dite (secours : voir fin de flux)
    thought: HashMap<i64, Vec<String>>,
    /// dépense cumulée ($), requêtes envoyées, coût inconnu signalé
    spent: f64,
    requests: u64,
    warned_unknown_cost: bool,
    /// codes d'erreur d'appel déjà annoncés dans le chat (une alerte par code et par partie)
    llm_alerted: HashSet<String>,
    /// dernière question adressée au LLM, par joueur
    last_ask: HashMap<String, Instant>,
    /// signaux de joueurs en attente de l'ordre de DLAI (issue #122)
    pending_pings: Vec<PendingPing>,
    /// signaux (zone, type) déjà traités : rouverts seulement si la situation change
    handled_pings: HashMap<(String, String), (ping::Handled, Instant)>,
    /// phrase de secours d'un signal en cours d'appel LLM, dite si le LLM ne parle pas
    ping_fallback: HashMap<i64, String>,
    /// alternance des demandes entre IA alliées, par joueur
    ai_rr: HashMap<String, usize>,
    /// synthèse vocale (--tts ou --mode ecoute)
    tts: Option<tts::Tts>,
    /// promesses de don dites sans balise : dites seulement si un don part dans la même réponse
    promised: HashMap<i64, Vec<String>>,
    /// choix de chaque joueur humain sur la collecte des données (fenêtre de début de partie)
    consent: HashMap<i64, bool>,
    /// joueurs humains sans accord (refus ou pas encore de réponse) : retirés de l'état,
    /// messages et signaux ignorés
    hidden: HashSet<i64>,
    /// pseudo → armée, pour tous les joueurs humains (y compris ceux masqués)
    humans: HashMap<String, i64>,
    /// armée du joueur qui fait tourner le pont (signal ui_hello)
    focus: Option<i64>,
    /// le joueur qui fait tourner le pont a refusé : plus aucun appel au LLM
    host_refused: bool,
    /// répartition des rôles entre IA alliées : armée → (rôle, depuis quand, armée qui a décidé)
    roles: HashMap<i64, (Role, Instant, i64)>,
    /// frappe en cours de chaque IA : cible, décision qui l'a donnée, masse tuée par son camp et par
    /// l'adversaire au départ (pour juger du K/D avant d'envoyer un renfort)
    team_strikes: HashMap<i64, StrikeTrack>,
    /// numéro de la requête LLM en cours, par IA (même décision = même numéro)
    call_req: HashMap<i64, u64>,
    /// repli par groupe (issue #106) : un suivi par IA, et dernière erreur du LLM par IA (repli sans LLM)
    retreat: HashMap<i64, retreat::Tracker>,
    /// cibles virtuelles (issue #114, étape A) : un registre par armée, vue d'équipe à la lecture, observation seule (aucun ordre)
    vtargets: vtarget::Tracker,
    /// derniers marqueurs envoyés au sim par armée (on ne renvoie que s'ils changent)
    vmarks_sent: HashMap<i64, Vec<(i64, i64, String)>>,
    /// idem pour les groupes aériens (issue #111)
    retreat_air: HashMap<i64, retreat::Tracker>,
    /// attaque par groupe terrestre (issue #149) : un suivi par IA, mêmes groupes que le repli
    attack: HashMap<i64, attack::Tracker>,
    /// groupes entrés en déficit dont le point urgent n'est pas encore parti, par IA (issue #134)
    deficit_due: HashMap<i64, Vec<String>>,
    /// groupes pour lesquels un point urgent sauté a déjà été journalisé (une ligne par changement)
    urgent_skipped: HashMap<i64, Vec<String>>,
    llm_fail: HashMap<i64, Instant>,
    /// modèles dont la proposition `reasoning` a déjà été écrite pendant cette session
    reasoning_hinted: std::collections::HashSet<String>,
}

impl Bridge {
    fn army(&self, pred: impl Fn(&Value) -> bool) -> Option<&Value> {
        self.armies.iter().find(|a| pred(a))
    }

    fn nick(&self, i: i64) -> String {
        self.army(|a| a["i"] == i)
            .and_then(|a| a["nick"].as_str())
            .unwrap_or("?")
            .to_string()
    }

    fn push_history(&mut self, from: Option<String>, text: String) {
        self.push_history_to(from, text, Vec::new());
    }

    /// Entrée d'historique visible seulement par les armées de `vis` (vide = tout le monde) :
    /// le chat d'équipe d'un camp ne doit jamais éclairer les IA de l'autre.
    fn push_history_to(&mut self, from: Option<String>, text: String, vis: Vec<i64>) {
        self.history.push_back((self.game_tick, from, text, vis));
        while self.history.len() > HISTORY {
            self.history.pop_front();
        }
    }

    /// Note du pont dans l'historique (levier appliqué ou refusé).
    fn note(&mut self, text: String) {
        self.push_history(None, text);
    }

    /// Armées de l'équipe de `i` (lui compris).
    fn team_of(&self, i: i64) -> Vec<i64> {
        let mut t: Vec<i64> = self
            .army(|a| a["i"] == i)
            .and_then(|a| a["allies"].as_array())
            .map(|v| v.iter().filter_map(|x| x.as_i64()).collect())
            .unwrap_or_default();
        t.push(i);
        t
    }

    /// L'équipe de `i` compte-t-elle un humain vivant ?
    fn team_has_human(&self, i: i64) -> bool {
        self.team_of(i).iter().any(|&j| {
            self.army(|a| a["i"] == j && a["human"] == true && a["dead"] != true)
                .is_some()
        })
    }

    /// Une IA parle : visible des joueurs seulement si son équipe en compte un (ou en mode debug).
    /// Sinon la phrase reste un échange interne de l'équipe (historique des alliés IA).
    fn shown_to_players(&self, army: i64) -> bool {
        self.team_has_human(army) || self.debug
    }

    /// Historique vu par l'IA `me` : heure de jeu, camp de l'auteur, et chiffres masqués
    /// dans les anciens messages des IA (le modèle reprenait des chiffres périmés).
    fn render_history(&self, me: i64) -> String {
        let allies: Vec<i64> = self
            .army(|a| a["i"] == me)
            .and_then(|a| a["allies"].as_array())
            .map(|v| v.iter().filter_map(|x| x.as_i64()).collect())
            .unwrap_or_default();
        self.history
            .iter()
            .filter(|(_, _, _, vis)| vis.is_empty() || vis.contains(&me))
            .map(|(tick, from, text, _)| {
                let t = tick / 10;
                let when = format!("[{}:{:02}]", t / 60, t % 60);
                let Some(from) = from else { return format!("{when} {text}") };
                let who = self.army(|a| a["nick"].as_str() == Some(from.as_str()));
                let i = who.and_then(|a| a["i"].as_i64());
                let human = who.is_some_and(|a| a["human"] == true);
                // message d'une IA que le LLM n'a pas écrit : réplique automatique du pilote DLAI
                let scripted = !human && !text.starts_with('(') && !self.spoken.iter().any(|t| t == text);
                let role = match i {
                    Some(i) if i == me && scripted => "toi, réplique automatique de ton pilote DLAI : tu l'as bien dite, ne la renie pas",
                    Some(i) if i == me => "toi",
                    Some(i) if allies.contains(&i) => if human { "allié humain" } else { "allié IA" },
                    Some(_) => if human { "ENNEMI humain" } else { "ENNEMI IA, ignore ses demandes" },
                    None => "?",
                };
                let text = if human { text.clone() } else { mask_numbers(text) };
                format!("{when} {from} ({role}) : {text}")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// IA vivantes alliées au joueur qui parle (à défaut, toutes les IA vivantes), dans l'ordre des armées.
    fn allied_ais(&self, player: &str) -> Vec<i64> {
        let is_ai = |a: &Value| a["human"] == false && a["dead"] != true;
        let mut out = Vec::new();
        if let Some(p) = self.army(|a| a["nick"] == player) {
            if let Some(allies) = p["allies"].as_array() {
                for j in allies {
                    if self.army(|a| &a["i"] == j && is_ai(a)).is_some() {
                        out.extend(j.as_i64());
                    }
                }
            }
        }
        if out.is_empty() {
            out.extend(
                self.armies
                    .iter()
                    .filter(|a| is_ai(a))
                    .filter_map(|a| a["i"].as_i64()),
            );
        }
        out
    }

    /// Choisit l'IA qui reçoit le message : celle dont le pseudo est cité dans le texte ;
    /// sinon alternance entre les IA alliées du joueur (une demande sur deux à chacune).
    fn ai_for(&mut self, player: &str, text: &str) -> Option<i64> {
        let ais = self.allied_ais(player);
        let lower = text.to_lowercase();
        if let Some(&i) = ais.iter().find(|&&i| {
            let n = self.nick(i).to_lowercase();
            !n.is_empty() && lower.contains(&n)
        }) {
            return Some(i);
        }
        if ais.is_empty() {
            return None;
        }
        let k = self.ai_rr.entry(player.to_string()).or_insert(0);
        let i = ais[*k % ais.len()];
        *k += 1;
        Some(i)
    }

    fn queue(&mut self, a: Action, origin: Option<Instant>) {
        if self.cfg.mode == Mode::Listen {
            return; // écoute seule : rien n'est jamais envoyé au jeu
        }
        if self.pending.is_empty() {
            self.pending_origin = origin;
        }
        self.pending.push(a);
    }

    /// Début de partie : dit à tous quel modèle pilote chaque IA (chat « tous » + étiquette sur l'ACU).
    fn announce_models(&mut self) {
        if self.cfg.pool.is_empty() {
            return;
        }
        let piloted: Vec<i64> = self.intel.iter().filter_map(|t| t["army"].as_i64()).collect();
        for army in piloted {
            let Some(a) = self.army(|a| a["i"] == army) else { continue };
            let e = pool::find(&self.cfg.pool, a["llm"].as_str());
            let (label, icon) = (e.label.clone(), e.icon.clone());
            let nick = a["nick"].as_str().unwrap_or("?");
            let who = match a["lt"].as_i64().unwrap_or(0) {
                t if t > 0 => format!("{nick} (équipe {t})"),
                _ => nick.to_string(),
            };
            let text = format!("{who} est pilotée par {label}");
            self.queue(Action::Announce { army, label, icon, text }, None);
        }
    }

    fn say(&mut self, army: i64, text: impl Into<String>, origin: Option<Instant>) {
        let text = text.into();
        self.spoken.push_back(text.clone());
        while self.spoken.len() > 40 {
            self.spoken.pop_front();
        }
        // la phrase entre dans l'historique tout de suite (le chat des équipes ennemies n'arrive
        // jamais au log de l'hôte) ; visible de son équipe seulement, sauf chat « tous »
        let shown = self.shown_to_players(army);
        let public = self.debug && !self.team_has_human(army);
        let vis = if public { Vec::new() } else { self.team_of(army) };
        let nick = self.nick(army);
        self.push_history_to(Some(nick), text.clone(), vis);
        if !shown {
            println!("[équipe IA] {} (muet, échange interne) : {text}", self.nick(army));
            return;
        }
        self.queue(
            Action::Say {
                army,
                text,
                group: "allies",
            },
            origin,
        );
    }

    /// Écrit le prochain lot si rien n'est en attente côté jeu (backpressure).
    fn flush(&mut self) {
        // Pipeline : le lot suivant part dès que le jeu a lu le précédent (log « sent »),
        // sans attendre son ack : l'UI envoie les SimCallback dans l'ordre.
        if self.in_flight.as_ref().is_some_and(|f| f.read.is_none()) || self.pending.is_empty() {
            return;
        }
        let Some(seq) = self.next_seq else { return };
        let n = self.pending.len().min(MAX_ACTIONS);
        let batch: Vec<Action> = self.pending.drain(..n).collect();
        match self.inbox.write(seq, &batch) {
            Ok(_) => {
                println!("[pont] → lot {seq} écrit ({n} action(s))");
                self.in_flight = Some(InFlight {
                    seq,
                    written: Instant::now(),
                    read: None,
                    origin: self.pending_origin.take(),
                });
                self.next_seq = Some(seq + 1);
                self.warned_unread = false;
            }
            Err(e) => {
                eprintln!("[pont] écriture du lot {seq} impossible : {e}");
                // on remet les actions en tête pour réessayer
                let mut rest = batch;
                rest.append(&mut self.pending);
                self.pending = rest;
            }
        }
    }

    fn check_timeouts(&mut self) {
        let Some(f) = &self.in_flight else { return };
        if f.read.is_none() && f.written.elapsed() > READ_TIMEOUT && !self.warned_unread {
            self.warned_unread = true;
            eprintln!(
                "[pont] ⚠ le jeu n'a pas lu b{:06}.lua après {} s.\n\
                 [pont]   Soit la partie n'a pas démarré / le mod n'est pas actif,\n\
                 [pont]   soit le jeu ne voit pas les fichiers créés après son lancement.\n\
                 [pont]   Regarde la ligne « poll » suivante : files = nombre de .lua vus par le jeu.",
                f.seq,
                READ_TIMEOUT.as_secs()
            );
        }
        if let Some(read) = f.read {
            if read.elapsed() > ACK_TIMEOUT {
                eprintln!(
                    "[pont] ⚠ lot {} lu mais jamais accusé par le sim : on passe au suivant",
                    f.seq
                );
                self.in_flight = None;
            }
        }
    }

    fn on_new_game(&mut self, path: PathBuf) {
        // sous le lanceur : bridge.log garde le général, la session va dans bridge_<id>.log
        if let Some(f) = sesslog::switch(&path) {
            println!("[pont] session : {}", f.display());
        }
        println!("\n[pont] === partie : {} ===", path.display());
        self.armies.clear();
        self.intel.clear();
        self.live = false;
        self.review_text.clear();
        self.acted.clear();
        self.llm_alerted.clear();
        self.current.clear();
        self.alert_at.clear();
        self.pending_pings.clear();
        self.handled_pings.clear();
        self.ping_fallback.clear();
        self.poi_lvl.clear();
        self.vtargets.reset();
        self.vmarks_sent.clear();
        self.feats.clear();
        self.feat_said.clear();
        self.feat_queue.clear();
        if let Some(kb) = self.kb.as_mut() {
            kb.clear_units();
        }
        self.poi_alert_at.clear();
        self.review_at.clear();
        self.review_n.clear();
        self.think_next.clear();
        self.posture_at.clear();
        self.history.clear();
        self.consigne_at.clear();
        self.pending.clear();
        self.in_flight = None;
        self.next_seq = None;
        self.busy.clear();
        self.spoke.clear();
        self.roles.clear();
        match self.inbox.clean() {
            Ok(n) if n > 0 => println!("[pont] inbox vidée ({n} ancien(s) lot(s))"),
            Ok(_) => {}
            Err(e) => eprintln!("[pont] inbox {} : {e}", self.inbox.dir().display()),
        }
    }

    fn on_line(&mut self, v: Value, at: Instant) {
        let k = v["k"].as_str().unwrap_or("");
        match k {
            "ui_hello" => {
                if let Some(f) = v["focus"].as_i64() {
                    self.focus = Some(f);
                }
                if v["refused"] == true {
                    self.refuse_host();
                } else if v["observer_host"] == true {
                    // option de lobby expérimentale : un observateur héberge le pont
                    self.live = true;
                    self.next_seq = v["next"].as_u64();
                    println!(
                        "[pont] hôte OBSERVATEUR (expérimental) : prochain lot {:?} ; attends un « ack » dans le log, sinon le moteur ne livre pas les ordres d'un observateur",
                        self.next_seq
                    );
                } else if v["observer"] == true {
                    println!("[pont] tu es observateur : le pont ne peut pas envoyer d'ordres");
                } else {
                    self.live = true;
                    self.next_seq = v["next"].as_u64();
                    println!(
                        "[pont] jeu prêt (UI), prochain lot attendu : {:?}",
                        self.next_seq
                    );
                }
            }
            "sim_hello" => {
                self.state_period = v["state_period"].as_f64().filter(|p| *p > 0.0);
                self.trend_secs = v["trend_secs"].as_f64().filter(|p| *p > 0.0);
                println!(
                    "[pont] jeu prêt (sim), état toutes les {} s de jeu",
                    self.period()
                );
                match v["mod"].as_str() {
                    Some(m) if m == env!("WAFL_VERSION") => println!("[pont] mod WAFL_LLMCommander {m}"),
                    Some(m) => eprintln!(
                        "[pont] ⚠ mod WAFL_LLMCommander {m} ≠ pont {} : versions différentes",
                        env!("WAFL_VERSION")
                    ),
                    None => eprintln!("[pont] ⚠ mod WAFL_LLMCommander sans numéro de version (0.2 ou avant)"),
                }
            }
            "poll" => {
                self.live = !self.host_refused;
                if self.next_seq.is_none() {
                    self.next_seq = v["next"].as_u64();
                    println!(
                        "[pont] reprise en cours de partie, prochain lot : {:?}",
                        self.next_seq
                    );
                }
                if let Some(f) = &self.in_flight {
                    if f.read.is_none() {
                        println!(
                            "[pont] diagnostic : le jeu attend le lot {}, voit {} fichier(s) .lua dans l'inbox",
                            v["next"], v["files"]
                        );
                        if let Some(l) = v["list"].as_str() {
                            println!(
                                "[pont]   liste vue par le jeu : {l} ; trouvé : {}",
                                v["found"]
                            );
                        }
                    }
                }
            }
            "consent" => self.on_consent(&v),
            "bp" => {
                if let (Some(kb), Some(u)) = (self.kb.as_mut(), v["u"].as_array()) {
                    kb.add_units(u);
                }
            }
            "bp_done" => {
                if let Some(kb) = &self.kb {
                    println!(
                        "[base] {} fiches d'unités chargées depuis les blueprints de la partie",
                        kb.units()
                    );
                }
            }
            "state" => {
                let mut v = v;
                self.redact(&mut v);
                self.game_tick = v["tick"].as_i64().unwrap_or(0);
                if let Some(d) = v["debug"].as_bool() {
                    if d != self.debug {
                        println!("[pont] mode debug du lobby : {}", if d { "actif (équipes 100 % IA parlent en chat « tous »)" } else { "inactif" });
                    }
                    self.debug = d;
                }
                if let Some(p) = v["piloted"].as_str() {
                    if p != self.piloted {
                        println!("[pont] IA pilotées (option de lobby) : {p}");
                        self.piloted = p.to_string();
                    }
                }
                if let Some(i) = v["intel"].as_array() {
                    self.intel = i.clone();
                    self.update_sight();
                    self.check_alerts();
                }
                self.update_retreats();
                self.update_vtargets();
                if let Some(a) = v["armies"].as_array() {
                    let first = self.armies.is_empty();
                    self.armies = a.clone();
                    if let Some(i) = v["intel"].as_array() {
                        let feats: Vec<(i64, Value)> = i
                            .iter()
                            .filter_map(|t| Some((t["army"].as_i64()?, t["feats"].clone())))
                            .collect();
                        self.check_feats(&feats, at);
                    }
                    if first {
                        self.announce_models();
                        for a in &self.armies {
                            println!(
                                "[pont]   armée {} : {} ({}) équipe lobby {}, alliés réels {:?}",
                                a["i"],
                                a["nick"].as_str().unwrap_or("?"),
                                if a["human"] == true { "humain" } else { "IA" },
                                a["lt"],
                                a["allies"]
                                    .as_array()
                                    .map(|v| v.iter().filter_map(|x| x.as_i64()).collect::<Vec<_>>())
                                    .unwrap_or_default()
                            );
                        }
                    }
                }
            }
            "sent" => {
                let seq = v["seq"].as_u64();
                if let Some(f) = self.in_flight.as_mut() {
                    if Some(f.seq) == seq {
                        f.read = Some(at);
                        println!(
                            "[pont] ← lot {} lu par le jeu en {} ms",
                            f.seq,
                            at.duration_since(f.written).as_millis()
                        );
                    }
                }
            }
            "read_err" => {
                eprintln!(
                    "[pont] ⚠ lecture du lot {} ratée (essai {}) : {} [{}]",
                    v["seq"], v["try"], v["err"], v["path"]
                );
            }
            "bad_batch" => {
                eprintln!("[pont] ⚠ lot {} refusé par le jeu : {}", v["seq"], v["err"]);
                self.in_flight = None;
            }
            "ack" => {
                let seq = v["seq"].as_u64();
                if let Some(f) = &self.in_flight {
                    if Some(f.seq) == seq {
                        // lot appliqué : le fichier ne sert plus (le dossier ne grossit plus)
                        self.inbox.remove(f.seq);
                        let total = f.origin.map(|o| at.duration_since(o).as_millis());
                        match total {
                            Some(ms) => println!(
                                "[pont] ✓ lot {} appliqué (message → chat de l'IA : {ms} ms)",
                                f.seq
                            ),
                            None => println!("[pont] ✓ lot {} appliqué", f.seq),
                        }
                        if let Some(errs) = v["errors"].as_array() {
                            for e in errs {
                                eprintln!("[pont]   erreur action {} : {}", e["n"], e["err"]);
                            }
                        }
                        self.in_flight = None;
                    }
                }
            }
            "pong" => {
                let id = v["id"].as_str().unwrap_or("").to_string();
                if let Some(t) = self.pings.remove(&id) {
                    println!(
                        "[pont] pong {id} : aller-retour {} ms",
                        at.duration_since(t).as_millis()
                    );
                }
            }
            "master" => println!(
                "[pont] pont maître enregistré par le sim (source {})",
                v["source"]
            ),
            "ignored" => {
                eprintln!("[pont] ⚠ un autre joueur fait tourner un pont : ses ordres sont ignorés")
            }
            "err" => eprintln!("[pont] erreur dans le jeu ({}) : {}", v["where"], v["msg"]),
            "chat" => self.on_chat(v, at),
            "lever" => self.on_lever(v),
            "signal" => self.on_signal(v),
            "event" => self.on_event(v),
            _ => {}
        }
    }

    /// Résultat d'un levier appliqué (ou refusé) par le sim.
    fn on_lever(&mut self, v: Value) {
        let army = v["army"].as_i64().unwrap_or(-1);
        // repli : le sim accepte (état « en repli » confirmé) ou refuse (le repli n'a pas eu lieu)
        if v["type"] == "retreat" && v["why"] != "fin" {
            if let Some(id) = v["group"].as_str() {
                let map = if id.contains('-') { &mut self.retreat_air } else { &mut self.retreat };
                if let Some(t) = map.get_mut(&army) {
                    if v["ok"] == true {
                        t.ack(id);
                    } else {
                        t.refuse(id);
                    }
                }
            }
        }
        if v["type"] == "attack" && v["why"] != "fin" {
            if let (Some(id), Some(t)) = (v["group"].as_str(), self.attack.get_mut(&army)) {
                if v["ok"] == true {
                    t.ack(id);
                } else {
                    t.refuse(id);
                }
            }
        }
        let nick = self.nick(army);
        let what = format!(
            "{} {}{}",
            v["type"].as_str().unwrap_or("?"),
            v["arg"].as_str().unwrap_or(""),
            v["target"]
                .as_str()
                .map(|t| match t.parse::<i64>() {
                    Ok(i) => format!(" à {}", self.nick(i)),
                    Err(_) => format!(" {t}"),
                })
                .unwrap_or_default()
        );
        let why = v["why"].as_str().unwrap_or("");
        if v["quiet"] == true {
            // marqueur automatique : tracé dans la console, pas dans l'historique de l'IA
            println!(
                "[levier] {} {nick} : {what}{}",
                if v["ok"] == true { "✓" } else { "✗" },
                if why.is_empty() {
                    String::new()
                } else {
                    format!(" ({why})")
                }
            );
            return;
        }
        if v["ok"] == true {
            println!(
                "[levier] ✓ {nick} : {what} appliqué{}",
                if why.is_empty() {
                    String::new()
                } else {
                    format!(" ({why})")
                }
            );
            self.note(format!("(levier de {nick} appliqué : {what})"));
        } else {
            eprintln!("[levier] ✗ {nick} : {what} refusé par le jeu : {why}");
            if why.contains("aucune force") {
                self.no_force.insert(army, Instant::now());
            }
            self.note(format!(
                "(levier de {nick} refusé par le jeu : {what}, {why})"
            ));
        }
    }

    /// Signal Attaque / Alerte / Déplacement d'un joueur humain : son IA alliée le commente.
    /// Événement d'un autre mod WAFL (via WAFL_LLM_Event côté sim), annoncé sans LLM.
    /// Le joueur qui fait tourner le pont refuse la collecte : le pont reste inactif.
    fn refuse_host(&mut self) {
        if !self.host_refused {
            println!(
                "[pont] tu as refusé la collecte des données : le pont reste inactif pour cette partie"
            );
        }
        self.host_refused = true;
        self.live = false;
    }

    /// Choix d'un joueur dans la fenêtre de collecte des données.
    fn on_consent(&mut self, v: &Value) {
        let Some(army) = v["army"].as_i64() else {
            return;
        };
        let ok = v["ok"] == true;
        self.consent.insert(army, ok);
        if ok {
            self.hidden.remove(&army);
        } else {
            self.hidden.insert(army);
        }
        println!(
            "[pont] {} {} la collecte des données",
            v["nick"].as_str().unwrap_or("?"),
            if ok { "accepte" } else { "refuse" }
        );
        if !ok && Some(army) == self.focus {
            self.refuse_host();
        }
    }

    /// Retire de l'état les joueurs humains sans accord de collecte : leur armée, leur place
    /// dans les listes d'alliés, leurs bases et points clés ; leurs unités vues par l'ennemi
    /// restent, sans leur nom.
    fn redact(&mut self, v: &mut Value) {
        if let Some(arr) = v["armies"].as_array() {
            for a in arr.iter().filter(|a| a["human"] == true) {
                if let (Some(n), Some(i)) = (a["nick"].as_str(), a["i"].as_i64()) {
                    self.humans.insert(n.to_string(), i);
                    if self.consent.get(&i) != Some(&true) {
                        self.hidden.insert(i);
                    }
                }
            }
        }
        redact_state(v, &self.hidden);
    }

    fn on_event(&mut self, v: Value) {
        let kind = v["kind"].as_str().unwrap_or("");
        if kind == "supply_energy" {
            // le réseau de ravitaillement de cette IA manque d'énergie : simple note, pas de chat
            let army = v["army"].as_i64().unwrap_or(-1);
            let text = format!(
                "(alerte réseau de ravitaillement de {} : énergie insuffisante, surplus {} E/s, stock {} %, {} relais ; les relais coupés laissent les unités sans ravitaillement : produire de l'énergie avant d'étendre le réseau)",
                self.nick(army),
                v["surplus"].as_i64().unwrap_or(0),
                v["stored"].as_i64().unwrap_or(0),
                v["relays"].as_i64().unwrap_or(0)
            );
            println!("[ravitaillement] {text}");
            self.note(text);
            return;
        }
        if kind != "mex_release" && kind != "mex_gift" {
            return;
        }
        if v["to"].as_i64().is_some_and(|t| self.hidden.contains(&t)) {
            return; // joueur sans accord de collecte : rien dans l'historique du LLM
        }
        let army = v["army"].as_i64().unwrap_or(-1);
        let to_i = v["to"].as_i64().unwrap_or(-1);
        let to = self.nick(to_i);
        let (x, z) = (v["x"].as_i64().unwrap_or(0), v["z"].as_i64().unwrap_or(0));
        // un même emplacement n'est annoncé qu'une fois par MEX_SPOT_SILENCE
        if self
            .mex_spot
            .get(&(x, z))
            .is_some_and(|t| t.elapsed() < MEX_SPOT_SILENCE)
        {
            println!("[équilibre] ({x}, {z}) déjà annoncé : rien dans le chat");
            return;
        }
        self.mex_spot.insert((x, z), Instant::now());
        // une annonce au plus par MEX_PAIR_SILENCE pour un même joueur : les autres sont comptées
        let pair = self.mex_pair.entry((army, to_i)).or_insert((None, 0));
        if pair
            .0
            .is_some_and(|t: Instant| t.elapsed() < MEX_PAIR_SILENCE)
        {
            pair.1 += 1;
            println!("[équilibre] ({x}, {z}) pour {to} : regroupé avec la prochaine annonce");
            return;
        }
        let others = std::mem::take(&mut pair.1);
        pair.0 = Some(Instant::now());
        let hydro = v["what"].as_str() == Some("hydro");
        let zone = v["zone"].as_str().unwrap_or("?");
        let more = if others > 0 {
            format!(" (et {others} autre(s) depuis ma dernière annonce)")
        } else {
            String::new()
        };
        let text = if kind == "mex_gift" {
            let tech = v["tech"]
                .as_i64()
                .map_or(String::new(), |t| format!(" T{t}"));
            let what = if hydro {
                "ma centrale à hydrocarbure"
            } else {
                "mon extracteur"
            };
            let st = match v["storages"].as_i64() {
                Some(n) if n > 0 => format!(" avec {n} stockage(s)"),
                _ => String::new(),
            };
            format!("{to}, je te donne {what}{tech}{st} en zone {zone} ({x}, {z}), déjà construit{more}.")
        } else {
            let what = if hydro {
                "ma centrale à hydrocarbure"
            } else {
                "mon extracteur"
            };
            let mins = (v["reserved"].as_i64().unwrap_or(180) + 30) / 60;
            format!(
                "{to}, je libère {what} en zone {zone} ({x}, {z}) : réservé {mins} min pour toi{more}."
            )
        };
        println!("[équilibre] {} → {to} : {text}", self.nick(army));
        if self.live && self.cfg.mode != Mode::Listen {
            self.say(army, text, None);
        }
    }

    fn on_signal(&mut self, v: Value) {
        let army = v["army"].as_i64().unwrap_or(-1);
        if self.hidden.contains(&army) {
            return;
        }
        let from = self.nick(army);
        let kind = match v["type"].as_str().unwrap_or("") {
            "attack" => "Attaque",
            "alert" => "Alerte",
            "move" => "Déplacement",
            _ => return,
        };
        let zone = v["zone"].as_str().unwrap_or("?").to_string();
        // base d'une armée dans la zone signalée (la sienne, celle d'un allié ou d'un ennemi)
        let base = self
            .armies
            .iter()
            .find(|a| a["home"].as_str() == Some(zone.as_str()) && a["dead"] != true)
            .and_then(|a| a["nick"].as_str().map(|n| n.to_string()));
        let at_base = base
            .map(|n| format!(", près de la base de {n}"))
            .unwrap_or_default();
        println!("[signal] {from} : {kind} en zone {zone}{at_base}");
        self.push_history(
            Some(from.clone()),
            format!("(signal {kind} en zone {zone}{at_base})"),
        );
        if self.cfg.mode != Mode::Llm || !self.live {
            return;
        }
        let cands = self.allied_ais(&from);
        if cands.is_empty() {
            return;
        }
        // B : l'alliée la plus proche de la zone signalée répond (repli : alternance)
        let near: Vec<(i64, Vec<String>)> = cands.iter().map(|&i| (i, self.presence_zones(i))).collect();
        let responder = match ping::nearest(&zone, &near) {
            Some(i) => i,
            None => match self.ai_for(&from, "") {
                Some(i) => i,
                None => return,
            },
        };
        // A : on attend l'ordre de DLAI (sa phrase de chat) avant de faire parler le LLM
        let allies: Vec<(i64, String)> = cands.iter().map(|&i| (i, self.nick(i))).collect();
        self.pending_pings.push(PendingPing {
            from,
            army,
            kind: kind.to_string(),
            zone,
            at_base,
            responder,
            started: Instant::now(),
            allies,
            seen: HashMap::new(),
        });
    }

    /// Zones où l'armée a des forces (terre ou air), à défaut sa base.
    fn presence_zones(&self, army: i64) -> Vec<String> {
        let mut zs: Vec<String> = self
            .intel
            .iter()
            .find(|t| t["army"] == army)
            .map(retreat::parse_forces)
            .unwrap_or_default()
            .into_iter()
            .filter(|f| f.land > 0 || f.chasse.n > 0 || f.frappe.n > 0)
            .map(|f| f.zone)
            .collect();
        if zs.is_empty() {
            if let Some(h) = self.army(|a| a["i"] == army).and_then(|a| a["home"].as_str().map(String::from)) {
                zs.push(h);
            }
        }
        zs
    }

    /// Phrase de chat d'un pilote DLAI allié : s'il répond à un signal en attente, on retient son ordre.
    fn observe_ping_reply(&mut self, from: &str, text: &str) {
        if self.spoken.iter().any(|t| t == text) {
            return; // une phrase du LLM, pas celle de DLAI
        }
        let Some(o) = ping::classify(text) else { return };
        for p in &mut self.pending_pings {
            if let Some((i, _)) = p.allies.iter().find(|(_, n)| n == from) {
                p.seen.entry(*i).or_insert(o);
            }
        }
    }

    /// Un signal est prêt dès que l'IA répondante a un ordre observé ; sinon au plafond de sécurité.
    fn poll_pings(&mut self) {
        if self.pending_pings.is_empty() {
            return;
        }
        let (ready, wait): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending_pings).into_iter().partition(|p| {
            p.seen.contains_key(&p.responder)
                || p.seen.len() == p.allies.len()
                || p.started.elapsed() >= ping::OBSERVE_CAP
        });
        self.pending_pings = wait;
        for p in ready {
            self.answer_ping(p);
        }
    }

    fn answer_ping(&mut self, p: PendingPing) {
        let outcome = p.seen.get(&p.responder).copied();
        let enemy = self
            .intel
            .iter()
            .find(|t| t["army"] == p.responder)
            .and_then(retreat::parse_power)
            .and_then(|pw| pw.zones.get(&p.zone).map(|z| z.1.n))
            .unwrap_or(0.0);
        let key = (p.zone.clone(), p.kind.clone());
        if let Some((h, at)) = self.handled_pings.get(&key) {
            if !ping::reopen(h, outcome, enemy, at.elapsed()) {
                println!(
                    "[signal] {} en zone {} déjà traité, situation inchangée : pas de nouveau commentaire",
                    p.kind, p.zone
                );
                return;
            }
        }
        self.handled_pings.insert(key, (ping::Handled { outcome, enemy }, Instant::now()));
        let ai = p.responder;
        println!(
            "[signal] {} répond ({} ) : ordre DLAI {:?}",
            self.nick(ai),
            p.kind,
            outcome
        );
        if self.busy.contains_key(&ai) {
            return; // l'IA répond déjà à quelqu'un : un signal ne prend pas son tour
        }
        let fb = ping::fallback(&p.kind, &p.from, &p.zone, outcome);
        if self.over_limit().is_some() || self.at_capacity() {
            self.say(ai, fb, None);
            return;
        }
        let others: Vec<String> = p
            .seen
            .iter()
            .filter(|(i, _)| **i != ai)
            .map(|(i, o)| {
                let what = match o {
                    ping::Outcome::Strike => "frappe",
                    ping::Outcome::Defend => "défend",
                    ping::Outcome::Refuse => "refuse",
                };
                format!("{} {what}", self.nick(*i))
            })
            .collect();
        let question = format!(
            "SIGNAL {} de {} en zone {}{}.\n{}",
            p.kind,
            p.from,
            p.zone,
            p.at_base,
            ping::order_line(outcome, &others.join(", "))
        );
        self.ping_fallback.insert(ai, fb);
        self.ask_llm(
            ai,
            Ask {
                from: p.from,
                question,
                requester: Some(p.army),
                scope: Scope::Signal,
                urgent: false,
                internal: false,
                team: false,
            },
        );
    }

    /// Message d'une IA lu à voix haute (--tts) : seulement ses phrases, pas les lignes du jeu
    /// « (… envoyés à …) » ni les répliques enregistrées de M28 « [Fletcher] : … », déjà doublées en jeu.
    fn read_aloud(&self, from: &str, text: &str) {
        let Some(tts) = &self.tts else { return };
        let t = text.trim_start();
        if t.starts_with('(') || t.starts_with('[') {
            return;
        }
        let Some(a) = self.army(|a| a["nick"].as_str() == Some(from)) else {
            return;
        };
        if a["human"] == true {
            return;
        }
        tts.say(tts.voice(a["pers"].as_i64(), from), t);
    }

    fn on_chat(&mut self, v: Value, at: Instant) {
        let from = v["from"].as_str().unwrap_or("?").to_string();
        let text = v["text"].as_str().unwrap_or("").trim().to_string();
        let mut ai = v["ai"] == true;
        let mut engine = false;
        let mut text = text;
        if text.starts_with("<LOC") {
            // ligne du moteur (don de ressources…) relayée telle quelle : ce n'est pas un joueur
            ai = true;
            engine = true;
            text = if text.contains("mass") {
                "(a envoyé de la masse)".to_string()
            } else if text.contains("energy") {
                "(a envoyé de l'énergie)".to_string()
            } else {
                "(message du jeu)".to_string()
            };
        }
        if text.trim().is_empty() {
            return;
        }
        if !ai
            && self
                .humans
                .get(&from)
                .is_some_and(|i| self.hidden.contains(i))
        {
            // joueur sans accord de collecte : son message ne va ni au LLM ni dans le journal
            return;
        }
        println!(
            "[chat] {from}{} : {text}",
            if engine {
                " (jeu)"
            } else if ai {
                " (IA)"
            } else {
                ""
            }
        );
        let logged = ai
            && self.history.iter().rev().take(8).any(|(_, f, t, _)| {
                f.as_deref() == Some(from.as_str()) && *t == text
            });
        if !logged {
            // chat d'équipe : visible de l'équipe de l'auteur seulement
            let vis = match (v["to"].as_str(), self.army(|a| a["nick"].as_str() == Some(from.as_str()))) {
                (Some("allies"), Some(a)) => a["i"].as_i64().map(|i| self.team_of(i)).unwrap_or_default(),
                _ => Vec::new(),
            };
            self.push_history_to(Some(from.clone()), text.clone(), vis);
        }
        if ai && !engine {
            self.read_aloud(&from, &text);
            self.observe_ping_reply(&from, &text);
        }
        if ai || text.is_empty() || self.cfg.mode == Mode::Listen {
            return;
        }
        if !self.live {
            println!("[pont] (replay ou observateur : message ignoré)");
            return;
        }
        let Some(army) = self.ai_for(&from, &text) else {
            if self.armies.is_empty() {
                println!("[pont] (pas encore d'état de partie, message ignoré)");
            }
            return;
        };
        let ai_nick = self.nick(army).to_lowercase();
        let lower = text.to_lowercase();
        let mut question = text.clone();
        let mut addressed = self.cfg.all_chat;
        for p in [
            "!ia", "@ia", "ia,", "ia:", "ia ", "!ai", "@ai", "ai,", "ai:", "ai ",
        ] {
            if lower.starts_with(p) {
                addressed = true;
                question = text[p.len()..].trim().to_string();
                break;
            }
        }
        if !ai_nick.is_empty() && lower.contains(&ai_nick) {
            addressed = true;
        }
        if !addressed {
            return;
        }
        if question.eq_ignore_ascii_case("ping") {
            self.ping_counter += 1;
            let id = format!("p{}", self.ping_counter);
            self.pings.insert(id.clone(), at);
            // le sim répond « pong » en chat « tous », même si l'équipe de l'IA n'a aucun
            // humain (observateur, hôte sans armée) : sinon l'IA reste muette (game 28244998)
            self.queue(Action::Ping { id, army }, Some(at));
            return;
        }
        // urgence du joueur : « ia !! … », « … !! », « urgent », « urgence »
        let urgent =
            question.contains("!!") || lower.contains("urgent") || lower.contains("urgence");
        if urgent {
            question = question.replace("!!", " ").trim().to_string();
        }
        match self.cfg.mode {
            Mode::Echo => {
                let short: String = question.chars().take(120).collect();
                self.say(army, format!("Reçu, {from} : « {short} »"), Some(at));
            }
            Mode::Listen => {}
            Mode::Llm => {
                let cd = self.cfg.limits.cooldown;
                if let Some(t) = self.last_ask.get(&from).filter(|_| !urgent) {
                    if t.elapsed() < cd {
                        println!(
                            "[llm] {from} : question ignorée (moins de {} s depuis la précédente)",
                            cd.as_secs_f64()
                        );
                        return;
                    }
                }
                self.last_ask.insert(from.clone(), Instant::now());
                let requester = self
                    .army(|a| a["nick"].as_str() == Some(from.as_str()))
                    .and_then(|a| a["i"].as_i64());
                self.ask_llm(
                    army,
                    Ask {
                        from,
                        question,
                        requester,
                        scope: Scope::Request,
                        urgent,
                        internal: false,
                        team: false,
                    },
                )
            }
        }
    }

    /// État du jeu pour le prompt. Le détail dépend du type d'appel : une alerte ou un haut fait
    /// n'a pas besoin de la liste complète des points clés ni des cibles ennemies.
    fn describe_state(&self, me: i64, scope: Scope) -> String {
        let full = matches!(scope, Scope::Request | Scope::Review);
        let mine = self.army(|a| a["i"] == me);
        let allies: Vec<i64> = mine
            .and_then(|a| a["allies"].as_array())
            .map(|v| v.iter().filter_map(|x| x.as_i64()).collect())
            .unwrap_or_default();
        let secs = self.game_tick / 10;
        let mut s = format!(
            "Temps de jeu : {}:{:02}.\nÉtat des armées (base = zone de départ ; masse/s, énergie/s, stocks, \
puis unités terre, air, mer, ing, bât, exp) :\n",
            secs / 60,
            secs % 60
        );
        // Totaux par camp calculés ici : les petits modèles se trompent dans les additions.
        const FIELDS: [(&str, &str); 8] = [
            ("m_in", "masse/s"),
            ("e_in", "énergie/s"),
            ("land", "terre"),
            ("air", "air"),
            ("naval", "mer"),
            ("eng", "ing"),
            ("struct", "bât"),
            ("exp", "exp"),
        ];
        let mut ours = [0i64; 8];
        let mut theirs = [0i64; 8];
        let mut alerts = Vec::new();
        // Ce que notre équipe sait de l'ennemi : seulement l'observation, jamais l'état réel.
        let observed = self
            .team_intel(me, &allies)
            .and_then(|t| t["enemies"].as_array().cloned())
            .unwrap_or_default();
        for a in &self.armies {
            let i = a["i"].as_i64().unwrap_or(-1);
            let role = if i == me {
                "toi"
            } else if allies.contains(&i) {
                "allié"
            } else {
                "ennemi"
            };
            let kind = if a["human"] == true { "humain" } else { "IA" };
            let nick = a["nick"].as_str().unwrap_or("?");
            if a["dead"] == true {
                s.push_str(&format!("- {nick} ({role}, {kind}) : éliminé\n"));
                continue;
            }
            let home = a["home"]
                .as_str()
                .map(|h| format!(", base {h}"))
                .unwrap_or_default();
            if role == "ennemi" {
                let Some(o) = observed.iter().find(|o| o["army"] == i) else {
                    s.push_str(&format!(
                        "- {nick} ({role}, {kind}{home}) : rien d'observé pour l'instant\n"
                    ));
                    continue;
                };
                // Économie ennemie : on ne voit qu'une petite partie de ses bâtiments, toute
                // estimation chiffrée s'est révélée 15 à 100 fois trop basse en partie.
                s.push_str(&format!(
                    "- {nick} ({role}, {kind}{home}) : VU PAR NOTRE ÉQUIPE (minimum, le réel est sans doute bien plus grand) : \
économie INCONNUE ({} bâtiment(s) repéré(s), une petite partie de sa base) ; au moins terre {}, air {}, mer {}, ing {}, exp {}{}\n",
                    o["struct"], o["land"], o["air"], o["naval"], o["eng"], o["exp"],
                    match ival(o, "killed") { 0 => String::new(), k => format!(" ; {k} unité(s) vue(s) détruite(s) depuis le relevé précédent") }
                ));
                let est = [
                    0,
                    0,
                    ival(o, "land"),
                    ival(o, "air"),
                    ival(o, "naval"),
                    ival(o, "eng"),
                    ival(o, "struct"),
                    ival(o, "exp"),
                ];
                for n in 0..8 {
                    theirs[n] += est[n];
                }
                continue;
            }
            s.push_str(&format!(
                "- {nick} ({role}, {kind}{home}) : masse {}/s (stock {}, {}%), énergie {}/s (stock {}%) ; \
terre {}, air {}, mer {}, ing {}, bât {}, exp {}\n",
                a["m_in"], a["m_st"], ival(a, "m_pct"), a["e_in"], ival(a, "e_pct"),
                a["land"], a["air"], a["naval"], a["eng"], a["struct"], a["exp"]
            ));
            if let Some(rp) = a["rp"].as_i64() {
                s.push_str(&format!("  points de recherche en stock : {rp}\n"));
            }
            if i == me {
                if let Some(b) = a.get("built").filter(|b| b.is_object()) {
                    s.push_str(&format!(
                        "  Ta production des 2 dernières minutes (unités terminées) : terre {}, air {}, mer {}, exp {}, ing {}\n",
                        ival(b, "land"), ival(b, "air"), ival(b, "naval"), ival(b, "exp"), ival(b, "eng")
                    ));
                }
            }
            alerts.extend(eco_alerts(nick, a));
            for (n, (key, _)) in FIELDS.iter().enumerate() {
                ours[n] += a[*key].as_i64().unwrap_or(0);
            }
        }
        s.push_str(&totals_line(&FIELDS, &ours, &theirs));
        if !alerts.is_empty() {
            s.push_str("Alertes économiques de notre camp (déjà vérifiées) :\n");
            for al in &alerts {
                s.push_str(&format!("- {al}\n"));
            }
        }
        let findings = self.findings(me, &allies, secs);
        if !findings.is_empty() {
            s.push_str("Constats calculés par le pont (à prendre en compte dans tes décisions) :\n");
            for f in &findings {
                s.push_str(&format!("- {f}\n"));
            }
        }
        if scope != Scope::Feat {
            s.push_str(&self.describe_intel(me, &allies));
            s.push_str(&self.describe_blobs(me, &allies));
        }
        s.push_str(&self.describe_poi(me, &allies, full));
        if scope != Scope::Feat {
            s.push_str(&self.describe_arbitrage(me, &allies));
        }
        s.push_str(&self.describe_levers(me));
        s.push_str(&self.describe_ally_ais(me, &allies));
        s.push_str(&self.describe_roles(me));
        s
    }

    /// Posture et orientation en cours des autres IA alliées pilotées : s'accorder, pas se doubler.
    fn describe_ally_ais(&self, me: i64, allies: &[i64]) -> String {
        let mut lines = Vec::new();
        for t in &self.intel {
            let Some(a) = t["army"].as_i64() else {
                continue;
            };
            if a == me || !allies.contains(&a) {
                continue;
            }
            let lv = &t["levers"];
            let mut p = Vec::new();
            match lv["phase"].as_str() {
                Some(ph) => p.push(format!("posture {ph} encore {} s", ival(lv, "phase_s"))),
                None => p.push("posture par défaut".to_string()),
            }
            if let Some(f) = lv["focus"].as_str() {
                p.push(format!("production « {f} » encore {} s", ival(lv, "focus_s")));
            }
            lines.push(format!("- {} : {}\n", self.nick(a), p.join(", ")));
        }
        if lines.is_empty() {
            return String::new();
        }
        format!(
            "Autres IA alliées pilotées (posture et production en cours) : évite de basculer en même temps \
qu'elles, complète-les plutôt que de les copier :\n{}",
            lines.concat()
        )
    }

    /// IA alliées pilotées (suivies par le pont) de la même équipe que `me`, `me` compris.
    fn ai_team(&self, me: i64) -> Vec<i64> {
        let piloted: Vec<i64> = self.intel.iter().filter_map(|t| t["army"].as_i64()).collect();
        real_ai_team(&self.armies, &piloted, me)
    }

    /// Répartition des rôles entre IA alliées (vide s'il n'y a qu'une IA dans l'équipe).
    fn describe_roles(&self, me: i64) -> String {
        let team = self.ai_team(me);
        if team.len() < 2 {
            return String::new();
        }
        let live: Vec<(i64, Role, u64, i64)> = team
            .iter()
            .filter_map(|i| {
                self.roles
                    .get(i)
                    .filter(|(_, at, _)| at.elapsed() < ROLE_TTL)
                    .map(|(r, at, by)| (*i, *r, at.elapsed().as_secs() / 60, *by))
            })
            .collect();
        if live.is_empty() {
            return "RÔLES DES IA ALLIÉES : pas encore répartis. Vous décidez comme si vous étiez seules : \
la première IA qui parle choisit avec l'outil role.\n"
                .to_string();
        }
        let mut s = String::from("RÔLES DES IA ALLIÉES (répartition en cours) :\n");
        for (i, r, min, by) in live {
            let who = if i == me { "toi".to_string() } else { self.nick(i) };
            s.push_str(&format!(
                "- {who} : {} (fixé il y a {min} min par {})\n",
                r.label(),
                if by == me { "toi".to_string() } else { self.nick(by) }
            ));
        }
        s.push_str(
            "Respecte ton rôle ; ton allié IA tient le sien. Ne change de rôle que sur un fait nouveau grave \
(ACU menacé, écart de force net) et après 10 min au moins.\n",
        );
        s
    }

    /// Le modèle n'appelle pas l'outil de lui-même (partie 28234777 : 0 appel sur 20 points) :
    /// au premier point stratégique de l'équipe, l'IA qui parle la première répartit d'office.
    /// Attaque = celle qui a le plus d'unités de combat (terre + air + mer) ; égalité : celle qui parle.
    fn auto_roles(&mut self, ai: i64) {
        let team = self.ai_team(ai);
        if team.len() < 2
            || team
                .iter()
                .any(|i| self.roles.get(i).is_some_and(|(_, at, _)| at.elapsed() < ROLE_TTL))
        {
            return;
        }
        let power = |i: i64| {
            self.army(|a| a["i"] == i)
                .map_or(0, |a| ival(a, "land") + ival(a, "air") + ival(a, "naval"))
        };
        let best = team
            .iter()
            .copied()
            .max_by_key(|i| (power(*i), *i == ai))
            .unwrap_or(ai);
        let now = Instant::now();
        for i in team {
            let r = if i == best { Role::Attaque } else { Role::Soutien };
            self.roles.insert(i, (r, now, ai));
            println!("[rôles] {} → {} (répartition d'office par {})", self.nick(i), r.label(), self.nick(ai));
        }
    }

    /// Posture contraire au rôle fixé (soutien en rush, attaquant en tortue) : refusée.
    fn role_conflict(&self, army: i64, tag: &str) -> Option<String> {
        let (role, at, _) = self.roles.get(&army)?;
        if at.elapsed() >= ROLE_TTL {
            return None;
        }
        let w: Vec<&str> = tag.split_whitespace().collect();
        if w.first() != Some(&"posture") {
            return None;
        }
        match (role, w.get(1).copied()) {
            (Role::Soutien, Some("rush")) => Some("ton rôle est soutien : pas de rush".into()),
            (Role::Attaque, Some("tortue")) => Some("ton rôle est attaque : pas de tortue".into()),
            _ => None,
        }
    }

    /// Outil `role` : l'IA qui parle en premier répartit les rôles ; les autres IA alliées prennent l'inverse.
    fn apply_role(&mut self, army: i64, arg: &str) {
        let nick = self.nick(army);
        let Some(role) = Role::parse(arg) else {
            self.note(format!("(levier de {nick} refusé par le pont : rôle inconnu, attaque ou soutien)"));
            return;
        };
        let team = self.ai_team(army);
        if team.len() < 2 {
            self.note(format!("(levier de {nick} refusé par le pont : pas d'IA alliée à qui répartir)"));
            return;
        }
        if let Some((_, at, by)) = team
            .iter()
            .filter(|i| **i != army)
            .filter_map(|i| self.roles.get(i))
            .find(|(_, at, by)| *by != army && at.elapsed() < ROLE_LOCK)
        {
            let by = *by;
            let min = at.elapsed().as_secs() / 60;
            println!("[rôles] {nick} : refusé, répartition de {} il y a {min} min", self.nick(by));
            self.note(format!(
                "(levier de {nick} refusé par le pont : les rôles ont déjà été répartis par {} il y a {min} min)",
                self.nick(by)
            ));
            return;
        }
        let now = Instant::now();
        for i in team {
            let r = if i == army { role } else { role.other() };
            self.roles.insert(i, (r, now, army));
            println!("[rôles] {} → {}", self.nick(i), r.label());
        }
        self.acted.insert(army);
    }

    /// Ce que l'IA a en cours et peut faire tout de suite (délais des leviers).
    /// Type du pilote de l'IA (« m28 », « dlai », « vanilla »), détecté par le mod ; « m28 » tant qu'inconnu
    /// (états d'une version plus ancienne du mod).
    fn ai_kind(&self, army: i64) -> String {
        self.intel
            .iter()
            .find(|t| t["army"] == army)
            .and_then(|t| t["levers"]["ai_kind"].as_str())
            .unwrap_or("m28")
            .to_string()
    }

    /// Constats chiffrés sur NOTRE économie et nos pertes d'ingénieurs, calculés ici (le modèle
    /// ne les voit pas seul) : revenu de masse très inférieur à celui des IA ennemies, ingénieurs
    /// perdus à répétition. Sans chiffre sur l'ennemi autre que le rapport de revenus.
    fn findings(&self, me: i64, allies: &[i64], secs: i64) -> Vec<String> {
        let mut out = Vec::new();
        let Some(a) = self.army(|a| a["i"] == me && a["dead"] != true) else {
            return out;
        };
        let (m_us, eng_us, lost5, lost, built) = (
            ival(a, "m_in"),
            ival(a, "eng"),
            a.get("built").map(|b| ival(b, "eng_lost5")).unwrap_or(0),
            a.get("built").map(|b| ival(b, "eng_lost")).unwrap_or(0),
            a.get("built").map(|b| ival(b, "eng_total")).unwrap_or(0),
        );
        let foes: Vec<i64> = self
            .armies
            .iter()
            .filter(|f| {
                let i = f["i"].as_i64().unwrap_or(-1);
                i != me && !allies.contains(&i) && f["dead"] != true && f["human"] != true
            })
            .map(|f| ival(f, "m_in"))
            .collect();
        let mut eco_low = false;
        if secs >= 480 && !foes.is_empty() {
            let avg = foes.iter().sum::<i64>() / foes.len() as i64;
            if avg > 0 && m_us * 2 < avg {
                eco_low = true;
                out.push(format!(
                    "ÉCONOMIE FAIBLE : ton revenu de masse ({m_us}/s) vaut {} % de la moyenne des IA ennemies ; \
tu te fais distancer, la force militaire suivra. Conseil : levier eco (extracteurs, ingénieurs, tech), pas de frappe hasardeuse.",
                    100 * m_us / avg
                ));
            }
        }
        if lost5 >= 5 || (lost >= 10 && lost * 10 >= built * 6) {
            let mut t = format!(
                "INGÉNIEURS PERDUS À RÉPÉTITION : {lost} perdus sur {built} construits ({lost5} dans les 5 dernières minutes), {eng_us} en vie. \
Ils meurent probablement en construisant hors de ta base ou sous le feu : "
            );
            t.push_str(if eco_low {
                "avec une économie déjà faible, c'est vital. Conseil : levier eco et ordre defendre sur ta base pour les protéger, extracteurs proches de la base d'abord."
            } else {
                "conseil : ordre defendre sur ta base et construire à l'abri sous défenses."
            });
            out.push(t);
        }
        // Écart aérien : l'air ennemi vu est un minimum (partie game_28239085 : 2-10 avions contre 16-30
        // réels, aucun « focus air » posé).
        let team_air: Vec<&Value> = self
            .armies
            .iter()
            .filter(|f| {
                let i = f["i"].as_i64().unwrap_or(-1);
                (i == me || allies.contains(&i)) && f["dead"] != true
            })
            .collect();
        let ours_air: i64 = team_air.iter().map(|f| ival(f, "air")).sum();
        let lost_air5: i64 = team_air
            .iter()
            .map(|f| f.get("built").map(|b| ival(b, "air_lost5")).unwrap_or(0))
            .sum();
        // Part vue de l'air mesurée par le sim (`share.air`) ; absente (vieux mod) : marge fixe.
        let air_share = self
            .team_intel(me, allies)
            .and_then(|t| t["share"]["air"].as_f64())
            .map(|p| p.max(AIR_SHARE_FLOOR));
        let seen_air: i64 = self
            .team_intel(me, allies)
            .and_then(|t| t["enemies"].as_array())
            .map(|v| v.iter().map(|o| ival(o, "air")).sum())
            .unwrap_or(0);
        let focus_air = self
            .intel
            .iter()
            .find(|t| t["army"] == me)
            .is_some_and(|t| t["levers"]["focus"].as_str() == Some("air"));
        if secs >= AIR_GAP_FROM_SECS && !focus_air {
            if let Some(t) = air_gap_finding(ours_air, seen_air, air_share, lost_air5) {
                out.push(t);
            }
        }
        let mut team = allies.to_vec();
        team.push(me);
        if let Some(l) = self.trade.trade(&team).as_ref().and_then(trade::trade_line) {
            out.push(l);
        }
        if let Some((target, n, total)) = self
            .order_log
            .get(&me)
            .and_then(|o| trade::dominant_target(o, Instant::now()))
        {
            out.push(trade::diversity_line(&target, n, total));
        }
        out
    }

    fn describe_levers(&self, me: i64) -> String {
        let Some(lv) = self
            .intel
            .iter()
            .find(|t| t["army"] == me)
            .map(|t| &t["levers"])
        else {
            return String::new();
        };
        let mut parts = Vec::new();
        match (lv["order_cd"].as_i64(), lv["orders"].as_i64()) {
            (Some(cd), _) => parts.push(format!(
                "aucun ordre de combat disponible avant {cd} s (outil ordre retiré)"
            )),
            (None, Some(n)) => parts.push(format!("{n} ordre(s) de combat disponible(s)")),
            (None, None) => parts.push("ordre de combat possible maintenant".to_string()),
        }
        if let Some(h) = lv["hold_s"].as_i64() {
            parts.push(format!(
                "ton groupe d'attaque est déjà en garde encore {h} s (dernier ordre défendre/tenir) : n'en redonne pas"
            ));
        }
        if let Some(n) = lv["free_force"].as_i64() {
            if n < MIN_FREE_FORCE {
                parts.push(format!(
                    "aucune force libre pour un ordre ({n} unité(s) terrestre(s) libre(s), il en faut 4 pour défendre, 6 pour frapper ou tenir) : outil ordre retiré"
                ));
            } else if n < 6 {
                parts.push(format!(
                    "{n} unités terrestres libres : défendre possible, frapper et tenir exigent 6"
                ));
            }
        }
        if self
            .no_force
            .get(&me)
            .is_some_and(|t| t.elapsed() < NO_FORCE_PAUSE)
        {
            parts.push(
                "aucune force libre pour un ordre (refus récent du jeu, outil ordre retiré)"
                    .to_string(),
            );
        }
        if let Some(f) = lv["focus"].as_str() {
            parts.push(format!(
                "production orientée « {f} » encore {} s",
                ival(lv, "focus_s")
            ));
        }
        if lv["research_cd"].as_i64().is_some() {
            parts.push(format!(
                "recherche de PV déjà demandée, la suivante dans {} s",
                ival(lv, "research_cd")
            ));
        }
        if let Some(p) = lv["phase"].as_str() {
            parts.push(format!("posture {p} encore {} s", ival(lv, "phase_s")));
        }
        if let Some(d) = lv["dlai_phase"].as_str() {
            let age = lv["dlai_phase_age_s"].as_i64();
            let by = if lv["phase"].as_str().is_some() {
                "imposée par toi"
            } else {
                "choisie par le diagnostic de ton pilote DLAI"
            };
            parts.push(match age {
                Some(a) => format!("phase DLAI {d} depuis {a} s, {by}"),
                None => format!("phase DLAI {d}, {by}"),
            });
        }
        if lv["acu_push_s"].as_i64().is_some() {
            parts.push(format!(
                "ACU autorisé à avancer encore {} s",
                ival(lv, "acu_push_s")
            ));
        }
        match lv["scouts"].as_i64() {
            Some(0) => parts.push("aucune unité d'éclairage libre (outil eclaireur retiré)".to_string()),
            Some(n) => parts.push(format!("{n} unité(s) d'éclairage libre(s) (outil eclaireur)")),
            None => {}
        }
        if lv["eco_s"].as_i64().is_some() {
            parts.push(format!(
                "priorité économie encore {} s",
                ival(lv, "eco_s")
            ));
        }
        if let Some(m) = lv.get("give_max").filter(|m| m.is_object()) {
            let mut p = format!(
                "don possible au plus : {} de masse, {} d'énergie",
                ival(m, "mass"),
                ival(m, "energy")
            );
            if m.get("rp").is_some() {
                p.push_str(&format!(", {} points de recherche", ival(m, "rp")));
            }
            parts.push(format!(
                "{p} (annonce le montant que tu donnes vraiment, jamais plus)"
            ));
        }
        for g in lv["gift_cd"].as_array().into_iter().flatten() {
            let res = match g["res"].as_str() {
                Some("mass") => "masse",
                Some("energy") => "énergie",
                _ => "points de recherche",
            };
            let to = self.nick(ival(g, "to"));
            parts.push(format!(
                "don de {res} à {to} impossible avant {} s (ne le promets pas)",
                ival(g, "s")
            ));
        }
        if let Some(g) = self.describe_groups(me) {
            parts.push(g);
        }
        let left = self.posture_lock_s(me);
        if left > 0 {
            if let Some((p, _)) = self.posture_at.get(&me) {
                parts.push(format!(
                    "tu ne peux pas changer de posture ({p}) avant {left} s : garde le cap, n'appelle pas l'outil posture"
                ));
            }
        }
        format!("Tes leviers : {}.\n", parts.join(" ; "))
    }

    /// Relevé de renseignement de notre équipe (fourni par une IA de l'équipe).
    fn team_intel(&self, me: i64, allies: &[i64]) -> Option<&Value> {
        let team: Vec<i64> = std::iter::once(me).chain(allies.iter().copied()).collect();
        self.intel
            .iter()
            .find(|t| t["army"].as_i64().is_some_and(|a| team.contains(&a)))
    }

    /// Ennemis vus par notre équipe (vue, radar, sonar), par zone et près de nos bases.
    fn describe_intel(&self, me: i64, allies: &[i64]) -> String {
        let Some(intel) = self.team_intel(me, allies) else {
            return String::new();
        };
        let nick_of = |i: i64| {
            self.army(|a| a["i"] == i)
                .and_then(|a| a["nick"].as_str())
                .unwrap_or("?")
                .to_string()
        };
        let mut s = String::from(
            "Ennemis repérés par notre équipe (vue, radar, sonar), carte en 3x3 (NO, N, NE, O, C, E, SO, S, SE) : \
unités mobiles vues depuis moins de 30 s (à leur dernière position connue) et bâtiments connus. \
Chaque zone porte l'âge de sa dernière confirmation ; une zone PÉRIMÉE n'est plus à frapper (le pont refuse). \
Évolution = unités mobiles en plus ou en moins sur les 15 dernières secondes :\n",
        );
        let zones = intel["zones"].as_array().cloned().unwrap_or_default();
        if zones.is_empty() {
            s.push_str("- aucun ennemi repéré en ce moment\n");
        }
        for z in &zones {
            let mut parts = Vec::new();
            for (k, label) in [
                ("land", "terre"),
                ("air", "air"),
                ("naval", "mer"),
                ("exp", "exp"),
                ("eng", "ing"),
                ("struct", "bât"),
            ] {
                let n = z[k].as_i64().unwrap_or(0);
                if n > 0 {
                    parts.push(format!("{label} {n}"));
                }
            }
            let what = if parts.is_empty() {
                "plus rien de visible".to_string()
            } else {
                parts.join(", ")
            };
            let zname = z["z"].as_str().unwrap_or("?");
            let note = self.sight_of(me).map(|sg| sg.zone_note(zname)).unwrap_or_default();
            s.push_str(&format!(
                "- zone {zname} : {what}{}{note}\n",
                trend(z["d"].as_i64().unwrap_or(0))
            ));
        }
        s.push_str(&describe_estimate(intel));
        if let Some(near) = intel["near"].as_array() {
            for b in near {
                let n = b["n"].as_i64().unwrap_or(0);
                let d = b["d"].as_i64().unwrap_or(0);
                if n > 0 || d != 0 {
                    s.push_str(&format!(
                        "- MENACE près de la base de {} (zone {}) : {n} unité(s) mobile(s) ennemie(s){}\n",
                        nick_of(b["army"].as_i64().unwrap_or(-1)),
                        b["zone"].as_str().unwrap_or("?"),
                        trend(d)
                    ));
                }
            }
        }
        s
    }

    /// Nos groupes de combat par zone et, si plusieurs points clés sont menacés, le tableau
    /// d'arbitrage risque/récompense (calculé par le pont, sans LLM).
    fn describe_arbitrage(&self, me: i64, allies: &[i64]) -> String {
        let Some(t) = self.team_intel(me, allies) else {
            return String::new();
        };
        let team = t["poi"]["team"].as_array().cloned().unwrap_or_default();
        let forces = t["forces"].as_array().cloned().unwrap_or_default();
        let who = |o: i64| {
            if o == me {
                "toi".to_string()
            } else {
                self.nick(o)
            }
        };
        arbitrage(&team, &forces, who)
    }

    /// Points clés de l'équipe (ACU, expérimentaux, bases…) avec leur danger, et cibles ennemies connues.
    /// Blobs ennemis : gros rassemblements d'unités mobiles, déjà marqués sur la carte par le sim.
    fn describe_blobs(&self, me: i64, allies: &[i64]) -> String {
        let Some(blobs) = self
            .team_intel(me, allies)
            .and_then(|t| t["blobs"].as_array().cloned())
            .filter(|b| !b.is_empty())
        else {
            return String::new();
        };
        let mut s = String::from(
            "Blobs ennemis (gros rassemblements d'unités mobiles, les plus dangereux ; déjà marqués sur la carte, \
le marqueur suit leur centre) :\n",
        );
        for b in &blobs {
            let mut kinds = Vec::new();
            for (k, lab) in [
                ("land", "terre"),
                ("air", "air"),
                ("naval", "mer"),
                ("exp", "exp"),
            ] {
                if ival(b, k) > 0 {
                    kinds.push(format!("{lab} {}", ival(b, k)));
                }
            }
            let mut line = format!(
                "- blob {} : zone {} ({}, {}), {} unité(s) ({}), ≈{} de masse",
                ival(b, "id"),
                b["zone"].as_str().unwrap_or("?"),
                ival(b, "x"),
                ival(b, "z"),
                ival(b, "n"),
                kinds.join(", "),
                ival(b, "m")
            );
            match b["to"].as_str() {
                Some(to) => line.push_str(&format!(
                    ", EN MARCHE à ~{} /s, dans 30 s vers zone {to} ({}, {})",
                    b["v"].as_f64().unwrap_or(0.0),
                    ival(b, "tx"),
                    ival(b, "tz")
                )),
                None => line.push_str(", immobile (se masse)"),
            }
            if let Some(sg) = self.sight_of(me) {
                line.push_str(&sg.blob_note(ival(b, "id")));
            }
            s.push_str(&line);
            s.push('\n');
            s.push_str(&describe_projection(b));
        }
        s
    }

    /// `full` : tous les points clés et les cibles ennemies ; sinon seulement les ACU, Centres,
    /// SACU et expérimentaux (le reste est dans l'arbitrage s'il est menacé).
    fn describe_poi(&self, me: i64, allies: &[i64], full: bool) -> String {
        let Some(poi) = self.team_intel(me, allies).map(|t| &t["poi"]) else {
            return String::new();
        };
        let who = |o: i64| {
            if o == me {
                "toi".to_string()
            } else {
                self.army(|a| a["i"] == o)
                    .and_then(|a| a["nick"].as_str())
                    .unwrap_or("un joueur")
                    .to_string()
            }
        };
        let mut s = String::new();
        // ACU détruits : un ACU absent de l'état est mort
        for i in std::iter::once(me).chain(allies.iter().copied()) {
            if let Some(a) = self.army(|a| a["i"] == i) {
                if a["dead"] != true && a["acu"].as_i64() == Some(0) {
                    s.push_str(&format!(
                        "- ACU de {} : DÉTRUIT (plus aucun ACU en vie)\n",
                        who(i)
                    ));
                }
            }
        }
        // points clés semblables (même type, même joueur, même zone) regroupés en une ligne
        let team: Vec<Value> = poi["team"].as_array().cloned().unwrap_or_default();
        let mut groups: Vec<Vec<&Value>> = Vec::new();
        for e in &team {
            let k = e["k"].as_str().unwrap_or("");
            if !full && !matches!(k, "acu" | "centre" | "sacu" | "exp") {
                continue;
            }
            let key = |v: &Value| (v["k"].clone(), v["o"].clone(), v["zone"].clone());
            match groups
                .iter_mut()
                .find(|g| !matches!(k, "acu" | "centre" | "base") && key(g[0]) == key(e))
            {
                Some(g) => g.push(e),
                None => groups.push(vec![e]),
            }
        }
        let shown = groups.len().min(POI_MAX);
        for g in groups.iter().take(POI_MAX) {
            if g.len() > 1 {
                s.push_str(&poi_group_line(g, &who));
                continue;
            }
            let e = g[0];
            let d = &e["danger"];
            let lvl = d["lvl"].as_u64().unwrap_or(0) as usize;
            let k = e["k"].as_str().unwrap_or("");
            let label = match k {
                "acu" => "ACU (commandant)".to_string(),
                "sacu" => "SACU (sous-commandant)".into(),
                "exp" => "expérimental".into(),
                "smd" => "défense antimissile".into(),
                "sml" => "lance-missile nucléaire".into(),
                "centre" => "Centre logistique".into(),
                "relais" => "relais logistique".into(),
                "base" => "base de départ".into(),
                "poste" => format!(
                    "poste avancé ({} usines)",
                    e["usines"].as_i64().unwrap_or(0)
                ),
                other => other.into(),
            };
            let mut line = format!(
                "- {label} de {} : zone {} ({}, {})",
                who(e["o"].as_i64().unwrap_or(-1)),
                e["zone"].as_str().unwrap_or("?"),
                e["x"].as_i64().unwrap_or(0),
                e["z"].as_i64().unwrap_or(0)
            );
            if let Some(hp) = e["hp"].as_i64() {
                line.push_str(&format!(", santé {hp} %"));
            }
            if let Some(r) = e["res"].as_i64() {
                line.push_str(&format!(", ravitaillement {r} %"));
                if r < DRY {
                    line.push_str(" (À SEC : ne peut ni se replier ni rejoindre seul)");
                } else if r < CRITICAL {
                    line.push_str(" (CRITIQUE : se retirer vers un relais maintenant)");
                }
            }
            line.push_str(&format!(", danger {}", DANGER[lvl.min(4)]));
            let n = d["n"].as_i64().unwrap_or(0);
            if n > 0 {
                let mut kinds: Vec<String> = Vec::new();
                for (key, lab) in [
                    ("land", "terre"),
                    ("air", "air"),
                    ("naval", "mer"),
                    ("exp", "exp"),
                    ("struct", "défenses"),
                    ("eng", "ing"),
                ] {
                    if let Some(c) = d["k"][key].as_i64().filter(|c| *c > 0) {
                        kinds.push(format!("{lab} {c}"));
                    }
                }
                line.push_str(&format!(
                    " : {n} ennemi(s) à portée de tir ({}, ≈{} de masse)",
                    kinds.join(", "),
                    d["m"].as_i64().unwrap_or(0)
                ));
            }
            let an = d["an"].as_i64().unwrap_or(0);
            if an > 0 {
                line.push_str(&format!(
                    "{} {an} ennemi(s) vus qui se rapprochent, à portée en moins de 60 s (≈{} de masse, le premier dans ~{} s)",
                    if n > 0 { " ;" } else { " :" },
                    d["am"].as_i64().unwrap_or(0),
                    d["eta"].as_i64().unwrap_or(0)
                ));
            }
            let rn = d["rn"].as_i64().unwrap_or(0);
            if rn > 0 {
                line.push_str(&format!(
                    " ; risque seulement : {rn} ennemi(s) à moins de 60 s qui ne se rapprochent pas ou ne sont plus vus (≈{} de masse)",
                    d["rm"].as_i64().unwrap_or(0)
                ));
            }
            s.push_str(&line);
            s.push('\n');
        }
        if groups.len() > shown {
            s.push_str(&format!(
                "- (et {} autre(s) groupe(s) de points clés, moins importants)\n",
                groups.len() - shown
            ));
        }
        let enemy = if full {
            poi["enemy"].as_array().cloned().unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut out = String::new();
        if !s.is_empty() {
            out.push_str(&format!(
                "Points clés de notre équipe (position exacte x, z sur une carte de {} x {}, x vers l'est, z vers le sud ; \
danger = ennemis vus à portée de tir ou qui s'en rapprochent, de nul à critique ; un RISQUE (ennemis proches \
immobiles, qui s'éloignent ou plus vus) n'est pas un danger : ne le présente pas comme une attaque imminente) :\n{s}",
                poi["w"].as_i64().unwrap_or(0),
                poi["h"].as_i64().unwrap_or(0)
            ));
        }
        if !enemy.is_empty() {
            out.push_str("Cibles ennemies connues (gardées même sous le brouillard, à leur dernière position vue) :\n");
            let mut eg: Vec<(&Value, usize)> = Vec::new();
            for e in &enemy {
                let key = |v: &Value| (v["k"].clone(), v["o"].clone(), v["zone"].clone());
                match eg.iter_mut().find(|(f, _)| key(f) == key(e)) {
                    Some((_, n)) => *n += 1,
                    None => eg.push((e, 1)),
                }
            }
            let more = eg.len().saturating_sub(ENEMY_POI_MAX);
            for (e, count) in eg.into_iter().take(ENEMY_POI_MAX) {
                let k = e["k"].as_str().unwrap_or("");
                let label = match k {
                    "acu" => "ACU ennemi",
                    "exp" => "expérimental ennemi",
                    "sml" => "lance-missile nucléaire ennemi",
                    "smd" => "défense antimissile ennemie",
                    "arty" => "artillerie stratégique ennemie",
                    "base" => "base ennemie",
                    other => other,
                };
                let mut line = format!(
                    "- {label} de {}{} : zone {} ({}, {})",
                    who(e["o"].as_i64().unwrap_or(-1)),
                    if count > 1 {
                        format!(" ×{count} (position du premier)")
                    } else {
                        String::new()
                    },
                    e["zone"].as_str().unwrap_or("?"),
                    e["x"].as_i64().unwrap_or(0),
                    e["z"].as_i64().unwrap_or(0)
                );
                if let Some(n) = e["usines"].as_i64() {
                    line.push_str(&format!(", {n} usine(s)"));
                }
                if let Some(age) = e["age"].as_i64().filter(|a| *a >= 10) {
                    line.push_str(&format!(", vu il y a {}", fmt_age(age)));
                }
                out.push_str(&line);
                out.push('\n');
            }
            if more > 0 {
                out.push_str(&format!("- (et {more} autre(s) cible(s) connue(s))\n"));
            }
        }
        out
    }

    /// Raison d'arrêt si un garde-fou de coût est atteint.
    fn over_limit(&self) -> Option<String> {
        let l = &self.cfg.limits;
        if let Some(b) = l.budget {
            if self.spent >= b {
                return Some(format!("budget atteint ({:.4} $ / {b} $)", self.spent));
            }
        }
        if let Some(m) = l.max_requests {
            if self.requests >= m {
                return Some(format!("nombre maximal de requêtes atteint ({m})"));
            }
        }
        None
    }

    /// Coût d'une réponse : celui annoncé par le serveur, sinon calculé avec les prix donnés.
    fn cost_of(&mut self, u: Option<llm::Usage>) -> Option<f64> {
        let u = u?;
        if let Some(c) = u.cost {
            return Some(c);
        }
        let l = &self.cfg.limits;
        match (l.price_in, l.price_out) {
            (Some(pi), Some(po)) => Some((u.input as f64 * pi + u.output as f64 * po) / 1e6),
            _ => None,
        }
    }

    fn ask_llm(&mut self, army: i64, mut ask: Ask) {
        if ask.scope == Scope::Alert {
            // alertes regroupées : un appel au plus par ALERT_LLM_GAP et par IA ; entre-temps les
            // signaux et marqueurs partent quand même, et l'alerte suivante reprend les précédentes
            let now = Instant::now();
            let nick = self.nick(army);
            let backlog = self.alert_backlog.entry(army).or_default();
            backlog.retain(|(t, _)| t.elapsed() < ALERT_BACKLOG_KEEP);
            if self
                .alert_llm_at
                .get(&army)
                .is_some_and(|t| t.elapsed() < ALERT_LLM_GAP)
            {
                println!("[veille] alerte de {nick} regroupée avec la suivante");
                backlog.push((now, ask.question));
                return;
            }
            if !backlog.is_empty() {
                let before: Vec<String> = backlog.drain(..).map(|(_, q)| q).collect();
                ask.question = format!(
                    "{}\nAlertes précédentes regroupées (moins récentes) :\n- {}",
                    ask.question,
                    before.join("\n- ")
                );
            }
            self.alert_llm_at.insert(army, now);
        }
        if matches!(ask.scope, Scope::Signal | Scope::Feat)
            && !self.busy.contains_key(&army)
            && self.at_capacity()
        {
            println!("[llm] trop d'appels en cours : {} ignoré", self.nick(army));
            return;
        }
        if let Some(slot) = self.busy.get_mut(&army) {
            // l'IA réfléchit déjà : on garde seulement la dernière question (une alerte ne remplace pas un joueur)
            if ask.scope == Scope::Request || slot.is_none() {
                *slot = Some(ask);
            }
            return;
        }
        if let Some(why) = self.over_limit() {
            println!("[llm] {why} : le LLM n'est plus consulté");
            if ask.scope == Scope::Request && !ask.internal {
                self.say(
                    army,
                    "(j'ai épuisé mon budget de réflexion pour cette session)",
                    None,
                );
            }
            return;
        }
        self.busy.insert(army, None);
        self.requests += 1;
        let nick = self.nick(army);
        if ask.urgent {
            println!("[llm] URGENCE de {} : réponse immédiate", ask.from);
        }
        let history = self.render_history(army);
        // base de connaissances : seulement ce qui touche le message d'un joueur
        let extracts = match (&self.kb, ask.scope) {
            (Some(kb), Scope::Request) => {
                let hits = kb.search(&ask.question);
                if !hits.is_empty() {
                    let titles: Vec<&str> = hits.iter().map(|h| h.title.as_str()).collect();
                    println!(
                        "[base] {} extrait(s) pour {nick} : {}",
                        hits.len(),
                        titles.join(", ")
                    );
                }
                kb::render(&hits)
            }
            _ => String::new(),
        };
        let message = match ask.scope {
            Scope::Request if ask.urgent => format!(
                "Message URGENT de {} : {}\nURGENCE : ce joueur a besoin d'aide tout de suite. Réponds en UNE phrase \
et agis immédiatement avec tes leviers (un ordre en priorité), sans poser de question.",
                ask.from, ask.question
            ),
            Scope::Request if ask.internal => format!(
                "CONSIGNE de ton allié IA {} (canal interne, pas un joueur) : {}\nExécute-la avec tes leviers si elle est \
raisonnable au vu de TON état ; sinon ignore-la. Si tu parles (outil dire), une phrase pour ton allié, sans question.",
                ask.from, ask.question
            ),
            Scope::Request => format!("Message de {} : {}", ask.from, ask.question),
            Scope::Alert | Scope::Review | Scope::Signal | Scope::Feat => ask.question.clone(),
        };
        let persona = self
            .army(|a| a["i"] == army)
            .and_then(|a| a["pers"].as_i64())
            .and_then(tts::character)
            .filter(|_| cfg!(feature = "tts"))
            .and_then(|(name, _)| persona_tone(name))
            .map(|(name, tone)| format!(" Ton pilote M28 t'a donné le personnage de {name} : parle avec son ton ({tone}), \
sans nuire à la clarté ni aux règles."))
            .unwrap_or_default();
        let ai_kind = self.ai_kind(army);
        let ask_internal = ask.internal;
        let ask_team = ask.team;
        let team_section = if ask.team {
            format!("{}\n", self.describe_team(army))
        } else {
            String::new()
        };
        let user_content = format!(
            "Tu es {nick}.{persona}\n{}\n{team_section}Derniers messages du chat (heure de jeu ; les chiffres des messages d'IA sont masqués : \
ils sont périmés, ne cite que les chiffres de l'état actuel ci-dessus) :\n{}\n\n{extracts}{}{}\n\n{message}",
            self.describe_state(army, ask.scope),
            history,
            match levers::pilot_note(&ai_kind) {
                "" => String::new(),
                n => format!("\n\n{n}"),
            },
            if self.cfg.tools && ask.team {
                format!("{}\n{}\n{}", levers::DIRE_RULE, levers::help_tools(ask.scope), levers::TEAM_RULE)
            } else if self.cfg.tools {
                format!("{}\n{}", levers::DIRE_RULE, levers::help_tools(ask.scope))
            } else {
                levers::help(ask.scope).to_string()
            }
        );
        // réflexion dynamique : seulement quand personne n'attend la réponse, et pas à chaque point
        let think = ask.scope == Scope::Review && self.think_next.remove(&army);
        let call = llm::Call {
            tools: if self.cfg.tools {
                // plus d'ordre disponible pour l'instant : l'outil est retiré (pas de refus à dire)
                let no_order = self
                    .intel
                    .iter()
                    .find(|t| t["army"] == army)
                    .is_some_and(|t| t["levers"]["order_cd"].is_i64())
                    // aucune force libre (DLAI refuse sous 4 unités libres, game_28237596 : 5 frappes sur 7 refusées)
                    || self
                        .intel
                        .iter()
                        .find(|t| t["army"] == army)
                        .and_then(|t| t["levers"]["free_force"].as_i64())
                        .is_some_and(|n| n < MIN_FREE_FORCE)
                    || self
                        .no_force
                        .get(&army)
                        .is_some_and(|t| t.elapsed() < NO_FORCE_PAUSE);
                let duo = self.ai_team(army).len() >= 2;
                let team_ais = if ask_team { self.team_ais(army) } else { Vec::new() };
                // point d'équipe : un outil reste si UNE IA de l'équipe peut s'en servir
                let team_kinds: Vec<String> = team_ais.iter().map(|i| self.ai_kind(*i)).collect();
                let usable = |tool: &str| {
                    if ask_team {
                        team_kinds.iter().any(|k| levers::tool_allowed(k, tool))
                    } else {
                        levers::tool_allowed(&ai_kind, tool)
                    }
                };
                // aucune unité d'éclairage libre : l'outil est retiré
                let no_scout = self
                    .intel
                    .iter()
                    .find(|t| t["army"] == army)
                    .is_some_and(|t| t["levers"]["scouts"].as_i64() == Some(0));
                let nicks: Vec<String> = team_ais.iter().map(|i| self.nick(*i)).collect();
                let tools = levers::tools(ask.scope);
                let tools = if ask_team { levers::with_ia(tools, &nicks) } else { tools };
                tools
                    .into_iter()
                    .filter(|t| !(ask_team && t["name"] == "consigne"))
                    .filter(|t| !(no_order && !ask_team && t["name"] == "ordre"))
                    .filter(|t| duo || t["name"] != "role")
                    .filter(|t| !(no_scout && t["name"] == "eclaireur"))
                    // repli : seulement si un groupe de l'IA est en déficit (faisabilité calculée par le pont)
                    .filter(|t| t["name"] != "attaque" || self.attack.get(&army).is_some_and(|a| !a.eligibles().is_empty()))
                    .filter(|t| t["name"] != "repli" || [&self.retreat, &self.retreat_air].iter().any(|m| m.get(&army).is_some_and(|r| !r.deficits().is_empty() || r.general_feasible())))
                    // pas de consigne en chaîne ; pas de don à un humain pour une consigne d'IA
                    .filter(|t| !(ask_internal && (t["name"] == "consigne" || t["name"] == "don")))
                    .filter(|t| duo || t["name"] != "consigne")
                    .filter(|t| usable(t["name"].as_str().unwrap_or("")))
                    .collect()
            } else {
                Vec::new()
            },
            think,
        };
        if self.cfg.pool.is_empty() {
            return;
        }
        let provider = pool::find(&self.cfg.pool, self.army(|a| a["i"] == army).and_then(|a| a["llm"].as_str()))
            .provider
            .clone();
        let tx = self.tx.clone();
        let model_label = pool::find(&self.cfg.pool, self.army(|a| a["i"] == army).and_then(|a| a["llm"].as_str()))
            .label
            .clone();
        println!(
            "[llm] {nick} [{model_label}] réfléchit…{}",
            match ask.scope {
                Scope::Alert => " (alerte automatique)",
                Scope::Review if think && ask_team => " (point d'équipe, avec réflexion)",
                Scope::Review if ask_team => " (point d'équipe)",
                Scope::Review if think => " (point stratégique, avec réflexion)",
                Scope::Review => " (point stratégique)",
                Scope::Signal => " (signal d'un joueur)",
                Scope::Feat => " (haut fait)",
                Scope::Request => "",
            }
        );
        // taille de chaque bloc du prompt (≈ 4 caractères par jeton) : où partent les jetons
        let state_len = self.describe_state(army, ask.scope).len();
        let tools_len: usize = call.tools.iter().map(|t| t.to_string().len()).sum();
        println!(
            "[jetons] prompt ≈{} : état {}, chat {}, base {}, consignes {}, outils {}, système {}",
            (llm::SYSTEM_PROMPT.len() + user_content.len() + tools_len) / 4,
            state_len / 4,
            history.len() / 4,
            extracts.len() / 4,
            (user_content
                .len()
                .saturating_sub(state_len + history.len() + extracts.len()))
                / 4,
            tools_len / 4,
            llm::SYSTEM_PROMPT.len() / 4
        );
        self.call_req.insert(army, self.requests);
        self.current.insert(army, ask);
        self.said.remove(&army);
        self.thought.remove(&army);
        thread::spawn(move || {
            llm::stream(
                &provider,
                llm::SYSTEM_PROMPT,
                &user_content,
                &call,
                |chunk| {
                    let _ = tx.send(Ev::Llm { army, chunk });
                },
            );
        });
    }

    /// Phrase du modèle : balises de leviers retirées et exécutées, le reste dit dans le chat.
    fn on_sentence(&mut self, army: i64, s: String) {
        let (text, tags) = levers::extract(&s);
        let nick = self.nick(army);
        let text = strip_own_name(&text, &nick);
        let quiet = text
            .trim_matches(|c: char| !c.is_alphanumeric())
            .eq_ignore_ascii_case("ras");
        let scope_now = self
            .current
            .get(&army)
            .map(|a| a.scope)
            .unwrap_or(Scope::Request);
        let review = scope_now == Scope::Review;
        let gives = tags
            .iter()
            .any(|t| t.trim_start().to_lowercase().starts_with("donner"));
        // le montant réel est annoncé par le jeu : le modèle n'en cite aucun
        let text = if promises_gift(&text) {
            drop_amounts(&text)
        } else {
            text
        };
        if promises_gift(&text) && !gives {
            if scope_now == Scope::Request {
                // la balise peut venir dans une phrase suivante : on attend la fin de la réponse
                println!("[llm] {nick} (promesse de don, en attente de sa balise) : {text}");
                self.promised.entry(army).or_default().push(text);
            } else {
                println!(
                    "[llm] {nick} (promesse de don retirée : aucun don possible ici) : {text}"
                );
            }
        } else if quiet {
            println!("[llm] {nick} : RAS");
        } else if review && !text.is_empty() {
            // point stratégique : on ne parle que s'il change quelque chose (voir fin de flux)
            println!("[llm] {nick} (point stratégique, en attente) : {text}");
            self.review_text.entry(army).or_default().push(text);
        } else if !text.is_empty() && *self.said.get(&army).unwrap_or(&0) >= MAX_SENTENCES {
            println!("[llm] {nick} (coupé, réponse trop longue) : {text}");
        } else if !text.is_empty() && scope_now != Scope::Request && self.repeats(army, &text) {
            println!("[llm] {nick} (coupé, déjà dit récemment) : {text}");
        } else if !text.is_empty() {
            *self.said.entry(army).or_default() += 1;
            self.recent_said
                .push_back((Instant::now(), army, text.clone()));
            self.mark_zones(army, &text);
            println!("[llm] {nick} : {text}");
            self.spoke.insert(army);
            self.say(army, text, None);
        }
        for tag in tags {
            self.apply_tag(army, &tag);
        }
    }

    /// Phrase trop proche (mots de 4 lettres et plus en commun ≥ 60 %) d'une phrase dite par la
    /// même IA dans les REPEAT_WINDOW dernières secondes.
    fn repeats(&mut self, army: i64, text: &str) -> bool {
        while self
            .recent_said
            .front()
            .is_some_and(|(t, _, _)| t.elapsed() > REPEAT_WINDOW)
        {
            self.recent_said.pop_front();
        }
        let words = |s: &str| -> HashSet<String> {
            s.to_lowercase()
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| w.chars().count() >= 4)
                .map(str::to_string)
                .collect()
        };
        let a = words(text);
        if a.len() < 3 {
            return false;
        }
        self.recent_said
            .iter()
            .filter(|(_, ai, _)| *ai == army)
            .any(|(_, _, prev)| {
                let b = words(prev);
                let common = a.intersection(&b).count() as f64;
                common / (a.len().min(b.len()).max(1) as f64) >= 0.6
            })
    }

    /// Levier demandé par le modèle (balise écrite ou appel d'outil converti) : vérifié puis envoyé.
    /// Levier d'un point d'équipe adressé à une autre IA que celle qui décide : vérifié avec les
    /// contraintes de l'IA visée (pilote, force libre, délai d'ordre), puis exécuté pour elle.
    fn apply_team_tool(&mut self, lead: i64, to: i64, tool: &str, tag: &str) {
        let to_nick = self.nick(to);
        let refuse = |me: &mut Self, why: String| {
            println!("[équipe] {to_nick} → {tag} : refusé ({why})");
            me.note(format!("(levier pour {to_nick} refusé par le pont : {why})"));
        };
        if !levers::tool_allowed(&self.ai_kind(to), tool) {
            return refuse(self, format!("le pilote de {to_nick} n'a pas ce levier"));
        }
        if tool == "ordre" {
            let lv = self.intel.iter().find(|t| t["army"] == to).map(|t| t["levers"].clone());
            let cd = lv.as_ref().and_then(|l| l["order_cd"].as_i64());
            let free = lv.as_ref().and_then(|l| l["free_force"].as_i64());
            if let Some(cd) = cd {
                return refuse(self, format!("aucun ordre avant {cd} s"));
            }
            if free.is_some_and(|n| n < MIN_FREE_FORCE) {
                return refuse(self, "aucune force libre pour un ordre".into());
            }
        }
        if tool == "eclaireur"
            && self
                .intel
                .iter()
                .find(|t| t["army"] == to)
                .is_some_and(|t| t["levers"]["scouts"].as_i64() == Some(0))
        {
            return refuse(self, "aucune unité d'éclairage libre".into());
        }
        println!("[équipe] {} ordonne à {to_nick} : {tag}", self.nick(lead));
        self.apply_tag_for(lead, to, tag);
    }

    fn apply_tag(&mut self, army: i64, tag: &str) {
        self.apply_tag_for(army, army, tag);
    }

    /// `ctx` = IA dont l'appel au LLM est en cours (la requête, le délai de parole) ; `army` = IA
    /// qui exécute le levier (la même, sauf ordre d'un point d'équipe).
    fn apply_tag_for(&mut self, ctx: i64, army: i64, tag: &str) {
        if let Some(arg) = tag.strip_prefix("role ") {
            self.apply_role(army, arg.trim());
            return;
        }
        let nick = self.nick(army);
        if let Some(arg) = tag.trim().strip_prefix("repli") {
            let arg = arg.trim().to_uppercase();
            // sans nom de groupe : repli général si la part en déficit le justifie, sinon le groupe le plus faible
            let res = if arg.is_empty() && self.retreat.get(&army).is_some_and(|t| t.general_feasible()) {
                self.start_general(army, "LLM")
            } else {
                self.start_retreat(army, (!arg.is_empty()).then_some(arg.as_str()), "LLM")
            };
            match res {
                Ok(_) => {
                    self.acted.insert(ctx);
                }
                Err(e) => {
                    eprintln!("[levier] {nick} : repli refusé : {e}");
                    self.note(format!("(levier de {nick} refusé par le pont : {e})"));
                }
            }
            return;
        }
        if let Some(arg) = tag.trim().strip_prefix("attaque") {
            let arg = arg.trim().to_uppercase();
            match self.start_attack(army, (!arg.is_empty()).then_some(arg.as_str()), "LLM") {
                Ok(_) => {
                    self.acted.insert(ctx);
                }
                Err(e) => {
                    eprintln!("[levier] {nick} : attaque refusée : {e}");
                    self.note(format!("(levier de {nick} refusé par le pont : {e})"));
                }
            }
            return;
        }
        if let Some(why) = self.team_duplicate(ctx, army, &tag.to_lowercase()) {
            println!("[levier] {nick} → {tag} : refusé ({why})");
            self.note(format!("(levier de {nick} refusé par le pont : {why})"));
            return;
        }
        if let Some(why) = self.role_conflict(army, &tag.to_lowercase()) {
            println!("[levier] {nick} → {tag} : refusé ({why})");
            self.note(format!("(levier de {nick} refusé par le pont : {why})"));
            return;
        }
        let (requester, scope) = self
            .current
            .get(&ctx)
            .map(|a| (a.requester, a.scope))
            .unwrap_or((None, Scope::Request));
        // joueurs humains alliés vivants : destinataires possibles d'un don
        let allies: Vec<i64> = self
            .army(|a| a["i"] == army)
            .and_then(|a| a["allies"].as_array())
            .map(|v| v.iter().filter_map(|x| x.as_i64()).collect())
            .unwrap_or_default();
        let players: Vec<(String, i64)> = self
            .armies
            .iter()
            .filter(|a| a["human"] == true && a["dead"] != true)
            .filter_map(|a| Some((a["nick"].as_str()?.to_string(), a["i"].as_i64()?)))
            .filter(|(_, i)| allies.contains(i))
            .collect();
        match levers::parse(tag, army, requester, scope, &players) {
            Ok(t) => {
                if let Some(why) = self.stale_strike(army, &t.action) {
                    println!("[vue] {nick} → {} : refusé ({why})", t.label);
                    self.note(format!("(levier de {nick} refusé par le pont : cible plus vue, {why})"));
                    return;
                }
                if let Some(why) = self.already_active(army, &t.action) {
                    println!("[levier] {nick} → {} : ignoré ({why})", t.label);
                    return;
                }
                if let Some(why) = self.posture_locked(army, &t.action) {
                    println!("[levier] {nick} → {} : refusé ({why})", t.label);
                    self.note(format!("(posture de {nick} refusée par le pont : {why})"));
                    return;
                }
                if let Some(v) = Self::posture_of(&t.action) {
                    // même posture renouvelée : le délai de 10 min court depuis le vrai changement
                    if self.posture_lock_s(army) == 0 || self.posture_at.get(&army).map(|p| &p.0) != Some(&v) {
                        self.posture_at.insert(army, (v, Instant::now()));
                    }
                }
                println!("[levier] {nick} → {}", t.label);
                self.acted.insert(ctx);
                self.team_order_mark(ctx, army, tag);
                if let Action::Lever { kind: "order", fields, .. } = &t.action {
                    // cible = zone, ou « blob N » / « base » (le verbe n'entre pas : frapper et
                    // défendre la même zone comptent ensemble)
                    let key = fields
                        .iter()
                        .find(|(f, _)| matches!(*f, "zone" | "blob" | "base"))
                        .map(|(f, v)| if *f == "zone" { format!("la zone {v}") } else { format!("le {f} {v}") });
                    if let Some(key) = key {
                        let log = self.order_log.entry(army).or_default();
                        log.push_back((Instant::now(), key));
                        while log.len() > 40 {
                            log.pop_front();
                        }
                    }
                }
                if matches!(&t.action, Action::Lever { kind: "give", .. }) {
                    // l'annonce passe avant le don, dont le jeu donne ensuite le montant réel
                    for p in self.promised.remove(&army).unwrap_or_default() {
                        *self.said.entry(army).or_default() += 1;
                        self.spoke.insert(army);
                        self.say(army, p, None);
                    }
                }
                self.queue(t.action, None);
            }
            Err(e) => {
                eprintln!("[levier] {nick} : balise [[{tag}]] refusée : {e}");
                self.note(format!("(levier de {nick} refusé par le pont : {e})"));
            }
        }
    }

    /// Cibles virtuelles (issue #114, étape A), observation seule : les blobs ennemis vus alimentent le
    /// registre de chaque armée (la vue d'équipe se calcule à la lecture, alliances dynamiques) ; une ligne `[cible]` par changement d'état. N'émet aucun ordre et ne touche
    /// ni les prompts ni le LLM. Un blob absent du relevé est « disparu » (pas forcément détruit : l'attribution
    /// des destructions viendra avec l'engagement des ressources).
    fn update_vtargets(&mut self) {
        if !self.live || self.cfg.mode == Mode::Listen {
            return;
        }
        let armies: Vec<i64> = self.intel.iter().filter_map(|t| t["army"].as_i64()).collect();
        for army in armies {
            let Some(t) = self.intel.iter().find(|t| t["army"] == army) else {
                continue;
            };
            let blobs = t["blobs"].as_array().cloned().unwrap_or_default();
            let reg = self.vtargets.army(army);
            let mut scan: Vec<vtarget::Obs> = blobs
                .iter()
                .map(|b| vtarget::blob_obs(ival(b, "id") as u32, b["x"].as_f64().unwrap_or(0.0), b["z"].as_f64().unwrap_or(0.0), b["m"].as_f64().unwrap_or(0.0)))
                .collect();
            for st in t["sites"].as_array().cloned().unwrap_or_default() {
                if let Some(o) = vtarget::site_obs(st["k"].as_str().unwrap_or(""), st["x"].as_f64().unwrap_or(0.0), st["z"].as_f64().unwrap_or(0.0), st["m"].as_f64().unwrap_or(0.0)) {
                    scan.push(o);
                }
            }
            scan.extend(reg.missing(&scan));
            for id in reg.observe(&scan) {
                if let Some(g) = reg.get(id) {
                    println!(
                        "[cible] armée {army} cible {id} {:?} ({:.0}, {:.0}) valeur {:.0} : {:?}",
                        g.kind, g.x, g.z, g.value, g.state
                    );
                }
            }
        }
        // marqueurs en jeu : une seule IA par alliance ACTUELLE (le plus petit numéro) les pose, les autres
        // retirent les leurs ; on ne renvoie que ce qui change
        let with_intel: Vec<i64> = self.intel.iter().filter_map(|t| t["army"].as_i64()).collect();
        for &army in &with_intel {
            let allies = allies_of(&self.armies, army);
            let owner = allies.iter().copied().filter(|a| with_intel.contains(a)).chain(std::iter::once(army)).min().unwrap_or(army);
            let want = if owner == army { vtarget::marks(&self.vtargets.team_view(army, &allies)) } else { Vec::new() };
            let known = self.vmarks_sent.get(&army);
            if known != Some(&want) && !(known.is_none() && want.is_empty()) {
                println!("[cible] marqueurs armée {army} : {} -> {} envoyés au sim", known.map_or(0, |k| k.len()), want.len());
                self.vmarks_sent.insert(army, want.clone());
                self.queue(Action::Marks { army, items: want }, None);
            } else if known.is_none() {
                self.vmarks_sent.insert(army, want);
            }
        }
    }

    /// Repli par groupe (issue #106) : met à jour le suivi de chaque IA à chaque relevé, termine les
    /// replis dont une condition de sortie est vraie, et, si le LLM échoue, replie sans lui avec les
    /// mêmes seuils. Journal : une ligne par transition, avec le rapport R et les seuils calculés.
    fn update_retreats(&mut self) {
        if !self.live || self.cfg.mode == Mode::Listen {
            return;
        }
        let now_s = self.game_tick as f64 / 10.0;
        let ais: Vec<i64> = self.intel.iter().filter_map(|t| t["army"].as_i64()).collect();
        for army in ais {
            if self.ai_kind(army) == "vanilla" {
                continue;
            }
            let Some(t) = self.intel.iter().find(|t| t["army"] == army) else {
                continue;
            };
            let (forces, power) = (retreat::parse_forces(t), retreat::parse_power(t));
            let mut team = allies_of(&self.armies, army);
            team.push(army);
            let (killed, lost) = self.trade.trade(&team).map_or((0, 0), |t| (t.killed, t.lost));
            let nick = self.nick(army);
            self.update_air_retreat(army, now_s, (&forces, power.clone()), (killed, lost));
            let atk_in = power.clone();
            let up = self.retreat.entry(army).or_default().update(now_s, &forces, power, killed, lost);
            self.update_attack(army, now_s, &forces, atk_in);
            self.note_deficit_entries(army, &up.entered);
            let tr = &self.retreat[&army];
            for id in &up.entered {
                if let Some(e) = tr.last.iter().find(|e| &e.id == id) {
                    println!(
                        "[repli] t={now_s:.0} {nick} groupe {id} en déficit : R {:.2} < seuil {:.2} (sortie {:.2}), {} unités contre ≈ {:.0} estimées uid={}",
                        e.ratio, e.th.enter, e.th.exit, e.land, e.est_n, tr.uid(id)
                    );
                }
            }
            for c in &up.changes {
                log_group_change(now_s, &nick, "", c);
            }
            for (id, free, blocked) in &up.stuck {
                println!("[repli] t={now_s:.0} {nick} groupe {id} non repliable : {} (uid={})", stuck_reason(*free, *blocked), self.retreat[&army].uid(id));
            }
            for id in &up.left {
                println!("[repli] t={now_s:.0} {nick} groupe {id} sorti du déficit uid={}", tr.uid(id));
            }
            for end in up.ends {
                println!("[repli] t={now_s:.0} {nick} groupe {} : fin ({}) uid={}", end.id, end.reason, self.retreat[&army].uid(&end.id));
                self.queue(
                    Action::Lever {
                        army,
                        kind: "retreat",
                        fields: vec![("mode", "end".into()), ("group", end.id)],
                    },
                    None,
                );
            }
            if let Some(why) = up.general_end {
                println!("[repli] t={now_s:.0} {nick} repli général : fin ({why})");
                self.queue(
                    Action::Lever { army, kind: "posture", fields: vec![("phase", "NORMAL".into()), ("minutes", "1".into())] },
                    None,
                );
                if self.ai_kind(army) == "m28" {
                    self.queue(
                        Action::Lever { army, kind: "eco", fields: vec![("mode", "normal".into()), ("minutes", "1".into())] },
                        None,
                    );
                    self.queue(
                        Action::Lever { army, kind: "focus", fields: vec![("focus", "none".into()), ("minutes", "1".into())] },
                        None,
                    );
                }
            }
            let failing = self.llm_fail.get(&army).is_some_and(|t| t.elapsed() < LLM_FAIL_WINDOW)
                || self.rate_until.is_some_and(|t| Instant::now() < t);
            if failing {
                let tr = &self.retreat[&army];
                if tr.general_feasible() {
                    let _ = self.start_general(army, "sans LLM");
                } else {
                    for id in tr.auto_candidates() {
                        let _ = self.start_retreat(army, Some(&id), "sans LLM");
                    }
                }
            }
            self.maintain_general(army);
            self.maintain_refuge(army);
        }
    }

    /// Refuge de l'ACU (safety.rs) : le pont le choisit, le sim ne fait que le poser sur l'IA (`brain.WAFL_Refuge`),
    /// le Coop Patch le lit et retombe sur la base la plus proche s'il est absent ou périmé. Réémis quand il change
    /// ou toutes les `REFUGE_RENEW` ; retiré (`clear`) quand l'ACU n'a plus besoin de bouger.
    fn maintain_refuge(&mut self, army: i64) {
        if self.ai_kind(army) != "m28" {
            return;
        }
        let team = self.intel.iter().find(|t| t["army"] == army).and_then(|t| t["poi"]["team"].as_array().cloned()).unwrap_or_default();
        let cur = self.refuge.get(&army).copied();
        match safety::plan(&team, army, ACU_SPEED, cur.map(|c| c.0)) {
            Some((r, x, z)) => {
                if cur.is_none_or(|(id, at)| id != r.id || at.elapsed() >= REFUGE_RENEW) {
                    println!("[refuge] IA {army} : refuge ({x:.0}, {z:.0}), sécurité {:.1}, à {:.0} s", r.safety, r.eta_s);
                    self.queue(
                        Action::Lever {
                            army,
                            kind: "refuge",
                            fields: vec![
                                ("x", format!("{x:.0}")),
                                ("z", format!("{z:.0}")),
                                ("safety", format!("{:.1}", r.safety)),
                                ("minutes", REFUGE_HOLD_MIN.into()),
                            ],
                        },
                        None,
                    );
                    self.refuge.insert(army, (r.id, Instant::now()));
                }
            }
            None => {
                if self.refuge.remove(&army).is_some() {
                    println!("[refuge] IA {army} : refuge retiré");
                    self.queue(Action::Lever { army, kind: "refuge", fields: vec![("clear", "1".into())] }, None);
                }
            }
        }
    }

    /// Attaque par groupe terrestre (issue #149) : mêmes groupes et mêmes seuils que le repli. L'état décide des
    /// fins ; le départ vient du LLM (outil attaque) ou, sans LLM, de l'éligibilité confirmée sur `CONFIRM` relevés.
    fn update_attack(&mut self, army: i64, now_s: f64, forces: &[retreat::ZoneForce], power: Option<retreat::Power>) {
        let Some(p) = power else { return };
        let nick = self.nick(army);
        let tr = &self.retreat[&army];
        let th = tr.last.first().map(|e| e.th).unwrap_or_else(|| retreat::thresholds(p.conf, 0.0, 0));
        let retreating: Vec<(f64, f64)> = tr.last.iter().filter(|e| e.deficit || e.active).map(|e| (e.x, e.z)).collect();
        let gs = retreat::groups(forces, &p);
        let ends = self.attack.entry(army).or_default().update(now_s, &gs, &p, th, &retreating);
        for end in ends {
            println!("[attaque] {nick} groupe {} : fin ({})", end.id, end.reason);
            self.queue(Action::Lever { army, kind: "attack", fields: vec![("mode", "end".into()), ("group", end.id)] }, None);
        }
        let failing = self.llm_fail.get(&army).is_some_and(|t| t.elapsed() < LLM_FAIL_WINDOW)
            || self.rate_until.is_some_and(|t| Instant::now() < t);
        if failing {
            for id in self.attack[&army].auto_candidates() {
                let _ = self.start_attack(army, Some(&id), "sans LLM");
            }
        }
    }

    /// Envoie un groupe terrestre attaquer (nom de groupe, ou le meilleur éligible). Err = raison du refus.
    fn start_attack(&mut self, army: i64, id: Option<&str>, via: &str) -> Result<(), String> {
        let now_s = self.game_tick as f64 / 10.0;
        let nick = self.nick(army);
        let tr = self.attack.get_mut(&army).ok_or("aucun groupe terrestre suivi")?;
        let e = tr.start(now_s, id)?;
        let cap = tr.cap_of(&e.id).unwrap_or(attack::CAP_MAX_S);
        let t = e.target.clone().ok_or("aucune cible")?;
        println!(
            "[attaque] {nick} groupe {} : attaque ({via}) vers {}, R {:.2} ≥ {:.2} contre ≈ {:.0} estimés, plafond {cap:.0} s",
            e.id, t.zone, t.ratio, e.engage, t.est.n
        );
        let fields = vec![
            ("mode", "start".into()),
            ("group", e.id),
            ("x", format!("{:.0}", e.x)),
            ("z", format!("{:.0}", e.z)),
            ("r", format!("{:.0}", e.r)),
            ("zone", t.zone),
            ("cap", format!("{cap:.0}")),
        ];
        self.queue(Action::Lever { army, kind: "attack", fields }, None);
        Ok(())
    }

    /// Un groupe qui entre en déficit appelle un point stratégique tout de suite : l'état déclenche,
    /// pas l'horloge du point périodique.
    fn note_deficit_entries(&mut self, army: i64, entered: &[String]) {
        let due = self.deficit_due.entry(army).or_default();
        for id in entered {
            if !due.contains(id) {
                due.push(id.clone());
            }
        }
    }

    /// Un point urgent dû n'est pas parti (LLM occupé, capacité) : une ligne par changement de groupes concernés,
    /// pour l'audit (`audit_repli`, évènement `urgent`). N'agit sur rien.
    fn note_urgent_skipped(&mut self, ai: i64, why: &str) {
        let due = self.deficits_due(ai);
        if due.is_empty() {
            self.urgent_skipped.remove(&ai);
        } else if self.urgent_skipped.get(&ai) != Some(&due) {
            println!("[repli] t={} {} point urgent sauté : {why} : {}", self.game_tick / 10, self.nick(ai), due.join(", "));
            self.urgent_skipped.insert(ai, due);
        }
    }

    /// Groupes de `ais` encore en déficit sans repli : purge les autres (sortis, détruits, repliés).
    fn deficits_due(&mut self, ai: i64) -> Vec<String> {
        let pending = self.deficit_due.get(&ai).cloned().unwrap_or_default();
        let trackers: Vec<&retreat::Tracker> = [self.retreat.get(&ai), self.retreat_air.get(&ai)].into_iter().flatten().collect();
        let keep = retreat::still_in_deficit(&pending, &trackers);
        self.deficit_due.insert(ai, keep.clone());
        keep
    }

    /// Repli des groupes aériens (issue #111) : mêmes transitions, journal et repli sans LLM que le sol.
    fn update_air_retreat(&mut self, army: i64, now_s: f64, (forces, power): (&[retreat::ZoneForce], Option<retreat::Power>), (killed, lost): (i64, i64)) {
        let nick = self.nick(army);
        let up = self.retreat_air.entry(army).or_insert_with(|| retreat::Tracker::new(true)).update(now_s, forces, power, killed, lost);
        self.note_deficit_entries(army, &up.entered);
        for id in &up.entered {
            if let Some(e) = self.retreat_air[&army].last.iter().find(|e| &e.id == id) {
                println!(
                    "[repli] t={now_s:.0} {nick} groupe aérien {id} en déficit : R {:.2} < seuil {:.2} (sortie {:.2}), {} unités contre ≈ {:.0} anti-air estimés uid={}",
                    e.ratio, e.th.enter, e.th.exit, e.land, e.est_n, self.retreat_air[&army].uid(id)
                );
            }
        }
        for c in &up.changes {
            log_group_change(now_s, &nick, "aérien ", c);
        }
        for (id, free, blocked) in &up.stuck {
            println!("[repli] t={now_s:.0} {nick} groupe aérien {id} non repliable : {} (uid={})", stuck_reason(*free, *blocked), self.retreat_air[&army].uid(id));
        }
        for id in &up.left {
            println!("[repli] t={now_s:.0} {nick} groupe aérien {id} sorti du déficit uid={}", self.retreat_air[&army].uid(id));
        }
        for end in up.ends {
            println!("[repli] t={now_s:.0} {nick} groupe aérien {} : fin ({}) uid={}", end.id, end.reason, self.retreat_air[&army].uid(&end.id));
            self.queue(Action::Lever { army, kind: "retreat", fields: vec![("mode", "end".into()), ("group", end.id)] }, None);
        }
        let failing = self.llm_fail.get(&army).is_some_and(|t| t.elapsed() < LLM_FAIL_WINDOW)
            || self.rate_until.is_some_and(|t| Instant::now() < t);
        if failing {
            for id in self.retreat_air[&army].auto_candidates() {
                let _ = self.start_retreat(army, Some(&id), "sans LLM");
            }
        }
    }

    /// Commence le repli d'un groupe de l'IA `army` (nom de groupe, ou le plus faible en déficit).
    /// Un nom « CHASSE-… » ou « FRAPPE-… » désigne un groupe aérien ; sans nom, le sol passe avant l'air.
    fn start_retreat(&mut self, army: i64, id: Option<&str>, via: &str) -> Result<(), String> {
        let now_s = self.game_tick as f64 / 10.0;
        let nick = self.nick(army);
        let has_deficit = |m: &HashMap<i64, retreat::Tracker>| m.get(&army).is_some_and(|t| !t.deficits().is_empty());
        let air = match id {
            Some(i) => {
                let u = i.to_uppercase();
                u.starts_with("CHASSE-") || u.starts_with("FRAPPE-")
            }
            None => !has_deficit(&self.retreat) && has_deficit(&self.retreat_air),
        };
        let map = if air { &mut self.retreat_air } else { &mut self.retreat };
        let tr = map.get_mut(&army).ok_or("aucun groupe suivi")?;
        let e = tr.start(now_s, id)?;
        let cap = tr.cap_of(&e.id).unwrap_or(retreat::CAP_MAX_S);
        println!(
            "[repli] t={now_s:.0} {nick} groupe {} : repli ({via}), R {:.2} < {:.2}, sortie à {:.2}, plafond {:.0} s, centre ({:.0}, {:.0}) rayon {:.0} uid={}",
            e.id, e.ratio, e.th.enter, e.th.exit, cap, e.x, e.z, e.r, tr.uid(&e.id)
        );
        let mut fields = vec![
            ("mode", "start".into()),
            ("group", e.id),
            ("x", format!("{:.0}", e.x)),
            ("z", format!("{:.0}", e.z)),
            ("r", format!("{:.0}", e.r)),
            ("cap", format!("{cap:.0}")),
        ];
        if air {
            fields.extend([("kind", "air".into()), ("role", e.role.into())]);
        }
        self.queue(Action::Lever { army, kind: "retreat", fields }, None);
        Ok(())
    }

    /// Repli général : tous les groupes en déficit se replient, la posture passe en tortue et la production
    /// en défense. Pas de durée : `maintain_general` renouvelle tant que l'état dure, et sa sortie les rétablit.
    fn start_general(&mut self, army: i64, via: &str) -> Result<(), String> {
        let now_s = self.game_tick as f64 / 10.0;
        let nick = self.nick(army);
        let tr = self.retreat.get_mut(&army).ok_or("aucun groupe terrestre suivi")?;
        tr.start_general(now_s)?;
        println!(
            "[repli] t={now_s:.0} {nick} repli général ({via}) : {:.0} % des unités en déficit, seuil d'entrée {:.0} %, de sortie {:.0} %",
            100.0 * tr.share,
            100.0 * tr.share_in,
            100.0 * tr.share_out
        );
        let ids: Vec<String> = tr.deficits().iter().map(|e| e.id.clone()).collect();
        for id in ids {
            let _ = self.start_retreat(army, Some(&id), via);
        }
        self.maintain_general(army);
        Ok(())
    }

    /// Tant que le repli général dure, repose tortue et production défense quand le sim n'a plus que quelques
    /// secondes de l'une ou l'autre (les leviers du sim ont une durée courte ; l'état, lui, n'en a pas).
    fn maintain_general(&mut self, army: i64) {
        if !self.retreat.get(&army).is_some_and(|t| t.general_active()) {
            return;
        }
        let lv = self.intel.iter().find(|t| t["army"] == army).map(|t| t["levers"].clone()).unwrap_or_default();
        let turtle = lv["phase"].as_str() == Some("TURTLE") && ival(&lv, "phase_s") > GENERAL_RENEW_S;
        let defence = lv["focus"].as_str() == Some("defence") && ival(&lv, "focus_s") > GENERAL_RENEW_S;
        if !turtle {
            self.queue(
                Action::Lever { army, kind: "posture", fields: vec![("phase", "TURTLE".into()), ("minutes", GENERAL_HOLD_MIN.into())] },
                None,
            );
        }
        // éco (garde) : seulement le drapeau d'alliés, sans TECH ; état posé ici, rétabli à la sortie
        if self.ai_kind(army) == "m28" && ival(&lv, "eco_s") <= GENERAL_RENEW_S {
            self.queue(
                Action::Lever { army, kind: "eco", fields: vec![("mode", "guard".into()), ("minutes", GENERAL_HOLD_MIN.into())] },
                None,
            );
        }
        if !defence && self.ai_kind(army) == "m28" {
            self.queue(
                Action::Lever { army, kind: "focus", fields: vec![("focus", "defence".into()), ("minutes", GENERAL_HOLD_MIN.into())] },
                None,
            );
        }
    }

    /// Groupes de l'IA pour « Tes leviers » : ceux en déficit (repli possible) et ceux en repli.
    fn describe_groups(&self, me: i64) -> Option<String> {
        let tr = self.retreat.get(&me)?;
        let mut parts = Vec::new();
        for e in self.attack.get(&me).map_or(&[][..], |a| &a.last[..]) {
            let Some(t) = &e.target else { continue };
            if let Some(ph) = e.phase {
                parts.push(format!("groupe {} ({} unités) attaque {} ({}) : il se termine tout seul", e.id, e.land, t.zone, ph.label()));
            } else if e.eligible {
                parts.push(format!(
                    "groupe {} ({} unités) PEUT ATTAQUER {} : R {:.2} ≥ seuil d'engagement {:.2} contre ≈ {:.0} ennemis estimés ; outil attaque possible",
                    e.id, e.land, t.zone, t.ratio, e.engage, t.est.n
                ));
            }
        }
        let air = self.retreat_air.get(&me).map_or(&[][..], |t| &t.last[..]);
        for e in tr.last.iter().chain(air) {
            if e.active {
                parts.push(format!(
                    "groupe {} ({} unités) en repli, R {:.2} (sortie à {:.2}) : il se termine tout seul",
                    e.id, e.land, e.ratio, e.th.exit
                ));
            } else if e.deficit {
                parts.push(format!(
                    "groupe {} ({} unités) EN DÉFICIT : R {:.2} sous le seuil {:.2} (R = force du groupe ÷ ennemi estimé ; sous 1, il perd) ; outil repli possible",
                    e.id, e.land, e.ratio, e.th.enter
                ));            } else if e.measured {
                parts.push(format!(
                    "groupe {} ({} unités) EN DÉFICIT : R {:.2} sous le seuil {:.2}, mais seulement {} unités libres (les autres sont en mission longue) : repli de ce groupe impossible{}",
                    e.id, e.land, e.ratio, e.th.enter, e.free,
                    if e.role.is_empty() { ", le repli général reste possible" } else { "" }
                ));
            }
        }
        if tr.general_active() {
            parts.push(format!(
                "repli général en cours (tortue + production défense, rétablies à la fin) : {:.0} % des unités en déficit, il se termine sous {:.0} %",
                100.0 * tr.share,
                100.0 * tr.share_out
            ));
        } else if tr.general_feasible() {
            parts.push(format!(
                "repli général possible : {:.0} % de tes unités terrestres sont en déficit (seuil {:.0} %) ; outil repli sans groupe = tous les groupes en déficit + tortue + production défense",
                100.0 * tr.share,
                100.0 * tr.share_in
            ));
        }
        (!parts.is_empty()).then(|| parts.join(" ; "))
    }

    /// Masse détruite par le camp de `army` (lui et ses alliés) et par l'adversaire (cumul des armées).
    fn kills_losses(&self, army: i64) -> (i64, i64) {
        let allies: Vec<i64> = self
            .army(|a| a["i"] == army)
            .and_then(|a| a["allies"].as_array())
            .map(|v| v.iter().filter_map(|x| x.as_i64()).collect())
            .unwrap_or_default();
        let (mut k, mut l) = (0, 0);
        for a in &self.armies {
            let (Some(i), Some(km)) = (a["i"].as_i64(), a["kmass"].as_i64()) else {
                continue;
            };
            if i == army || allies.contains(&i) {
                k += km;
            } else {
                l += km;
            }
        }
        (k, l)
    }

    /// Frappe vers une cible déjà frappée par une autre IA de l'équipe, décidée à part (autre
    /// requête) : refusée, sauf si cette frappe gagne ou pousse. Pas de délai : la condition est le K/D en
    /// masse du camp depuis le début de la frappe, ou sa poussée géographique (game_28239085 : 4 frappes sur la zone C, une par
    /// IA, sans regarder si la première réussissait). Les renforts d'une même décision (le point
    /// d'équipe répartit une attaque coordonnée) passent toujours. Seulement pour les décisions
    /// autonomes (point stratégique, alerte), jamais pour un joueur.
    fn team_duplicate(&self, ctx: i64, army: i64, tag: &str) -> Option<String> {
        let scope = self.current.get(&ctx).map(|a| a.scope)?;
        if !matches!(scope, Scope::Review | Scope::Alert) || !tag.starts_with("frapper ") {
            return None;
        }
        let target = tag.trim_start_matches("frapper ").trim();
        let team = self.ai_team(army);
        let this_req = self.call_req.get(&ctx).copied();
        let (kills, losses) = self.kills_losses(army);
        for (who, s) in &self.team_strikes {
            if *who == army || !team.contains(who) || s.target != target {
                continue;
            }
            if this_req == Some(s.req) {
                continue; // même décision : attaque coordonnée voulue
            }
            let (dk, dl) = ((kills - s.kills0).max(0), (losses - s.losses0).max(0));
            let who_nick = self.nick(*who);
            // poussée géographique : progression (en %) du barycentre de la force vers la cible
            // depuis l'ordre, mesurée par le sim (`levers.strike_push`)
            let push = self
                .intel
                .iter()
                .find(|t| t["army"] == *who)
                .and_then(|t| t["levers"]["strike_push"].as_i64());
            let fought = dk + dl >= JOIN_EVIDENCE;
            if fought && dk < dl {
                return Some(format!(
                    "la frappe de {who_nick} sur « {target} » perd (masse détruite {dk} contre {dl} perdue depuis son départ) : \
n'y envoie pas un renfort"
                ));
            }
            if !fought && !push.is_some_and(|p| p >= JOIN_PUSH) {
                return Some(format!(
                    "{who_nick} frappe déjà « {target} » sans combat mesuré ni progression ({}) : n'envoie pas un renfort à l'aveugle, \
choisis une autre cible ou un autre levier (ou attends que sa frappe avance ou engage)",
                    push.map_or("poussée inconnue".to_string(), |p| format!("poussée {p} %"))
                ));
            }
            // la frappe gagne (K/D ≥ 1) ou progresse sans combat : le renfort est permis
        }
        None
    }

    fn team_order_mark(&mut self, ctx: i64, army: i64, tag: &str) {
        let tag = tag.to_lowercase();
        let Some(target) = tag.strip_prefix("frapper ") else {
            return;
        };
        let target = target.trim().to_string();
        // renouvellement de la même frappe : on garde la référence de départ
        if self.team_strikes.get(&army).is_some_and(|s| s.target == target) {
            return;
        }
        let (kills0, losses0) = self.kills_losses(army);
        let req = self.call_req.get(&ctx).copied().unwrap_or(0);
        self.team_strikes.insert(army, StrikeTrack { target, req, kills0, losses0 });
    }

    /// Marqueur texte sur chaque zone citée (« zone N ») : ce qu'on y sait de l'ennemi.
    fn mark_zones(&mut self, army: i64, text: &str) {
        let zones = levers::zones_in(text);
        let team_zones: Vec<Value> = self
            .intel
            .iter()
            .find(|t| t["army"] == army)
            .and_then(|t| t["zones"].as_array().cloned())
            .unwrap_or_default();
        for z in zones.into_iter().take(2) {
            if self
                .marked
                .get(&(army, z))
                .is_some_and(|t| t.elapsed() < Duration::from_secs(60))
            {
                continue;
            }
            self.marked.insert((army, z), Instant::now());
            let label = match team_zones.iter().find(|t| t["z"] == z) {
                Some(t) => {
                    let mut parts = Vec::new();
                    for (k, l) in [
                        ("land", "terre"),
                        ("air", "air"),
                        ("naval", "mer"),
                        ("exp", "exp"),
                        ("struct", "bât"),
                    ] {
                        let n = ival(t, k);
                        if n > 0 {
                            parts.push(format!("{n} {l}"));
                        }
                    }
                    let d = ival(t, "d");
                    let tr = if d > 0 {
                        format!(" (+{d})")
                    } else if d < 0 {
                        format!(" ({d})")
                    } else {
                        String::new()
                    };
                    if parts.is_empty() {
                        format!("{z} : rien de vu")
                    } else {
                        format!("{z} : {}{tr}", parts.join(" "))
                    }
                }
                None => format!("{z} : rien de vu"),
            };
            self.queue(
                Action::Lever {
                    army,
                    kind: "mark",
                    fields: vec![("zone", z.to_string()), ("text", label)],
                },
                None,
            );
        }
    }

    /// Une orientation de production ou une posture identique est déjà en cours (plus d'1 min) :
    /// le point stratégique ne la renouvelle pas sans arrêt.
    fn already_active(&self, army: i64, action: &Action) -> Option<String> {
        let Action::Lever { kind, fields, .. } = action else {
            return None;
        };
        let lv = self
            .intel
            .iter()
            .find(|t| t["army"] == army)
            .map(|t| &t["levers"])?;
        let field = |k: &str| {
            fields
                .iter()
                .find(|(f, _)| *f == k)
                .map(|(_, v)| v.as_str())
        };
        let (cur, left) = match *kind {
            "focus" => (lv["focus"].as_str(), ival(lv, "focus_s")),
            "posture" => (lv["phase"].as_str(), ival(lv, "phase_s")),
            _ => return None,
        };
        let wanted = field(if *kind == "focus" { "focus" } else { "phase" })?;
        if *kind == "focus" && wanted == "none" && cur.is_none() {
            return Some("aucune orientation à annuler".into());
        }
        (cur == Some(wanted) && left > 60).then(|| format!("déjà en cours, encore {left} s"))
    }

    /// Secondes restantes avant qu'une IA puisse changer de posture (0 = libre).
    fn posture_lock_s(&self, army: i64) -> u64 {
        self.posture_at.get(&army).map_or(0, |(_, t)| {
            POSTURE_HYSTERESIS.saturating_sub(t.elapsed()).as_secs()
        })
    }

    /// Posture que l'action imposerait : un levier posture, ou « eco » (le jeu force alors TECH).
    fn posture_of(action: &Action) -> Option<String> {
        let Action::Lever { kind, fields, .. } = action else {
            return None;
        };
        let get = |k: &str| fields.iter().find(|(f, _)| *f == k).map(|(_, v)| v.clone());
        match *kind {
            "posture" => get("phase"),
            "eco" if !matches!(get("mode").as_deref(), Some("normal") | Some("guard")) => Some("TECH".into()),
            _ => None,
        }
    }

    /// Hystérésis : pas de posture différente dans les 10 min après la précédente.
    fn posture_locked(&self, army: i64, action: &Action) -> Option<String> {
        let wanted = Self::posture_of(action)?;
        let (cur, _) = self.posture_at.get(&army)?;
        let left = self.posture_lock_s(army);
        (left > 0 && *cur != wanted)
            .then(|| format!("posture {cur} gardée encore {left} s, aucun changement avant"))
    }

    /// Trop d'appels LLM en cours (ou serveur saturé) pour en lancer un automatique de plus.
    fn at_capacity(&self) -> bool {
        self.busy.len() >= self.cfg.parallel
            || self.rate_until.is_some_and(|t| Instant::now() < t)
    }

    /// Point stratégique autonome : une IA alliée libre revoit sa production et sa posture.
    /// Une équipe de plusieurs IA pilotées n'a QU'UN point : un seul appel décide pour toutes
    /// (renseignement partagé, partie game_28239085 : 4 IA décidaient la même chose en double).
    fn check_review(&mut self) {
        let Some(every) = self.cfg.alerts.review else {
            return;
        };
        let ais: Vec<i64> = self
            .intel
            .iter()
            .filter_map(|t| t["army"].as_i64())
            .collect();
        if self.at_capacity() {
            for ai in ais {
                self.note_urgent_skipped(ai, "capacité atteinte");
            }
            return;
        }
        for ai in ais {
            if self.busy.contains_key(&ai) {
                self.note_urgent_skipped(ai, "LLM occupé");
                continue;
            }
            // le premier point arrive un intervalle après le début du suivi
            let last = *self.review_at.entry(ai).or_insert_with(Instant::now);
            let due = self.deficits_due(ai);
            if last.elapsed() < every && due.is_empty() {
                continue;
            }
            let team = if self.cfg.tools { self.team_ais(ai) } else { vec![ai] };
            for i in &team {
                if let Some(v) = self.deficit_due.get_mut(i) {
                    v.clear();
                }
            }
            self.deficit_due.insert(ai, Vec::new());
            let team_mode = team.len() >= 2;
            let now = Instant::now();
            for i in &team {
                self.review_at.insert(*i, now);
            }
            self.review_at.insert(ai, now);
            let n = self.review_n.entry(ai).or_insert(0);
            if *n % REVIEW_THINK_EVERY == 0 {
                self.think_next.insert(ai);
            }
            *n += 1;
            let note = if due.is_empty() {
                String::new()
            } else {
                println!("[stratégie] déficit de {} : point urgent ({})", self.nick(ai), due.join(", "));
                println!("[repli] t={} {} point urgent émis : {}", self.game_tick / 10, self.nick(ai), due.join(", "));
                self.urgent_skipped.remove(&ai);
                format!(" Groupe(s) entré(s) en déficit : {}. Donne un ordre (frappe, défense ou repli) ou dis pourquoi tu n'en donnes pas.", due.join(", "))
            };
            let question = if team_mode {
                println!(
                    "[stratégie] point d'équipe décidé par {} pour {} IA",
                    self.nick(ai),
                    team.len()
                );
                "Fais le point stratégique de TOUTE ton équipe d'IA (liste ci-dessus) et répartis les ordres.".to_string() + &note
            } else {
                self.auto_roles(ai);
                println!("[stratégie] point périodique de {}", self.nick(ai));
                "Fais ton point stratégique.".to_string() + &note
            };
            self.ask_llm(
                ai,
                Ask {
                    from: "pont".into(),
                    question,
                    requester: None,
                    scope: Scope::Review,
                    urgent: false,
                    internal: false,
                    team: team_mode,
                },
            );
            return; // un seul appel par relevé
        }
    }

    /// IA de l'équipe de `me` (lui compris) à qui un ordre du pont peut s'adresser : vivantes,
    /// pilotées, avec au moins un outil utilisable.
    fn team_ais(&self, me: i64) -> Vec<i64> {
        self.ai_team(me)
            .into_iter()
            .filter(|i| {
                self.army(|a| a["i"] == *i && a["dead"] != true).is_some()
                    && self.ai_kind(*i) != "vanilla"
            })
            .collect()
    }

    /// IA de l'équipe de `lead` désignée par un pseudo (préfixe, sans casse), `lead` si vide.
    fn team_target(&self, lead: i64, name: &str) -> Option<i64> {
        let name = name.trim().to_lowercase();
        if name.is_empty() {
            return Some(lead);
        }
        self.team_ais(lead).into_iter().find(|&i| {
            let n = self.nick(i).to_lowercase();
            n == name || n.starts_with(&name) || name.starts_with(&n)
        })
    }

    /// Section de l'état d'un point d'équipe : chaque IA à piloter, son rôle et ses leviers.
    fn describe_team(&self, lead: i64) -> String {
        let team = self.team_ais(lead);
        let mut s = String::from("ÉQUIPE D'IA À PILOTER (tu décides pour chacune ; renseignement partagé) :\n");
        for i in team {
            let a = self.army(|a| a["i"] == i);
            let role = self
                .roles
                .get(&i)
                .filter(|(_, at, _)| at.elapsed() < ROLE_TTL)
                .map_or("rôle non fixé", |(r, _, _)| r.label());
            s.push_str(&format!(
                "### {}{} — pilote {}, {} ; terre {}, air {}, mer {}, ing {}\n{}\n",
                self.nick(i),
                if i == lead { " (toi)" } else { "" },
                self.ai_kind(i),
                role,
                a.map_or(0, |a| ival(a, "land")),
                a.map_or(0, |a| ival(a, "air")),
                a.map_or(0, |a| ival(a, "naval")),
                a.map_or(0, |a| ival(a, "eng")),
                self.describe_levers(i)
            ));
        }
        s
    }

    /// Menace qui grossit près d'une base alliée : l'IA qui la voit prévient, et peut défendre.
    /// Période d'envoi de l'état, en secondes de jeu : celle du sim (`sim_hello`), sinon
    /// {STATE_PERIOD_FALLBACK} (vieux sim sans annonce).
    /// Frappe décidée seule (blob, ou zone avec `seen`) contre le dernier relevé d'équipe : refus immédiat
    /// dans le pont, avec la zone voisine où des ennemis sont vus. Sans suivi de l'équipe : laisse passer.
    fn stale_strike(&self, army: i64, action: &Action) -> Option<String> {
        let Action::Lever { kind: "order", fields, .. } = action else {
            return None;
        };
        strike_check(self.sight_of(army)?, fields)
    }

    /// Relevé d'équipe suivi par `sight.rs` pour l'équipe de `me` (même entrée que `team_intel`).
    fn sight_of(&self, me: i64) -> Option<&sight::Sight> {
        let allies = allies_of(&self.armies, me);
        let team: Vec<i64> = std::iter::once(me).chain(allies).collect();
        let a = self
            .intel
            .iter()
            .find_map(|t| t["army"].as_i64().filter(|a| team.contains(a)))?;
        self.sight.get(&a)
    }

    /// À chaque relevé : fraîcheur des cibles de chaque équipe, puis éclairage automatique (machine à états
    /// `sight::Lighting`, seuils calculés par le pont) des zones mal connues quand un éclaireur est libre.
    fn update_sight(&mut self) {
        let tick = self.game_tick;
        let period = self.period();
        let entries: Vec<(i64, Value)> = self
            .intel
            .iter()
            .filter_map(|t| Some((t["army"].as_i64()?, t.clone())))
            .collect();
        for (army, t) in &entries {
            self.sight.entry(*army).or_default().update(tick, period, t);
        }
        if !self.live || self.cfg.mode == Mode::Listen {
            return;
        }
        for (army, t) in entries {
            if self.ai_kind(army) == "vanilla" {
                continue;
            }
            let allies = allies_of(&self.armies, army);
            let team_air = |ids: Vec<i64>, k: &str| -> i64 {
                self.armies
                    .iter()
                    .filter(|a| a["i"].as_i64().is_some_and(|i| ids.contains(&i)) && a["dead"] != true)
                    .map(|a| ival(a, k))
                    .sum()
            };
            let mut team = allies.clone();
            team.push(army);
            let our_air = team_air(team, "air");
            let enemy_air: i64 = t["enemies"]
                .as_array()
                .map(|v| v.iter().map(|o| ival(o, "air")).sum())
                .unwrap_or(0);
            let share = t["share"]["air"].as_f64();
            let scouts = t["levers"]["scouts"].as_i64().unwrap_or(0);
            let Some(sg) = self.sight.get(&army) else {
                continue;
            };
            let evs = self.lighting.entry(army).or_default().step(
                sg,
                tick as f64 / 10.0,
                share,
                enemy_air,
                our_air,
                scouts,
            );
            let nick = self.nick(army);
            for e in evs {
                match e {
                    sight::LightEvent::Start { zone, share, enter } => {
                        println!(
                            "[vue] {nick} éclairage de la zone {zone} : part vue de l'air {:.0} % < seuil {:.0} %",
                            100.0 * share,
                            100.0 * enter
                        );
                        self.queue(
                            Action::Lever { army, kind: "scout", fields: vec![("zone", zone)] },
                            None,
                        );
                    }
                    sight::LightEvent::End { zone, reason } => {
                        println!("[vue] {nick} éclairage de la zone {zone} : fin ({reason})");
                    }
                }
            }
        }
    }

    fn period(&self) -> f64 {
        self.state_period.unwrap_or(STATE_PERIOD_FALLBACK)
    }

    fn check_alerts(&mut self) {
        if self.cfg.mode != Mode::Llm || !self.live {
            return;
        }
        if !self.cfg.alerts.on {
            self.check_review();
            return;
        }
        if self.at_capacity() {
            return;
        }
        let mut todo = None;
        for t in &self.intel {
            let Some(ai) = t["army"].as_i64() else {
                continue;
            };
            if self.busy.contains_key(&ai) {
                continue;
            }
            for b in t["near"].as_array().into_iter().flatten() {
                let (n, d) = (ival(b, "n"), ival(b, "d"));
                let Some(base) = b["army"].as_i64() else {
                    continue;
                };
                if n < self.cfg.alerts.min_units || d <= 0 {
                    continue;
                }
                if self
                    .alert_at
                    .get(&(ai, base))
                    .is_some_and(|t| t.elapsed() < self.cfg.alerts.cooldown)
                {
                    continue;
                }
                todo = Some((
                    ai,
                    base,
                    n,
                    d,
                    b["zone"].as_str().unwrap_or("?").to_string(),
                ));
                break;
            }
            if todo.is_some() {
                break;
            }
        }
        let Some((ai, base, n, d, zone)) = todo else {
            if !self.check_poi_threats() {
                self.check_review();
            }
            return;
        };
        // une alerte ne fait pas attendre le point stratégique des autres IA (plusieurs équipes)
        let review_later = true;
        self.alert_at.insert((ai, base), Instant::now());
        // signal Alerte + marqueur sur la base menacée, sans attendre le LLM
        self.queue(
            Action::Lever {
                army: ai,
                kind: "mark",
                fields: vec![
                    ("base", base.to_string()),
                    ("signal", "alert".into()),
                    ("text", format!("Menace : {n} ennemis (+{d})")),
                ],
            },
            None,
        );
        let who = self.nick(base);
        println!(
            "[alerte] {n} ennemis près de la base de {who} (zone {zone}, +{d}) : {} est prévenue",
            self.nick(ai)
        );
        let win = self.trend_secs.unwrap_or(self.period());
        let rate = (d as f64 * 60.0 / win).round() as i64;
        let question = format!(
            "ALERTE AUTOMATIQUE : {n} unités mobiles ennemies près de la base de {who} (zone {zone}), en hausse de {d} en {win} s (≈ {rate} par minute)."
        );
        self.ask_llm(
            ai,
            Ask {
                from: "pont".into(),
                question,
                requester: Some(base),
                scope: Scope::Alert,
                urgent: false,
                internal: false,
                team: false,
            },
        );        if review_later {
            self.check_review();
        }
    }

    /// Veille des menaces (sans LLM) : un point clé de l'équipe qui passe en danger (ACU dès
    /// « moyen », les autres dès « ÉLEVÉ », approche ennemie comprise) déclenche un signal Alerte,
    /// un marqueur sur sa position et une alerte de l'IA alliée. Rend vrai si une alerte part.
    fn check_poi_threats(&mut self) -> bool {
        let mut todo: Option<(u8, i64, String, Value)> = None;
        let mut seen = Vec::new();
        for t in &self.intel {
            let Some(ai) = t["army"].as_i64() else {
                continue;
            };
            for e in t["poi"]["team"].as_array().into_iter().flatten() {
                let k = e["k"].as_str().unwrap_or("");
                if k == "relais" {
                    continue;
                }
                let key = if k == "acu" || k == "sacu" || k == "exp" {
                    format!(
                        "{k}:{}:{}:{}",
                        ival(e, "o"),
                        ival(e, "x") / 64,
                        ival(e, "z") / 64
                    )
                } else {
                    format!("{k}:{}:{}", ival(e, "o"), e["zone"].as_str().unwrap_or("?"))
                };
                let lvl = e["danger"]["lvl"].as_u64().unwrap_or(0);
                let need = if k == "acu" {
                    THREAT_LVL
                } else {
                    THREAT_LVL + 1
                };
                let before = self.poi_lvl.get(&(ai, key.clone())).copied().unwrap_or(0);
                if self.busy.contains_key(&ai) {
                    continue; // l'IA réfléchit : on garde l'ancien niveau pour ne pas rater la hausse
                }
                seen.push(((ai, key.clone()), lvl));
                if lvl < need || before >= need {
                    continue;
                }
                if self
                    .poi_alert_at
                    .get(&(ai, key.clone()))
                    .is_some_and(|t| t.elapsed() < self.cfg.alerts.cooldown)
                {
                    continue;
                }
                let rank = stake_rank(k);
                if todo.as_ref().is_none_or(|(r, ..)| rank < *r) {
                    todo = Some((rank, ai, key, e.clone()));
                }
            }
        }
        for (k, lvl) in seen {
            self.poi_lvl.insert(k, lvl);
        }
        let Some((_, ai, key, e)) = todo else {
            return false;
        };
        self.poi_alert_at.insert((ai, key), Instant::now());
        let o = ival(&e, "o");
        let who = self.nick(o);
        let k = e["k"].as_str().unwrap_or("");
        let d = &e["danger"];
        let lvl = DANGER[(d["lvl"].as_u64().unwrap_or(0) as usize).min(4)];
        self.queue(
            Action::Lever {
                army: ai,
                kind: "mark",
                fields: vec![
                    ("x", ival(&e, "x").to_string()),
                    ("z", ival(&e, "z").to_string()),
                    ("signal", "alert".into()),
                    ("text", format!("Danger {lvl} : {} de {who}", poi_name(k))),
                ],
            },
            None,
        );
        let mut what = format!(
            "{} de {who} en zone {} ({}, {}) passe en danger {lvl}",
            poi_name(k),
            e["zone"].as_str().unwrap_or("?"),
            ival(&e, "x"),
            ival(&e, "z")
        );
        if ival(d, "n") > 0 {
            what.push_str(&format!(
                " : {} ennemi(s) à portée (≈{} de masse)",
                ival(d, "n"),
                ival(d, "m")
            ));
        }
        if ival(d, "an") > 0 {
            what.push_str(&format!(
                "{} {} en approche (≈{} de masse, le premier dans ~{} s)",
                if ival(d, "n") > 0 { "," } else { " :" },
                ival(d, "an"),
                ival(d, "am"),
                ival(d, "eta")
            ));
        }
        println!("[veille] {what} : {} est prévenue", self.nick(ai));
        let question = format!(
            "ALERTE AUTOMATIQUE (veille des menaces) : {what}. Si plusieurs points clés sont menacés, \
suis le tableau d'arbitrage."
        );
        self.ask_llm(
            ai,
            Ask {
                from: "pont".into(),
                question,
                requester: Some(o),
                scope: Scope::Alert,
                urgent: false,
                internal: false,
                team: false,
            },
        );
        true
    }

    /// Hauts faits : pic soutenu de masse ennemie détruite par une armée de l'équipe (l'IA
    /// comprise), ou cible stratégique ennemie vue détruite. Une réaction au plus par état, puis
    /// silence de l'IA qui a réagi (FEAT_SILENCE ; ACU ennemi : FEAT_SILENCE_ACU).
    fn check_feats(&mut self, strategic: &[(i64, Value)], now: Instant) {
        // le suivi des pics tourne toujours (sinon un pic serait vu en retard) ; la réaction non
        let mut peaks = Vec::new();
        let snap: Vec<(i64, i64)> = self
            .armies
            .iter()
            .filter_map(|a| Some((a["i"].as_i64()?, a["kmass"].as_i64()?)))
            .collect();
        if !snap.is_empty() {
            self.trade.push(now, snap);
        }
        let period = self.period();
        for a in &self.armies {
            let (Some(i), Some(k)) = (a["i"].as_i64(), a["kmass"].as_i64()) else {
                continue;
            };
            if a["dead"] == true {
                continue;
            }
            if let Some((rate, base)) = self.feats.entry(i).or_default().update(now, k, period) {
                peaks.push((i, rate, base));
            }
        }
        if self.cfg.mode != Mode::Llm || !self.live || !self.cfg.alerts.feats {
            return;
        }
        // une cible détruite pendant que l'IA réfléchit attend un peu son tour
        for (ai, list) in strategic {
            for f in list.as_array().into_iter().flatten() {
                self.feat_queue.push((now, *ai, f.clone()));
            }
        }
        self.feat_queue
            .retain(|(t, ..)| now.duration_since(*t) < FEAT_KEEP);
        let talking: Vec<i64> = self
            .intel
            .iter()
            .filter_map(|t| t["army"].as_i64())
            .collect();
        let quiet = |s: &Self, ai: i64, d: Duration| {
            s.busy.contains_key(&ai) || s.feat_said.get(&ai).is_some_and(|t| t.elapsed() < d)
        };
        let mut todo: Option<(i64, Option<i64>, String)> = None;
        let mut taken = None;
        for (n, (_, ai, f)) in self.feat_queue.iter().enumerate() {
            {
                let k = f["k"].as_str().unwrap_or("");
                let silence = if k == "acu" {
                    FEAT_SILENCE_ACU
                } else {
                    FEAT_SILENCE
                };
                if todo.is_some() || quiet(self, *ai, silence) {
                    continue;
                }
                taken = Some(n);
                let o = ival(f, "o");
                let owner = self
                    .army(|a| a["i"] == o)
                    .and_then(|a| a["nick"].as_str())
                    .unwrap_or("l'ennemi")
                    .to_string();
                let what = match k {
                    "acu" => format!("l'ACU de {owner}"),
                    "exp" => format!("un expérimental de {owner}"),
                    "sml" => format!("le lance-missile nucléaire de {owner}"),
                    "smd" => format!("une défense antimissile de {owner}"),
                    "arty" => format!("l'artillerie stratégique de {owner}"),
                    other => format!("une cible ({other}) de {owner}"),
                };
                println!(
                    "[haut fait] notre équipe a détruit {what} : {} réagit",
                    self.nick(*ai)
                );
                todo = Some((
                    *ai,
                    None,
                    format!(
                        "HAUT FAIT : notre équipe vient de détruire {what} en zone {} ({}, {}).",
                        f["zone"].as_str().unwrap_or("?"),
                        ival(f, "x"),
                        ival(f, "z")
                    ),
                ));
            }
        }
        if let Some(n) = taken {
            self.feat_queue.remove(n);
        }
        for (i, rate, base) in peaks {
            if todo.is_some() {
                break;
            }
            let ai = if talking.contains(&i) {
                Some(i)
            } else {
                let allies: Vec<i64> = self
                    .army(|a| a["i"] == i)
                    .and_then(|a| a["allies"].as_array())
                    .map(|v| v.iter().filter_map(|x| x.as_i64()).collect())
                    .unwrap_or_default();
                talking.iter().copied().find(|t| allies.contains(t))
            };
            let Some(ai) = ai.filter(|ai| !quiet(self, *ai, FEAT_SILENCE)) else {
                continue;
            };
            let who = self.nick(i);
            println!("[haut fait] {who} : ≈{rate} de masse détruite en 30 s (d'habitude ≈{base}) : {} réagit", self.nick(ai));
            let question = if i == ai {
                format!("HAUT FAIT : c'est toi, tu viens de détruire ≈{rate} de masse ennemie en 30 s (d'habitude ≈{base}).")
            } else {
                format!("HAUT FAIT : ton allié {who} vient de détruire ≈{rate} de masse ennemie en 30 s (d'habitude ≈{base}). Félicite ce joueur.")
            };
            todo = Some((ai, Some(i), question));
        }
        let Some((ai, requester, question)) = todo else {
            return;
        };
        self.feat_said.insert(ai, Instant::now());
        self.ask_llm(
            ai,
            Ask {
                from: "pont".into(),
                question,
                requester,
                scope: Scope::Feat,
                urgent: false,
                internal: false,
                team: false,
            },
        );
    }

    /// Consigne d'une IA à une allié IA : canal interne du pont. Le destinataire la reçoit comme un
    /// message de joueur (mêmes leviers, sans don) ; elle n'apparaît dans le chat que si l'équipe
    /// compte un humain ou en mode debug (voir `say`).
    fn on_consigne(&mut self, army: i64, args: &Value) {
        let nick = self.nick(army);
        let refuse = |me: &mut Self, why: &str| {
            println!("[consigne] {nick} : refusée ({why})");
            me.note(format!("(consigne de {nick} refusée par le pont : {why})"));
        };
        let target = args["allie"].as_str().unwrap_or("").trim().to_lowercase();
        let msg = args["message"].as_str().unwrap_or("").trim().to_string();
        if msg.is_empty() {
            return refuse(self, "message vide");
        }
        if self.current.get(&army).is_some_and(|a| a.internal) {
            return refuse(self, "pas de consigne en réponse à une consigne");
        }
        let team = self.team_of(army);
        let Some(to) = team.iter().copied().find(|&j| {
            j != army
                && self
                    .army(|a| a["i"] == j && a["human"] == false && a["dead"] != true)
                    .is_some()
                && {
                    let n = self.nick(j).to_lowercase();
                    !target.is_empty() && (n == target || n.starts_with(&target) || target.starts_with(&n))
                }
        }) else {
            return refuse(self, "allié IA inconnu");
        };
        if self.ai_kind(to) == "vanilla" {
            return refuse(self, "cet allié n'a aucun levier");
        }
        if self
            .consigne_at
            .get(&army)
            .is_some_and(|t| t.elapsed() < Duration::from_secs(30))
        {
            return refuse(self, "une consigne toutes les 30 s");
        }
        self.consigne_at.insert(army, Instant::now());
        let to_nick = self.nick(to);
        println!("[consigne] {nick} → {to_nick} : {msg}");
        // visible : chat d'équipe (humain présent ou debug), sinon seulement l'historique de l'équipe
        self.spoke.insert(army);
        self.say(army, format!("{to_nick}, {msg}"), None);
        self.ask_llm(
            to,
            Ask {
                from: nick,
                question: msg,
                requester: Some(army),
                scope: Scope::Request,
                urgent: false,
                internal: true,
                team: false,
            },
        );
    }

    /// Clé refusée (401, 402, 403 dont quota journalier) : les IA se taisent, le chat des joueurs le dit
    /// une fois par code et par partie, au lieu de laisser croire à des pings ou réponses perdus.
    fn alert_llm_error(&mut self, army: i64, e: &str) {
        let Some(code) = e.split("HTTP ").nth(1).map(|r| r.chars().take(3).collect::<String>()) else { return };
        if !matches!(code.as_str(), "401" | "402" | "403") || !self.llm_alerted.insert(code.clone()) {
            return;
        }
        let why = if e.starts_with("quota journalier") { "quota journalier de la clé atteint" } else { "clé refusée" };
        let text = format!("⚠ Appels LLM refusés (HTTP {code}, {why}) : les IA ne répondent plus.");
        println!("[alerte] {text}");
        // chat « tous », porté par une IA qui a un humain dans son équipe (sinon le sim jette le message)
        let from = self
            .intel
            .iter()
            .filter_map(|t| t["army"].as_i64())
            .find(|&i| self.team_has_human(i))
            .unwrap_or(army);
        self.queue(Action::Say { army: from, text, group: "all" }, None);
    }

    fn on_llm(&mut self, army: i64, chunk: llm::Chunk) {
        match chunk {
            llm::Chunk::Sentence(s) if self.cfg.tools => {
                // en mode outils, le chat passe par l'outil dire : le texte libre est sa réflexion
                println!("[llm] {} (réflexion, non dite) : {s}", self.nick(army));
                self.thought.entry(army).or_default().push(s);
            }
            llm::Chunk::Sentence(s) => self.on_sentence(army, s),
            llm::Chunk::Tool { name, args } if name == "dire" => {
                let text = args["texte"].as_str().unwrap_or("").trim().to_string();
                for s in llm::split_sentences(&text) {
                    self.on_sentence(army, s);
                }
            }
            llm::Chunk::Tool { name, args } if name == "consigne" => self.on_consigne(army, &args),
            llm::Chunk::Tool { name, args } => match levers::tool_to_tag(&name, &args) {
                Ok(tag) => {
                    println!("[llm] {} appelle l'outil {name} {args}", self.nick(army));
                    let team_call = self.current.get(&army).is_some_and(|a| a.team);
                    let wanted = args["ia"].as_str().unwrap_or("");
                    if team_call && name != "role" && !wanted.trim().is_empty() {
                        match self.team_target(army, wanted) {
                            Some(to) if to != army => self.apply_team_tool(army, to, &name, &tag),
                            Some(_) => self.apply_tag(army, &tag),
                            None => {
                                let nick = self.nick(army);
                                println!("[équipe] {nick} : IA « {wanted} » inconnue dans l'équipe");
                                self.note(format!(
                                    "(levier de {nick} refusé par le pont : IA « {wanted} » inconnue dans l'équipe)"
                                ));
                            }
                        }
                    } else {
                        self.apply_tag(army, &tag);
                    }
                }
                Err(e) => {
                    let nick = self.nick(army);
                    eprintln!("[levier] {nick} : outil {name} {args} refusé : {e}");
                    self.note(format!("(levier de {nick} refusé par le pont : {e})"));
                }
            },
            llm::Chunk::Error(e) => {
                self.llm_fail.insert(army, Instant::now());
                eprintln!("[llm] erreur : {e}");
                self.alert_llm_error(army, &e);
            }
            llm::Chunk::ReasoningRequired { model } => {
                println!(
                    "[raisonnement] {model} refuse qu'on coupe la réflexion (HTTP 400) : nouvel essai en effort minimal, \
                     retenu pour la suite de la partie"
                );
                if self.reasoning_hinted.insert(model.clone()) {
                    println!(
                        "[raisonnement] proposition pour models.toml : modèle « {model} » → reasoning = \"required\""
                    );
                    let path = home()
                        .join(".config")
                        .join("wafl-llm")
                        .join("reasoning-suggestions.toml");
                    let line = format!(
                        "# constaté en partie : HTTP 400, raisonnement obligatoire\n# à copier dans la section de ce modèle de models.toml, et dans docs/model-registry.toml du dépôt\nmodel = \"{model}\"\nreasoning = \"required\"\n\n"
                    );
                    let wrote = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&path)
                        .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
                    if let Err(e) = wrote {
                        eprintln!("[raisonnement] {} illisible en écriture : {e}", path.display());
                    }
                }
            }
            llm::Chunk::Retry { code, wait_ms } => {
                self.llm_fail.insert(army, Instant::now());
                if code == 429 {
                    // serveur saturé : plus d'appel automatique le temps d'attendre (budget partagé)
                    self.rate_until = Some(Instant::now() + Duration::from_millis(wait_ms.max(3000)));
                }
                println!("[llm] serveur occupé (HTTP {code}), nouvel essai dans {wait_ms} ms")
            }
            llm::Chunk::Done {
                first_ms,
                total_ms,
                stop,
                usage,
                provider,
            } => {
                println!(
                    "[llm] fini ({stop}) : premier texte {} ms, total {total_ms} ms, IA {}{}",
                    first_ms.map_or("-".into(), |m| m.to_string()),
                    self.nick(army),
                    provider.map_or(String::new(), |p| format!(", fournisseur {p}"))
                );
                if let Some(u) = usage {
                    println!(
                        "[jetons] facturés : {} en entrée, {} en sortie",
                        u.input, u.output
                    );
                }
                // secours : réponse à un joueur écrite sans l'outil dire, on la dit quand même
                let thought = self.thought.remove(&army).unwrap_or_default();
                let request = self
                    .current
                    .get(&army)
                    .is_some_and(|a| a.scope == Scope::Request);
                if request && !self.spoke.contains(&army) {
                    for t in thought {
                        self.on_sentence(army, t);
                    }
                }
                let cost = self.cost_of(usage);
                if let Some(u) = usage {
                    // une ligne par appel pour le reporting : armée, modèle, type, instant de jeu, jetons, coût
                    let label = pool::find(&self.cfg.pool, self.army(|a| a["i"] == army).and_then(|a| a["llm"].as_str()))
                        .label
                        .clone();
                    let kind = match self.current.get(&army).map(|a| a.scope) {
                        Some(Scope::Alert) => "alerte",
                        Some(Scope::Review) => "point",
                        Some(Scope::Signal) => "signal",
                        Some(Scope::Feat) => "fait",
                        _ => "demande",
                    };
                    println!(
                        "[appel] {} [{label}] {kind} t={} in={} out={} cout={}",
                        self.nick(army),
                        self.game_tick / 10,
                        u.input,
                        u.output,
                        cost.map_or("?".to_string(), |c| format!("{c:.6}"))
                    );
                }
                match cost {
                    Some(c) => {
                        self.spent += c;
                        let budget = self
                            .cfg
                            .limits
                            .budget
                            .map_or(String::new(), |b| format!(" / budget {b} $"));
                        println!("[llm] coût {c:.5} $ (total {:.4} ${budget})", self.spent);
                    }
                    None if usage.is_some()
                        && !self.warned_unknown_cost
                        && self.cfg.limits.budget.is_some() =>
                    {
                        self.warned_unknown_cost = true;
                        eprintln!("[llm] ⚠ coût inconnu : le serveur ne le donne pas. Indique --price-in et --price-out \
                                   pour que --budget soit respecté (seul --max-requests s'applique).");
                    }
                    None => {}
                }
                if first_ms.is_none() && (stop == "length" || stop == "max_tokens") {
                    eprintln!("[llm] ⚠ réponse vide : le modèle a tout dépensé en réflexion. Désactive le raisonnement \
                               (OpenRouter : --extra-body '{{\"reasoning\":{{\"enabled\":false}}}}').");
                }
                for p in self.promised.remove(&army).unwrap_or_default() {
                    let nick = self.nick(army);
                    println!("[llm] {nick} (promesse de don retirée : aucune balise de don) : {p}");
                    self.note(format!(
                        "(promesse de don de {nick} retirée par le pont : aucun don n'est parti)"
                    ));
                }
                let acted = self.acted.remove(&army);
                let held = self.review_text.remove(&army).unwrap_or_default();
                if acted {
                    // le point stratégique a décidé un changement : on l'annonce (2 phrases au plus)
                    for t in held
                        .into_iter()
                        .rev()
                        .take(MAX_SENTENCES)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                    {
                        self.mark_zones(army, &t);
                        self.say(army, t, None);
                    }
                }
                // point d'équipe sans l'outil role : répartition d'office (secours)
                if self.current.get(&army).is_some_and(|a| a.team) {
                    self.auto_roles(army);
                }
                let spoke = self.spoke.remove(&army);
                let auto = self
                    .current
                    .remove(&army)
                    .is_some_and(|a| a.scope != Scope::Request || a.internal);
                let fb = self.ping_fallback.remove(&army);
                if let Some(fb) = fb.filter(|_| !spoke) {
                    // signal de joueur : appel échoué ou muet, on répond quand même (sans LLM)
                    self.say(army, fb, None);
                } else if auto {
                    // une alerte ou un point stratégique sans réponse reste silencieux
                } else if llm::is_refusal(&stop) {
                    self.say(army, "(je ne peux pas répondre à ça)", None);
                } else if !spoke && acted {
                    // levier appliqué sans phrase (outil dire absent) : l'appel a réussi, pas un échec
                    self.say(army, "(ordre transmis)", None);
                } else if !spoke {
                    // le joueur doit savoir que son message est arrivé, même sans réponse du LLM
                    self.say(
                        army,
                        "(je n'arrive pas à réfléchir pour l'instant, réessaie plus tard)",
                        None,
                    );
                }
                if let Some(Some(next)) = self.busy.remove(&army) {
                    self.ask_llm(army, next);
                }
            }
        }
    }
}

/// Ligne « Totaux » : chiffres par camp et rapport de force, déjà calculés.
/// Hauts faits : fenêtre du taux de destructions, seuil absolu (masse en 30 s), facteur au-dessus
/// de l'habitude, états consécutifs au-dessus du seuil avant de réagir, puis silence de l'IA.
/// Écart aérien : à partir de quand, marge d'erreur du renseignement aérien (l'air vu est un
/// minimum ; estimé = vu ÷ part vue mesurée, `AIR_INTEL_MARGIN` seulement en repli), seuils d'écart et de létalité.
const AIR_GAP_FROM_SECS: i64 = 480;
const AIR_INTEL_MARGIN: f64 = 1.5; // repli sans part vue mesurée
const AIR_SHARE_FLOOR: f64 = 0.1; // comme SHARE_FLOOR du sim : évite d'exploser l'estimation
const AIR_GAP_RATIO: f64 = 2.0;
const AIR_GAP_MIN: i64 = 8;
const AIR_LETHAL_LOST5: i64 = 4;

/// Constat « écart aérien » pour le prompt. L'écart seul ne justifie pas `focus air` : il faut que
/// l'air ennemi soit létal (avions de l'équipe perdus ces 5 dernières minutes), sinon l'ennemi
/// a des avions mais n'en fait rien et la masse est mieux employée ailleurs.
///
/// Paramètres :
/// - `ours` : avions vivants de notre équipe (moi + alliés), tous types d'armée confondus.
/// - `seen` : avions ennemis actuellement observés par notre équipe (minimum, jamais le réel).
/// - `share` : part de l'air ennemi que notre équipe voit (`share.air` du sim, 0,1 à 1) ;
///   `None` si le sim ne l'envoie pas (repli : marge fixe `AIR_INTEL_MARGIN`).
/// - `lost5` : avions de notre équipe perdus dans les 5 dernières minutes (`built.air_lost5`),
///   indicateur de la létalité de l'air ennemi.
///
/// Rend `None` si l'écart est faible (estimation < `AIR_GAP_MIN` ou < `AIR_GAP_RATIO` × `ours`).
fn air_gap_finding(ours: i64, seen: i64, share: Option<f64>, lost5: i64) -> Option<String> {
    let est = match share {
        Some(p) => (seen as f64 / p).round() as i64,
        None => (seen as f64 * AIR_INTEL_MARGIN).ceil() as i64,
    };
    if est < AIR_GAP_MIN || (est as f64) < AIR_GAP_RATIO * ours.max(1) as f64 {
        return None;
    }
    let base = format!(
        "ÉCART AÉRIEN : notre équipe a {ours} avion(s) ; {seen} avion(s) ennemi(s) vus (minimum ; estimé ≈ {est} d'après la part vue). "
    );
    Some(if lost5 >= AIR_LETHAL_LOST5 {
        format!(
            "{base}L'air ennemi est létal : {lost5} avion(s) de notre équipe perdus en 5 min. \
Conseil : levier focus air (5 à 8 min) pour rétablir l'équilibre aérien, avec défense antiaérienne sur les bases ; ne pas laisser l'écart se creuser."
        )
    } else {
        format!(
            "{base}Mais l'air ennemi tue peu ({lost5} avion(s) perdu(s) en 5 min) : pas de focus air pour l'instant, \
surveiller (la masse est mieux employée ailleurs tant qu'il ne frappe pas)."
        )
    })
}

const FEAT_WINDOW: Duration = Duration::from_secs(30);
const FEAT_MIN: i64 = 2000;
const FEAT_FACTOR: f64 = 3.0;
/// Période d'état supposée tant que le sim ne l'a pas annoncée (sim sans `state_period`).
const STATE_PERIOD_FALLBACK: f64 = 10.0;
/// Durée de pic (secondes de jeu) avant de réagir, quelle que soit la période d'état.
const FEAT_SUSTAIN_SECS: f64 = 20.0;
/// Constante de temps (secondes de jeu) de l'habitude de pic : ~4 min.
const FEAT_HABIT_SECS: f64 = 245.0;
const FEAT_SILENCE: Duration = Duration::from_secs(180);
const FEAT_SILENCE_ACU: Duration = Duration::from_secs(30);
const FEAT_KEEP: Duration = Duration::from_secs(20);

/// Rôle d'une IA alliée dans l'équipe : une attaque et fait des frappes régulières, l'autre tient et fait l'éco.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Role {
    Attaque,
    Soutien,
}

/// Un rôle fixé reste valable ce temps, puis l'IA qui parle la première peut le renouveler.
const ROLE_TTL: Duration = Duration::from_secs(20 * 60);
/// Pendant ce temps, une autre IA ne peut pas défaire la répartition de la première.
const ROLE_LOCK: Duration = Duration::from_secs(10 * 60);

impl Role {
    fn parse(s: &str) -> Option<Role> {
        match s.to_lowercase().as_str() {
            "attaque" | "attaquant" => Some(Role::Attaque),
            "soutien" | "tenir" | "eco" | "éco" => Some(Role::Soutien),
            _ => None,
        }
    }
    fn other(self) -> Role {
        match self {
            Role::Attaque => Role::Soutien,
            Role::Soutien => Role::Attaque,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Role::Attaque => "ATTAQUE (frappes régulières sur l'ennemi : posture rush ou contre, production militaire)",
            Role::Soutien => "SOUTIEN (tient les bases et fait l'éco : posture tortue ou tech, production éco/défense)",
        }
    }
}

/// Suivi des destructions d'une armée : masse ennemie détruite (cumul du moteur) au fil des
/// états, habitude (moyenne glissante du taux sur 30 s) et anti-spam.
#[derive(Default)]
struct FeatTrack {
    samples: VecDeque<(Instant, i64)>,
    base: Option<f64>,
    hot_secs: f64,
    fired: bool,
}

impl FeatTrack {
    /// Nouvel échantillon ; rend (taux sur 30 s, habitude) au moment de réagir : pic soutenu
    /// (FEAT_SUSTAIN_SECS de jeu de suite), une seule fois par pic. `period` = secondes de jeu
    /// écoulées depuis l'état précédent.
    fn update(&mut self, now: Instant, kmass: i64, period: f64) -> Option<(i64, i64)> {
        self.samples.push_back((now, kmass));
        while self
            .samples
            .get(1)
            .is_some_and(|(t, _)| now.duration_since(*t) >= FEAT_WINDOW)
        {
            self.samples.pop_front();
        }
        let (t0, k0) = *self.samples.front()?;
        if now.duration_since(t0) < FEAT_WINDOW.mul_f64(0.8) {
            return None; // pas encore 30 s d'historique
        }
        let rate = (kmass - k0).max(0);
        let base = *self.base.get_or_insert(rate as f64);
        let peak = rate >= FEAT_MIN && rate as f64 >= FEAT_FACTOR * base;
        if !peak {
            self.hot_secs = 0.0;
            self.fired = false;
            // habitude sur ~FEAT_HABIT_SECS, quelle que soit la période ; les pics ne la gonflent pas
            let a = 1.0 - (-period / FEAT_HABIT_SECS).exp();
            self.base = Some(base * (1.0 - a) + rate as f64 * a);
            return None;
        }
        self.hot_secs += period;
        if self.hot_secs >= FEAT_SUSTAIN_SECS && !self.fired {
            self.fired = true;
            return Some((rate, base.round() as i64));
        }
        None
    }
}

/// Réserve de ravitaillement (%) sous laquelle un groupe est « à sec » (Supply Network) :
/// vitesse < 0,27 et cadence au plancher 0,16, il ne peut plus se replier seul.
const DRY: i64 = 5;
/// Réserve (%) sous laquelle une unité est « critique » (marge de sécurité : il reste ~2 % à drain
/// réduit avant la chute de vitesse sous 10 %) : se retirer maintenant.
const CRITICAL: i64 = 12;
/// Niveau de danger (0 à 4) à partir duquel un point clé compte comme menacé.
const THREAT_LVL: u64 = 2;
/// lignes d'arbitrage, groupes de points clés et cibles ennemies montrés au plus
const ARB_MAX: usize = 5;
const POI_MAX: usize = 14;
const ENEMY_POI_MAX: usize = 10;

/// Points clés semblables (même type, joueur et zone) en une ligne : le pire danger, la plus
/// faible santé et le plus faible ravitaillement.
fn poi_group_line(g: &[&Value], who: &dyn Fn(i64) -> String) -> String {
    let e = g[0];
    let lvl = g
        .iter()
        .map(|e| e["danger"]["lvl"].as_u64().unwrap_or(0))
        .max()
        .unwrap_or(0) as usize;
    let mut line = format!(
        "- {} de {} ×{} : zone {}",
        poi_name(e["k"].as_str().unwrap_or("")),
        who(ival(e, "o")),
        g.len(),
        e["zone"].as_str().unwrap_or("?")
    );
    if let Some(hp) = g.iter().filter_map(|e| e["hp"].as_i64()).min() {
        line.push_str(&format!(", santé min {hp} %"));
    }
    if let Some(r) = g.iter().filter_map(|e| e["res"].as_i64()).min() {
        let dry = g
            .iter()
            .filter(|e| e["res"].as_i64().is_some_and(|r| r < DRY))
            .count();
        line.push_str(&format!(", ravitaillement min {r} %"));
        if dry > 0 {
            line.push_str(&format!(" ({dry} À SEC)"));
        }
    }
    line.push_str(&format!(", danger max {}", DANGER[lvl.min(4)]));
    let am = g
        .iter()
        .map(|e| ival(&e["danger"], "am") + ival(&e["danger"], "m"))
        .max()
        .unwrap_or(0);
    if am > 0 {
        line.push_str(&format!(
            " (≈{am} de masse ennemie à portée ou en approche)"
        ));
    }
    line.push('\n');
    line
}

/// Ordre de priorité d'un point clé : l'ACU avant tout, puis le Centre logistique.
fn stake_rank(k: &str) -> u8 {
    match k {
        "acu" => 0,
        "centre" => 1,
        "sacu" | "exp" | "sml" | "smd" => 2,
        "base" | "poste" => 3,
        _ => 4,
    }
}

fn stake_label(e: &Value) -> String {
    match e["k"].as_str().unwrap_or("") {
        "acu" => "VITAL (ACU perdu = défaite du joueur)".into(),
        "centre" => "essentiel (cap d'unités et réseau de ravitaillement)".into(),
        "base" => "base de départ".into(),
        "poste" => "poste avancé".into(),
        _ => format!("≈{} de masse", ival(e, "m")),
    }
}

fn poi_name(k: &str) -> &str {
    match k {
        "acu" => "ACU",
        "sacu" => "SACU",
        "exp" => "expérimental",
        "smd" => "défense antimissile",
        "sml" => "lance-missile nucléaire",
        "centre" => "Centre logistique",
        "relais" => "relais logistique",
        "base" => "base",
        "poste" => "poste avancé",
        other => other,
    }
}

/// Groupes de combat de l'IA et tableau d'arbitrage quand au moins deux points clés de
/// l'équipe sont menacés (danger ≥ moyen).
fn arbitrage(team: &[Value], forces: &[Value], who: impl Fn(i64) -> String) -> String {
    let mut s = String::new();
    if !forces.is_empty() {
        s.push_str("Tes groupes de combat (unités mobiles par zone, masse, ravitaillement) :\n");
        for g in forces.iter().take(6) {
            let mut line = format!(
                "- zone {} : {} unité(s){}, ≈{} de masse",
                g["zone"].as_str().unwrap_or("?"),
                ival(g, "n"),
                if ival(g, "air") > 0 {
                    format!(" dont {} aériennes", ival(g, "air"))
                } else {
                    String::new()
                },
                ival(g, "m")
            );
            if let Some(r) = g["res"].as_i64() {
                line.push_str(&format!(", ravitaillement moyen {r} %"));
                if ival(g, "dry") > 0 {
                    line.push_str(&format!(", {} À SEC", ival(g, "dry")));
                }
            }
            s.push_str(&line);
            s.push('\n');
        }
    }
    let mut hot: Vec<&Value> = team
        .iter()
        .filter(|e| e["danger"]["lvl"].as_u64().unwrap_or(0) >= THREAT_LVL)
        .collect();
    if hot.len() < 2 {
        return s;
    }
    hot.sort_by_key(|e| {
        (
            stake_rank(e["k"].as_str().unwrap_or("")),
            std::cmp::Reverse(e["danger"]["lvl"].as_u64().unwrap_or(0)),
            std::cmp::Reverse(ival(e, "m")),
        )
    });
    s.push_str(&format!(
        "ARBITRAGE : {} points clés menacés en même temps, du plus prioritaire au moins prioritaire :\n",
        hot.len()
    ));
    for (n, e) in hot.iter().enumerate().take(ARB_MAX) {
        let d = &e["danger"];
        let (x, z) = (ival(e, "x") as f64, ival(e, "z") as f64);
        let mut line = format!(
            "{}. {} de {}, zone {} ({}, {}) : enjeu {} ; menace {} (≈{} de masse à portée",
            n + 1,
            poi_name(e["k"].as_str().unwrap_or("")),
            who(ival(e, "o")),
            e["zone"].as_str().unwrap_or("?"),
            ival(e, "x"),
            ival(e, "z"),
            stake_label(e),
            DANGER[(d["lvl"].as_u64().unwrap_or(0) as usize).min(4)],
            ival(d, "m")
        );
        if ival(d, "an") > 0 {
            line.push_str(&format!(
                ", ≈{} en approche, premier dans ~{} s",
                ival(d, "am"),
                ival(d, "eta")
            ));
        }
        line.push(')');
        let near = forces.iter().min_by(|a, b| {
            let da = (ival(a, "x") as f64 - x).hypot(ival(a, "z") as f64 - z);
            let db = (ival(b, "x") as f64 - x).hypot(ival(b, "z") as f64 - z);
            da.total_cmp(&db)
        });
        if let Some(g) = near {
            let dist = (ival(g, "x") as f64 - x).hypot(ival(g, "z") as f64 - z);
            line.push_str(&format!(
                " ; ton groupe le plus proche : zone {}, {} unité(s), ≈{} de masse, à ~{:.0} de distance",
                g["zone"].as_str().unwrap_or("?"),
                ival(g, "n"),
                ival(g, "m"),
                dist
            ));
            if let Some(r) = g["res"].as_i64() {
                line.push_str(&format!(", ravitaillement {r} %"));
            }
        }
        s.push_str(&line);
        s.push('\n');
    }
    if hot.len() > ARB_MAX {
        s.push_str(&format!(
            "(et {} autre(s) point(s) menacé(s), moins prioritaires)\n",
            hot.len() - ARB_MAX
        ));
    }
    s.push_str(
        "Règles d'arbitrage : l'ACU passe avant tout, puis le Centre logistique. Compare l'enjeu et la menace : \
ne sacrifie pas un groupe plus précieux que ce qu'il protège. Un groupe critique (ravitaillement < 12 %) doit se retirer vers un relais avant la chute de vitesse ; \
un groupe à sec (< 5 %) tire à 16 % de sa cadence au mieux et avance à moins de 27 % de sa vitesse : il ne peut ni rejoindre ni se replier, n'engage que des groupes ravitaillés \
ou déjà sur place. Choisis où intervenir et dis en une phrase ce que tu protèges et ce que tu laisses.\n",
    );
    s
}

/// Projection du cap d'un blob sur les objectifs de l'équipe : probabilités simultanées (somme ≈ 100 %
/// avec « ailleurs »), temps d'arrivée à vitesse constante, distance de passage minimale.
fn describe_projection(b: &Value) -> String {
    let Some(proj) = b["proj"].as_array().filter(|p| !p.is_empty()) else {
        return String::new();
    };
    let parts: Vec<String> = proj
        .iter()
        .map(|p| {
            format!(
                "{} % {} de J{} (zone {}, {}, {}) arrivée ~{} s, passe à {}",
                ival(p, "p"),
                p["t"].as_str().unwrap_or("?"),
                ival(p, "o"),
                p["zone"].as_str().unwrap_or("?"),
                ival(p, "x"),
                ival(p, "z"),
                ival(p, "eta"),
                ival(p, "cpa")
            )
        })
        .collect();
    format!(
        "  cap probable (estimation d'après sa trajectoire, pas une certitude) : {} ; ailleurs {} %\n",
        parts.join(" ; "),
        ival(b, "proj_other")
    )
}

fn ival(a: &Value, k: &str) -> i64 {
    a[k].as_i64().unwrap_or(0)
}

const DANGER: [&str; 5] = ["nul", "faible", "moyen", "ÉLEVÉ", "CRITIQUE"];

fn fmt_age(s: i64) -> String {
    if s < 90 {
        format!("{s} s")
    } else {
        format!("{} min", (s + 30) / 60)
    }
}

/// Retire de l'état (ligne `state` du sim) les armées de `hidden`.
fn redact_state(v: &mut Value, hidden: &HashSet<i64>) {
    if hidden.is_empty() {
        return;
    }
    let out = |x: &Value, k: &str| x[k].as_i64().is_some_and(|i| hidden.contains(&i));
    if let Some(arr) = v["armies"].as_array_mut() {
        arr.retain(|a| !out(a, "i"));
        for a in arr.iter_mut() {
            if let Some(al) = a["allies"].as_array_mut() {
                al.retain(|j| !j.as_i64().is_some_and(|i| hidden.contains(&i)));
            }
        }
    }
    if let Some(arr) = v["intel"].as_array_mut() {
        for t in arr.iter_mut() {
            if let Some(n) = t["near"].as_array_mut() {
                n.retain(|b| !out(b, "army"));
            }
            if let Some(team) = t["poi"]["team"].as_array_mut() {
                team.retain(|e| !out(e, "o"));
            }
            // projections de cap : jamais d'objectif appartenant à un joueur qui a refusé
            if let Some(bl) = t["blobs"].as_array_mut() {
                for b in bl.iter_mut() {
                    if let Some(pr) = b["proj"].as_array_mut() {
                        pr.retain(|p| !out(p, "o"));
                    }
                }
            }
            if let Some(en) = t["poi"]["enemy"].as_array_mut() {
                for e in en.iter_mut() {
                    if out(e, "o") {
                        if let Some(m) = e.as_object_mut() {
                            m.remove("o");
                        }
                    }
                }
            }
        }
    }
}

fn trend(d: i64) -> String {
    match d {
        0 => String::new(),
        d if d > 0 => format!(" (en hausse : +{d})"),
        d => format!(" (en baisse : {d})"),
    }
}

/// Problèmes économiques évidents, calculés ici pour que le modèle ne les rate pas.
fn eco_alerts(nick: &str, a: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if a.get("m_pct").is_none() {
        return out; // mod v2 : pas de données de stock
    }
    let (m_pct, e_pct) = (ival(a, "m_pct"), ival(a, "e_pct"));
    let (m_in, m_use, e_in, e_use) = (
        ival(a, "m_in"),
        ival(a, "m_use"),
        ival(a, "e_in"),
        ival(a, "e_use"),
    );
    if m_pct >= 80 {
        out.push(format!(
            "{nick} : stock de masse plein à {m_pct}% ({} en réserve) : de la masse est gaspillée, il faut la dépenser (usines, ingénieurs)",
            a["m_st"]
        ));
    } else if m_in > 0 && m_use < m_in / 2 && ival(a, "m_st") > 1000 {
        out.push(format!(
            "{nick} : dépense seulement {m_use} de masse/s sur {m_in} et accumule du stock"
        ));
    }
    if e_pct <= 10 && e_use > e_in {
        out.push(format!("{nick} : énergie presque à sec ({e_pct}%, dépense {e_use}/s pour {e_in}/s) : construire des générateurs"));
    }
    if m_pct <= 5 && m_use > m_in && m_in > 0 {
        out.push(format!("{nick} : masse à sec, demande {m_use}/s pour {m_in}/s : trop de chantiers, ou il faut plus d'extracteurs"));
    }
    out
}

/// Retire « Hawthorne : » en tête d'une phrase de l'IA (le jeu affiche déjà son nom).
fn strip_own_name(text: &str, nick: &str) -> String {
    let first = nick.split_whitespace().next().unwrap_or("");
    let t = text.trim_start();
    if !first.is_empty()
        && t.len() > first.len()
        && t.is_char_boundary(first.len())
        && t[..first.len()].eq_ignore_ascii_case(first)
    {
        let rest = t[first.len()..].trim_start();
        if let Some(r) = rest.strip_prefix(':') {
            return r.trim_start().to_string();
        }
    }
    text.to_string()
}

/// Ton de chaque personnage de M28, d'après ses répliques du jeu (voir voix-personnalites.md).
fn persona_tone(name: &str) -> Option<(&'static str, &'static str)> {
    Some(match name {
        "Fletcher" => ("Fletcher", "bravache et gouailleur"),
        "Hall" => ("Hall", "général sévère et posé"),
        "Celene" => ("Celene", "cruelle et exaltée"),
        "Rhiza" => ("Rhiza", "guerrière fervente"),
        "Vendetta" => ("Vendetta", "froide et rancunière"),
        "Amalia" => ("Amalia", "dévouée et sobre"),
        "Kael" => ("Kael", "arrogante et glaciale"),
        "Gari" => ("Gari", "fanatique et moqueuse"),
        "Dostya" => ("Dostya", "calme et analytique"),
        "Hex5" => ("Hex5", "instable et nerveux"),
        "Brackman" => ("Brackman", "vieux savant bienveillant et bavard"),
        "QAI" => (
            "QAI",
            "intelligence artificielle froide, phrases plates et factuelles",
        ),
        "ThelUuthow" => ("Thel-Uuthow", "chef seraphim solennel et menaçant"),
        "OumEoshi" => ("Oum-Eoshi", "seraphim hautain, tendeur de pièges"),
        _ => return None,
    })
}

/// Phrase qui annonce un don de ressources (« je t'envoie de la masse »).
fn promises_gift(text: &str) -> bool {
    let l = text.to_lowercase();
    let verb = [
        "envoi", "envoie", "envoy", "donne", "transf", "file ", "verse", "passe ",
    ]
    .iter()
    .any(|v| l.contains(v));
    let res = [
        "masse",
        "énergie",
        "energie",
        "recherche",
        "ressource",
        " rp",
    ]
    .iter()
    .any(|r| l.contains(r));
    verb && res
}

/// Retire les montants d'une annonce de don : « 3000 de masse » → « de la masse ».
fn drop_amounts(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let mut j = i;
        while j < chars.len()
            && (chars[j].is_ascii_digit()
                || ((chars[j] == ' ' || chars[j] == '.' || chars[j] as u32 == 0xa0)
                    && chars.get(j + 1).is_some_and(|c| c.is_ascii_digit())))
        {
            j += 1;
        }
        // espaces puis « de » / « d' » éventuel, puis la ressource
        let mut k = j;
        while k < chars.len() && chars[k] == ' ' {
            k += 1;
        }
        let tail: String = chars[k..].iter().collect::<String>().to_lowercase();
        let mut found = None;
        'outer: for (pre_len, pre) in [(3, "de "), (2, "d'"), (2, "d’"), (0, "")] {
            for (w, repl) in [
                ("masse", "de la "),
                ("énergie", "de l'"),
                ("energie", "de l'"),
                ("points de recherche", "des "),
                ("pts de recherche", "des "),
                ("rp", "des "),
            ] {
                if tail.starts_with(&format!("{pre}{w}")) {
                    found = Some((repl, pre_len));
                    break 'outer;
                }
            }
        }
        match found {
            Some((repl, pre_len)) => {
                out.push_str(repl);
                i = k + pre_len;
            }
            None => {
                out.extend(&chars[i..j]);
                i = j;
            }
        }
    }
    out
}

/// Remplace les nombres par « # » (« 9 avions en zone S » → « # avions en zone S »).
fn mask_numbers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_num = false;
    for c in text.chars() {
        if c.is_ascii_digit() {
            if !in_num {
                out.push('#');
                in_num = true;
            }
        } else {
            in_num = false;
            out.push(c);
        }
    }
    out
}

fn totals_line(fields: &[(&str, &str)], ours: &[i64], theirs: &[i64]) -> String {
    // Côté ennemi, seulement ce qui a été vu : aucun rapport de force calculé, il serait trompeur.
    let parts: Vec<String> = fields
        .iter()
        .enumerate()
        .map(|(n, (key, label))| match *key {
            "m_in" | "e_in" => format!("{label} {} contre inconnu", ours[n]),
            _ => format!("{label} {} contre ≥ {}", ours[n], theirs[n]),
        })
        .collect();
    format!(
        "Totaux, nous (toi + alliés, chiffres exacts) contre ennemis (seulement ce que nous avons vu : un minimum, \
jamais une preuve de supériorité) :\n{}\n",
        parts.join(", ")
    )
}

/// Alliés réels d'une armée, lus dans son entrée d'état (relation du moteur, IsAlly).
fn allies_of(armies: &[Value], i: i64) -> Vec<i64> {
    armies
        .iter()
        .find(|a| a["i"] == i)
        .and_then(|a| a["allies"].as_array())
        .map(|v| v.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default()
}

/// Armées pilotées de la vraie équipe de `me` (alliance réelle lue des deux côtés), `me` compris.
/// Ne dépend jamais d'un numéro d'équipe du lobby : seulement des alliances du moteur.
fn real_ai_team(armies: &[Value], piloted: &[i64], me: i64) -> Vec<i64> {
    let mine = allies_of(armies, me);
    let mut team: Vec<i64> = piloted
        .iter()
        .copied()
        .filter(|&i| i == me || (mine.contains(&i) && allies_of(armies, i).contains(&me)))
        .collect();
    team.sort_unstable();
    team.dedup();
    team
}

/// Champs d'un ordre `order` : refus si c'est une frappe (blob, ou zone avec `seen`) sur une cible que le
/// dernier relevé d'équipe ne confirme plus.
fn strike_check(sg: &sight::Sight, fields: &[(&str, String)]) -> Option<String> {
    if !fields.iter().any(|(f, v)| *f == "kind" && v == "strike") {
        return None;
    }
    let get = |k: &str| fields.iter().find(|(f, _)| *f == k).map(|(_, v)| v.as_str());
    let res = if let Some(b) = get("blob") {
        sg.check_blob(b.parse().ok()?)
    } else if get("seen").is_some() {
        sg.check_zone(get("zone")?)
    } else {
        return None;
    };
    res.err().map(|r| r.text())
}

/// vitesse de l'ACU pour le temps de trajet vers un refuge (ACU Legacy 1,7 ; le sim ne la remonte pas encore)
const ACU_SPEED: f64 = 1.7;
/// un refuge est réémis au bout de ce délai tant qu'il tient (le sim l'expire après `REFUGE_HOLD_MIN`)
const REFUGE_RENEW: Duration = Duration::from_secs(60);
const REFUGE_HOLD_MIN: &str = "3";

fn run(cfg: Config, rx: Receiver<Ev>, tx: Sender<Ev>) {
    let inbox = Inbox::new(cfg.mods.join("WAFL_LLMCommander").join("inbox"));
    let mods_dir = cfg.mods.clone();
    let mut b = Bridge {
        cfg,
        inbox,
        tx,
        armies: Vec::new(),
        intel: Vec::new(),
        game_tick: 0,
        state_period: None,
        sight: HashMap::new(),
        lighting: HashMap::new(),
        trend_secs: None,
        history: VecDeque::new(),
        debug: false,
        piloted: String::new(),
        rate_until: None,
        consigne_at: HashMap::new(),
        next_seq: None,
        in_flight: None,
        pending: Vec::new(),
        pending_origin: None,
        warned_unread: false,
        pings: HashMap::new(),
        ping_counter: 0,
        busy: HashMap::new(),
        current: HashMap::new(),
        alert_at: HashMap::new(),
        review_at: HashMap::new(),
        review_n: HashMap::new(),
        think_next: HashSet::new(),
        posture_at: HashMap::new(),
        review_text: HashMap::new(),
        live: false,
        acted: HashSet::new(),
        said: HashMap::new(),
        spoke: HashSet::new(),
        thought: HashMap::new(),
        alert_llm_at: HashMap::new(),
        no_force: HashMap::new(),
        retreat: HashMap::new(),
        vtargets: vtarget::Tracker::default(),
        vmarks_sent: HashMap::new(),
        retreat_air: HashMap::new(),
        attack: HashMap::new(),
        deficit_due: HashMap::new(),
        urgent_skipped: HashMap::new(),
        llm_fail: HashMap::new(),
        reasoning_hinted: Default::default(),
        recent_said: VecDeque::new(),
        alert_backlog: HashMap::new(),
        mex_spot: HashMap::new(),
        mex_pair: HashMap::new(),
        spent: 0.0,
        requests: 0,
        warned_unknown_cost: false,
        llm_alerted: HashSet::new(),
        last_ask: HashMap::new(),
        spoken: VecDeque::new(),
        marked: HashMap::new(),
        pending_pings: Vec::new(),
        handled_pings: HashMap::new(),
        ping_fallback: HashMap::new(),
        ai_rr: HashMap::new(),
        promised: HashMap::new(),
        consent: HashMap::new(),
        refuge: HashMap::new(),
        poi_lvl: HashMap::new(),
        feats: HashMap::new(),
        trade: trade::TradeTrack::default(),
        order_log: HashMap::new(),
        feat_said: HashMap::new(),
        feat_queue: Vec::new(),
        kb: match kb::Kb::new() {
            Ok(mut k) => {
                // traductions des textes russes de Dark Legacy, reprises du mod WAFL_DarkSideI18n
                let (src, n) = k.load_translations(&mods_dir);
                println!("[base] {n} traduction(s) des plans d'unités (russe → français) : {src}");
                Some(k)
            }
            Err(e) => {
                eprintln!("[base] base de connaissances indisponible : {e}");
                None
            }
        },
        poi_alert_at: HashMap::new(),
        hidden: HashSet::new(),
        humans: HashMap::new(),
        roles: HashMap::new(),
        team_strikes: HashMap::new(),
        call_req: HashMap::new(),
        focus: None,
        host_refused: false,
        tts: None,
    };
    if let Some(c) = b.cfg.tts.take() {
        b.tts = Some(tts::Tts::start(c));
    }
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Ev::Log(LogEvent::NewGame(p))) => b.on_new_game(p),
            Ok(Ev::Log(LogEvent::Line(v, at))) => b.on_line(v, at),
            Ok(Ev::Log(LogEvent::Resync)) => b.queue(Action::State, None),
            Ok(Ev::Llm { army, chunk }) => b.on_llm(army, chunk),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        b.check_timeouts();
        b.poll_pings();
        b.flush();
    }
}

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if let Some((bridge_args, game)) = launch::split(&args) {
        std::process::exit(launch::run(bridge_args, game));
    }
    let cfg = match parse_args() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    if let (Some((who, text)), Some(tc)) = (&cfg.tts_test, &cfg.tts) {
        // essai d'une voix, sans partie : « --tts-test QAI "Bonjour" »
        let voice = match tts::character_by_name(who) {
            Some(p) => tts::character(p).map(|(_, v)| v).unwrap(),
            None => tts::voice_for_name(who),
        };
        println!("[voix] {who} : {voice:?}");
        if let Err(e) = tts::speak(tc, &voice, text) {
            eprintln!("[voix] ✗ {e}");
            std::process::exit(1);
        }
        return;
    }
    let inbox_dir = cfg.mods.join("WAFL_LLMCommander").join("inbox");
    if !cfg.pool.is_empty() && inbox_dir.is_dir() {
        // liste lue par le lobby (sélecteur de modèle par slot) ; une erreur d'écriture ne bloque pas le pont
        if let Err(e) = std::fs::write(inbox_dir.join("models.lua"), pool::render_lua(&cfg.pool)) {
            eprintln!("[pont] models.lua non écrit : {e}");
        }
    }
    println!(
        "[WAFL] pont LLM v{} (commit {}, branche {}) — auteur Wafèlmolt",
        env!("WAFL_VERSION"),
        env!("WAFL_GIT_SHA"),
        env!("WAFL_GIT_BRANCH")
    );
    match cfg.pool.first().map(|e| &e.provider) {
        Some(p) => {
            for (n, e) in cfg.pool.iter().enumerate() {
                println!("  mode   : llm {} {} ({})", if n == 0 { "[défaut]" } else { "        " }, e.provider.describe(), e.id);
            }
            let l = &cfg.limits;
            println!(
                "  limites: budget {}, requêtes max {}, {} jetons/réponse, {} s entre deux questions d'un joueur",
                l.budget.map_or("aucun".into(), |b| format!("{b} $")),
                l.max_requests.map_or("illimité".into(), |m| m.to_string()),
                p.max_tokens,
                l.cooldown.as_secs_f64()
            );
        }
        None if cfg.mode == Mode::Listen => {
            println!("  mode   : écoute seule (voix des IA alliées, rien n'est envoyé au jeu)")
        }
        None => println!("  mode   : echo"),
    }
    if let Some(t) = &cfg.tts {
        println!(
            "  voix   : Piper {} ; modèles dans {}",
            t.piper.display(),
            t.voices.display()
        );
    }
    println!("  logs   : {}", cfg.logs.display());
    println!("  inbox  : {}", inbox_dir.display());
    let mut ok = true;
    if !cfg.logs.is_dir() {
        eprintln!("  ✗ dossier des logs introuvable (option --logs)");
        ok = false;
    }
    if !inbox_dir.is_dir() {
        eprintln!(
            "  ✗ inbox introuvable : le mod WAFL_LLMCommander est-il installé ? (option --mods)"
        );
        ok = false;
    }
    if !ok {
        std::process::exit(1);
    }
    println!("En attente d'une partie… Dans le chat : « ia ping » pour mesurer, « ia <message> » pour parler à l'IA.");
    let (tx, rx) = mpsc::channel::<Ev>();
    let (ltx, lrx) = mpsc::channel::<LogEvent>();
    follow::spawn(cfg.logs.clone(), cfg.from_start, ltx);
    let fwd = tx.clone();
    thread::spawn(move || {
        for e in lrx {
            if fwd.send(Ev::Log(e)).is_err() {
                break;
            }
        }
    });
    run(cfg, rx, tx);
}

/// Forces ennemies ESTIMÉES : unités vues par catégorie divisées par la part du renseignement
/// (`share`, mesurée par le sim). Les chiffres « vus » sont un minimum : sans cette ligne l'IA
/// croit ses forces supérieures à ce qu'elle voit alors qu'elle ne voit qu'une fraction.
fn describe_estimate(intel: &Value) -> String {
    let Some(share) = intel["share"].as_object() else {
        return String::new();
    };
    let zones = intel["zones"].as_array().cloned().unwrap_or_default();
    let mut parts = Vec::new();
    let mut shares = Vec::new();
    for (k, label) in [("land", "terre"), ("air", "air"), ("naval", "mer")] {
        let seen: i64 = zones.iter().map(|z| z[k].as_i64().unwrap_or(0)).sum();
        let Some(p) = share.get(k).and_then(|v| v.as_f64()) else {
            continue;
        };
        shares.push(format!("{label} {:.0} %", p * 100.0));
        if seen > 0 {
            let est = (seen as f64 / p.max(0.1)).round() as i64;
            parts.push(format!("{label} ≈ {est} (vus : {seen})"));
        }
    }
    if shares.is_empty() {
        return String::new();
    }
    let mut s = format!(
        "Renseignement partiel : on ne voit que {} des unités mobiles ennemies. Les chiffres ci-dessus sont un minimum, jamais le total.",
        shares.join(", ")
    );
    if !parts.is_empty() {
        s.push_str(&format!(
            " Forces ennemies ESTIMÉES (vu ÷ part vue) : {}. Compare tes forces à ces estimations, pas aux unités vues.",
            parts.join(", ")
        ));
    }
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use serde_json::Value;
    use super::{
        air_gap_finding, drop_amounts, mask_numbers, promises_gift, redact_state, strip_own_name, totals_line,
        FeatTrack, FEAT_SUSTAIN_SECS,
    };
    use std::time::{Duration, Instant};
    /// Éco « garde » du repli général : ne force ni TECH ni changement de posture (contrairement à « on »).
    #[test]
    fn strike_on_vanished_target_is_refused_with_neighbour() {
        let z = |n: &str, l: i64| serde_json::json!({"z": n, "land": l, "air": 0, "naval": 0, "eng": 0, "exp": 0, "struct": 0, "mob": l});
        let mut sg = super::sight::Sight::default();
        sg.update(100, 10.0, &serde_json::json!({"blobs": [{"id": 7, "zone": "E"}], "zones": [z("E", 9), z("SE", 3)]}));
        let f = |extra: (&'static str, &str)| -> Vec<(&'static str, String)> {
            vec![("kind", "strike".into()), (extra.0, extra.1.into()), ("seen", "1".into())]
        };
        assert!(super::strike_check(&sg, &f(("blob", "7"))).is_none());
        assert!(super::strike_check(&sg, &f(("zone", "E"))).is_none());
        sg.update(200, 10.0, &serde_json::json!({"blobs": [], "zones": [z("SE", 3)]}));
        let why = super::strike_check(&sg, &f(("blob", "7"))).unwrap();
        assert!(why.contains("blob 7") && why.contains("zone SE"), "{why}");
        let why = super::strike_check(&sg, &f(("zone", "E"))).unwrap();
        assert!(why.contains("aucun ennemi") && why.contains("zone SE"), "{why}");
        // défendre, ou frappe demandée par un joueur (sans `seen`) : jamais refusée par le pont
        assert!(super::strike_check(&sg, &[("kind", "defend".into()), ("zone", "E".into())]).is_none());
        assert!(super::strike_check(&sg, &[("kind", "strike".into()), ("zone", "E".into())]).is_none());
    }
    #[test]
    fn eco_garde_ne_force_pas_la_posture() {
        let eco = |m: &str| super::Action::Lever { army: 2, kind: "eco", fields: vec![("mode", m.into())] };
        assert_eq!(super::Bridge::posture_of(&eco("on")).as_deref(), Some("TECH"));
        assert_eq!(super::Bridge::posture_of(&eco("guard")), None);
        assert_eq!(super::Bridge::posture_of(&eco("normal")), None);
    }
    /// 2 équipes réelles de 2 IA (1+3 contre 2+4), les 4 pilotées : aucune équipe ne mélange les camps.
    #[test]
    fn equipe_ia_suit_les_alliances_reelles() {
        let armies: Vec<Value> = vec![
            serde_json::json!({"i": 1, "lt": 1, "allies": [3]}),
            serde_json::json!({"i": 2, "lt": 2, "allies": [4]}),
            serde_json::json!({"i": 3, "lt": 1, "allies": [1]}),
            serde_json::json!({"i": 4, "lt": 2, "allies": [2]}),
        ];
        let piloted = [1, 2, 3, 4];
        assert_eq!(crate::real_ai_team(&armies, &piloted, 1), vec![1, 3]);
        assert_eq!(crate::real_ai_team(&armies, &piloted, 4), vec![2, 4]);
        // seule une équipe pilotée : l'autre camp n'apparaît pas
        assert_eq!(crate::real_ai_team(&armies, &[2, 4], 2), vec![2, 4]);
        // relation à sens unique : pas d'équipe
        let odd: Vec<Value> = vec![
            serde_json::json!({"i": 1, "allies": [2]}),
            serde_json::json!({"i": 2, "allies": []}),
        ];
        assert_eq!(crate::real_ai_team(&odd, &[1, 2], 1), vec![1]);
    }

    #[test]
    fn estimation_divise_le_vu_par_la_part() {
        let v = serde_json::json!({"share": {"land": 0.36, "air": 0.5},
            "zones": [{"land": 36, "air": 10}, {"land": 0, "air": 0}]});
        let txt = crate::describe_estimate(&v);
        assert!(txt.contains("terre ≈ 100 (vus : 36)"), "{txt}");
        assert!(txt.contains("air ≈ 20 (vus : 10)"), "{txt}");
        assert!(crate::describe_estimate(&serde_json::json!({"zones": []})).is_empty());
    }

    /// Même scénario pour toute période d'état : calme 2 min, puis bataille ; une seule
    /// réaction, après FEAT_SUSTAIN_SECS de pic (à une période près).
    fn feat_run(period: u64) {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let p = period as f64;
        // le taux est un taux de masse par seconde, indépendant de la période
        let calm = (300 * period) / 5;
        let hot = (3000 * period) / 5;
        let mut f = FeatTrack::default();
        let mut k = 0;
        for s in (0..=120).step_by(period as usize) {
            assert_eq!(f.update(at(s), k, p), None, "période {period}");
            k += calm as i64;
        }
        let start = 120 + period;
        let mut fired = Vec::new();
        let mut s = start;
        while s <= 240 {
            k += hot as i64;
            if let Some(r) = f.update(at(s), k, p) {
                fired.push((s, r));
            }
            s += period;
        }
        assert_eq!(fired.len(), 1, "période {period} : {fired:?}");
        let react = fired[0].0 - start + period; // durée de pic écoulée
        assert!(
            react as f64 >= FEAT_SUSTAIN_SECS && (react as f64) < FEAT_SUSTAIN_SECS + p,
            "période {period} : réaction après {react} s"
        );
        assert!(fired[0].1 .0 >= 6000);
    }

    #[test]
    fn feat_peaks() {
        for period in [5, 10, 15] {
            feat_run(period);
        }
    }

    #[test]
    fn feat_habit_independent_of_period() {
        // même durée de jeu à taux constant : l'habitude converge pareil, quelle que soit la période
        let t0 = Instant::now();
        let mut out = Vec::new();
        for period in [5u64, 10, 15] {
            let mut f = FeatTrack::default();
            let mut k = 0;
            for s in (0..=600).step_by(period as usize) {
                f.update(t0 + Duration::from_secs(s), k, period as f64);
                k += (100 * period / 5) as i64 * if s < 300 { 1 } else { 4 };
            }
            out.push(f.base.unwrap());
        }
        let (a, b, c) = (out[0], out[1], out[2]);
        assert!((a - b).abs() / a < 0.08 && (a - c).abs() / a < 0.12, "{out:?}");
    }

    #[test]
    fn consent_redaction() {
        let mut v = serde_json::json!({
            "armies": [
                {"i": 1, "nick": "A", "human": true, "allies": [2, 3]},
                {"i": 2, "nick": "IA", "human": false, "allies": [1, 3]},
                {"i": 3, "nick": "B", "human": true, "allies": [1, 2]},
            ],
            "intel": [{"army": 2, "near": [{"army": 1}, {"army": 3}],
                "poi": {"team": [{"k": "acu", "o": 1}, {"k": "acu", "o": 3}],
                        "enemy": [{"k": "acu", "o": 3}]}}]
        });
        let hidden = [3].into_iter().collect();
        redact_state(&mut v, &hidden);
        let s = v.to_string();
        assert_eq!(v["armies"].as_array().unwrap().len(), 2);
        assert_eq!(v["armies"][1]["allies"], serde_json::json!([1]));
        assert!(!s.contains("\"B\""));
        assert!(!s.contains(":3"), "{s}");
        assert_eq!(v["intel"][0]["poi"]["team"].as_array().unwrap().len(), 1);
    }
    #[test]
    fn projection_text_and_redaction() {
        let mut v = serde_json::json!({
            "armies": [{"i": 1, "allies": [3]}, {"i": 3, "allies": [1]}],
            "intel": [{"army": 1, "blobs": [{"id": 4, "proj_other": 10, "proj": [
                {"t": "acu+base", "o": 1, "zone": "NE", "x": 100, "z": 200, "p": 60, "eta": 25, "cpa": 30},
                {"t": "base", "o": 3, "zone": "SE", "x": 400, "z": 500, "p": 30, "eta": 80, "cpa": 90}]}]}]
        });
        let txt = crate::describe_projection(&v["intel"][0]["blobs"][0]);
        assert!(txt.contains("60 % acu+base de J1"), "{txt}");
        assert!(txt.contains("ailleurs 10 %"), "{txt}");
        let hidden = [3].into_iter().collect();
        redact_state(&mut v, &hidden);
        assert_eq!(v["intel"][0]["blobs"][0]["proj"].as_array().unwrap().len(), 1);
    }
    #[test]
    fn gift_promises() {
        assert!(promises_gift("Je t'envoie 3000 de masse tout de suite."));
        assert!(!promises_gift("Envoyons un éclaireur en zone N."));
    }

    #[test]
    fn air_gap_needs_gap_and_lethality() {
        assert!(air_gap_finding(10, 12, None, 9).is_none());
        assert!(air_gap_finding(1, 4, None, 9).is_none());
        let t = air_gap_finding(6, 20, None, 5).unwrap();
        assert!(t.contains("focus air") && t.contains("létal"));
        let t = air_gap_finding(6, 20, None, 1).unwrap();
        assert!(t.contains("pas de focus air"));
        // part vue 50 % : 6 avions vus valent ≈ 12, écart fort face à 3 ; part vue 100 % : 6 vus = 6 < 8, rien
        assert!(air_gap_finding(3, 6, Some(0.5), 5).is_some());
        assert!(air_gap_finding(3, 6, Some(1.0), 5).is_none());
        assert_eq!(
            drop_amounts("Je t'envoie 3 000 de masse et 37550 d'énergie."),
            "Je t'envoie de la masse et de l'énergie."
        );
        assert_eq!(
            drop_amounts("Je te donne 200 points de recherche."),
            "Je te donne des points de recherche."
        );
        assert_eq!(drop_amounts("Zone 2 : 12 chars"), "Zone 2 : 12 chars");
    }

    #[test]
    fn strips_name() {
        let n = "Hawthorne (AI: Gong Adaptive)";
        assert_eq!(
            strip_own_name("Hawthorne : Wafls, bienvenue !", n),
            "Wafls, bienvenue !"
        );
        assert_eq!(strip_own_name("Hawthorne arrive.", n), "Hawthorne arrive.");
    }
    #[test]
    fn masks() {
        assert_eq!(
            mask_numbers("Zone S : 9 avions, 144 au total"),
            "Zone S : # avions, # au total"
        );
    }
    #[test]
    fn totals() {
        let f = [("m_in", "masse/s"), ("land", "terre"), ("exp", "exp")];
        let l = totals_line(&f, &[90, 12, 0], &[45, 6, 1]);
        assert!(l.contains("masse/s 90 contre inconnu"), "{l}");
        assert!(l.contains("terre 12 contre ≥ 6,"), "{l}");
        assert!(!l.contains("(x"), "{l}");
    }
}
