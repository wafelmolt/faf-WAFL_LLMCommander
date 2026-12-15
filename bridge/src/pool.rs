//! Pool de modèles : un fournisseur par identifiant, choisi par IA depuis le lobby (option de
//! joueur `WAFL_LLM`). Sources : `--model` répété, sinon `models.toml`, sinon le modèle par défaut.
//! Le pont publie la liste (`inbox/models.lua`) pour que le lobby la lise sans saisie.
use crate::llm::{Kind, Provider, Reasoning};
use std::fmt::Write;

#[derive(Debug)]
pub struct Entry {
    /// Valeur stockée dans l'option de joueur `WAFL_LLM` (lettres, chiffres, `. _ : / + -`).
    pub id: String,
    /// Texte affiché dans le lobby.
    pub label: String,
    /// Nom d'un fichier de `textures/llm/` (sans extension).
    pub icon: String,
    pub provider: Provider,
}

/// Réglages globaux (options de ligne de commande) repris par chaque entrée qui ne les surcharge pas.
pub struct Defaults {
    pub kind: Kind,
    pub base_url: Option<String>,
    pub key_env: Option<String>,
    pub effort: Option<String>,
    pub extra_body: Option<serde_json::Value>,
    pub max_tokens: u32,
}

/// Une entrée : champs propres à elle (`None` = valeur globale).
#[derive(Default)]
pub struct Spec {
    pub id: String,
    pub label: Option<String>,
    pub icon: Option<String>,
    pub kind: Option<Kind>,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub key_env: Option<String>,
    pub effort: Option<String>,
    /// Mode de raisonnement (`auto`, `off`, `required`, `minimal|low|medium|high`).
    pub reasoning: Option<Reasoning>,
}

/// Registre public des réglages conseillés par modèle (`docs/model-registry.toml`).
const REGISTRY: &str = include_str!("../../docs/model-registry.toml");

fn model_key(m: &str) -> String {
    m.rsplit('/').next().unwrap_or(m).to_lowercase().replace('.', "-")
}

/// Mode de raisonnement conseillé par le registre pour ce modèle (comparaison sans préfixe
/// fournisseur, sans casse, « 5.5 » = « 5-5 »).
pub fn registry_reasoning(model: &str) -> Option<Reasoning> {
    let want = model_key(model);
    let mut current: Option<String> = None;
    for line in REGISTRY.lines() {
        let line = line.split(" #").next().unwrap_or("").trim();
        if let Some(s) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            current = Some(model_key(s.trim().trim_matches('"')));
        } else if let (Some(c), Some((k, v))) = (&current, line.split_once('=')) {
            if c == &want && k.trim() == "reasoning" {
                return Reasoning::parse(v.trim().trim_matches('"'));
            }
        }
    }
    None
}

/// Icône du fournisseur d'après le nom du modèle, sinon l'adresse de l'API.
fn guess_icon(model: &str, base_url: &str) -> &'static str {
    let (m, u) = (model.to_lowercase(), base_url.to_lowercase());
    let table = [
        ("claude", "claude"),
        ("gpt", "openai"),
        ("gemini", "gemini"),
        ("grok", "grok"),
        ("gemma", "google"),
        ("llama", "meta"),
        ("mistral", "mistral"),
        ("mixtral", "mistral"),
        ("deepseek", "deepseek"),
        ("qwen", "qwen"),
    ];
    table
        .iter()
        .find(|(k, _)| m.contains(k))
        .map(|(_, i)| *i)
        .or_else(|| u.contains("openrouter").then_some("openrouter"))
        .or_else(|| (u.contains("11434") || u.contains("ollama")).then_some("ollama"))
        .unwrap_or("generic")
}

/// Nom lisible d'un modèle : « claude-haiku-5-5 » → « Claude Haiku 5.5 », « qwen3:8b » → « Qwen3 8B ».
/// Retire le préfixe fournisseur (avant « / ») et les dates (8 chiffres).
fn pretty_label(model: &str) -> String {
    let name = model.rsplit('/').next().unwrap_or(model);
    let mut out: Vec<String> = Vec::new();
    for t in name.split(['-', '_', ':']).filter(|t| !t.is_empty()) {
        let all_digits = t.chars().all(|c| c.is_ascii_digit());
        if all_digits && t.len() >= 8 {
            continue;
        }
        let prev_num = out
            .last()
            .is_some_and(|p| p.chars().all(|c| c.is_ascii_digit() || c == '.'));
        if all_digits && prev_num {
            out.last_mut().unwrap().push_str(&format!(".{t}"));
            continue;
        }
        let is_size = t.len() > 1
            && t[..t.len() - 1].chars().all(|c| c.is_ascii_digit())
            && t.ends_with(['b', 'B']);
        out.push(
            if is_size || ["gpt", "glm"].contains(&t.to_lowercase().as_str()) {
                t.to_uppercase()
            } else {
                let mut c = t.chars();
                c.next()
                    .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                    .unwrap_or_default()
            },
        );
    }
    if out.is_empty() {
        model.to_string()
    } else {
        out.join(" ")
    }
}

fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:/+-".contains(c))
}

pub fn entry(d: &Defaults, s: Spec) -> Result<Entry, String> {
    let kind = s.kind.unwrap_or(d.kind);
    let model = match (s.model, kind) {
        (Some(m), _) => m,
        (None, Kind::Anthropic) => "claude-haiku-5-5".into(),
        (None, Kind::OpenAi) => {
            return Err("--model est obligatoire avec le fournisseur openai".into())
        }
    };
    let effort = s
        .effort
        .or_else(|| d.effort.clone())
        .or_else(|| (kind == Kind::Anthropic).then(|| "low".to_string()));
    let key_env = s
        .key_env
        .or_else(|| d.key_env.clone())
        .unwrap_or_else(|| kind.default_key_env().into());
    let api_key = std::env::var(&key_env).unwrap_or_default();
    let base_url = s
        .base_url
        .or_else(|| d.base_url.clone())
        .unwrap_or_else(|| kind.default_base_url().into());
    let local = base_url.contains("localhost") || base_url.contains("127.0.0.1");
    if api_key.is_empty() && !local {
        return Err(format!(
            "mode llm : la variable {key_env} est vide (clé API)"
        ));
    }
    let reasoning = s
        .reasoning
        .clone()
        .or_else(|| registry_reasoning(&model))
        .unwrap_or_default();
    let id = if s.id.is_empty() { model.clone() } else { s.id };
    Ok(Entry {
        icon: s
            .icon
            .filter(|i| id_ok(i) && !i.contains(['/', ':', '+']))
            .unwrap_or_else(|| guess_icon(&model, &base_url).into()),
        label: s.label.unwrap_or_else(|| pretty_label(&model)),
        id,
        provider: Provider {
            kind,
            base_url,
            api_key,
            model,
            effort,
            extra_body: d.extra_body.clone(),
            max_tokens: d.max_tokens,
            // non réglé dans models.toml : le registre conseille, sinon le pont apprend en jeu
            reasoning,
            learned: Default::default(),
        },
    })
}

/// `models.toml` : une section par identifiant ; `--model` l'emporte s'il est donné.
/// ```toml
/// [haiku]
/// model = "claude-haiku-5-5"
/// provider = "anthropic"
/// key_env = "ANTHROPIC_API_KEY"   # variable d'environnement de la clé, jamais la clé
/// label = "Haiku 5.5"
/// reasoning = "required"          # facultatif : auto (défaut), off, required, minimal|low|medium|high
/// icon = "anthropic"             # facultatif : sinon déduit du modèle / de l'adresse (textures/llm/)
/// ```
pub fn from_toml(d: &Defaults, text: &str) -> Result<Vec<Entry>, String> {
    let mut specs: Vec<Spec> = Vec::new();
    for line in text.lines() {
        let line = line.split(" #").next().unwrap_or("").trim();
        if let Some(s) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            specs.push(Spec {
                id: s.trim().trim_matches('"').into(),
                ..Spec::default()
            });
        } else if let (Some(sp), Some((k, v))) = (specs.last_mut(), line.split_once('=')) {
            let v = v.trim().trim_matches('"').to_string();
            match k.trim() {
                "model" => sp.model = Some(v),
                "label" => sp.label = Some(v),
                "icon" => sp.icon = Some(v),
                "base_url" => sp.base_url = Some(v),
                "key_env" => sp.key_env = Some(v),
                "effort" => sp.effort = Some(v),
                "reasoning" => {
                    sp.reasoning = Some(Reasoning::parse(&v).ok_or(format!(
                        "models.toml : reasoning inconnu « {v} » (auto, off, required, minimal, low, medium, high)"
                    ))?)
                }
                "provider" => {
                    sp.kind = Some(Kind::parse(&v).ok_or(format!("fournisseur inconnu : {v}"))?)
                }
                _ => {}
            }
        }
    }
    specs
        .into_iter()
        .map(|s| {
            if !id_ok(&s.id) {
                return Err(format!("models.toml : identifiant invalide « {} »", s.id));
            }
            entry(d, s)
        })
        .collect()
}

/// Entrée choisie pour une IA : l'identifiant du lobby, sinon la première (ancienne case `true`).
pub fn find<'a>(pool: &'a [Entry], id: Option<&str>) -> &'a Entry {
    id.and_then(|i| pool.iter().find(|e| e.id == i))
        .unwrap_or(&pool[0])
}

/// Contenu de `inbox/models.lua`, lu par le lobby.
pub fn render_lua(pool: &[Entry]) -> String {
    let clean = |s: &str| s.replace(['\'', '\\', '\n', '\r'], " ");
    let mut out = String::from("Models = {\n");
    for e in pool.iter().filter(|e| id_ok(&e.id)) {
        let _ = writeln!(
            out,
            "  {{ id = '{}', label = '{}', icon = '{}' }},",
            e.id,
            clean(&e.label),
            e.icon
        );
    }
    out.push_str("}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> Defaults {
        Defaults {
            kind: Kind::OpenAi,
            base_url: Some("http://localhost:11434/v1".into()),
            key_env: None,
            effort: None,
            extra_body: None,
            max_tokens: 600,
        }
    }

    #[test]
    fn toml_pool_and_lua() {
        let t = "[a]\nmodel = \"qwen3:8b\"\nlabel = \"Qwen 8B\"\n[b/x]\nmodel = \"m2\" # c\nbase_url = \"http://127.0.0.1:1/v1\"\n";
        let p = from_toml(&defaults(), t).unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(p[1].provider.base_url, "http://127.0.0.1:1/v1");
        assert_eq!(find(&p, Some("b/x")).provider.model, "m2");
        assert_eq!(find(&p, Some("zz")).id, "a");
        assert_eq!(find(&p, None).id, "a");
        assert_eq!(
            render_lua(&p),
            "Models = {\n  { id = 'a', label = 'Qwen 8B', icon = 'qwen' },\n  { id = 'b/x', label = 'M2', icon = 'generic' },\n}\n"
        );
    }

    #[test]
    fn reasoning_key_and_registry() {
        let t = "[a]\nmodel = \"m\"\nreasoning = \"required\"\n[b]\nmodel = \"google/gemini-3.5-flash-lite\"\n[c]\nmodel = \"m3\"\n";
        let p = from_toml(&defaults(), t).unwrap();
        assert_eq!(p[0].provider.reasoning, Reasoning::Required);
        // non réglé : le registre conseille
        assert_eq!(p[1].provider.reasoning, Reasoning::Required);
        // inconnu du registre : auto
        assert_eq!(p[2].provider.reasoning, Reasoning::Auto);
        assert!(from_toml(&defaults(), "[a]\nmodel = \"m\"\nreasoning = \"zz\"\n").is_err());
        assert_eq!(
            registry_reasoning("anthropic/claude-haiku-5.5"),
            registry_reasoning("claude-haiku-5-5")
        );
    }

    #[test]
    fn pretty_labels_and_icons() {
        for (m, l) in [
            ("claude-haiku-5-5", "Claude Haiku 5.5"),
            ("anthropic/claude-haiku-5.5", "Claude Haiku 5.5"),
            ("claude-3-5-sonnet-20241022", "Claude 3.5 Sonnet"),
            ("gpt-4o", "GPT 4o"),
            ("qwen3:8b", "Qwen3 8B"),
            ("particle-ai/particle-1:free", "Particle 1 Free"),
            ("openai/gpt-6-luna", "GPT 6 Luna"),
            ("moonshotai/kimi-k3.1-pro", "Kimi K3.1 Pro"),
            ("z-ai/glm-5.3-flash", "GLM 5.3 Flash"),
        ] {
            assert_eq!(pretty_label(m), l, "{m}");
        }
        assert_eq!(guess_icon("claude-haiku-5-5", ""), "claude");
        assert_eq!(guess_icon("x/gemini-2", ""), "gemini");
        assert_eq!(
            guess_icon("m", "https://openrouter.ai/api/v1"),
            "openrouter"
        );
    }

    #[test]
    fn missing_key_and_bad_id() {
        let mut d = defaults();
        d.base_url = Some("https://api.example.com/v1".into());
        d.key_env = Some("WAFL_TEST_NO_SUCH_KEY".into());
        assert!(from_toml(&d, "[a]\nmodel = \"m\"\n")
            .unwrap_err()
            .contains("WAFL_TEST_NO_SUCH_KEY"));
        assert!(from_toml(&defaults(), "[a b]\nmodel = \"m\"\n").is_err());
    }
}
