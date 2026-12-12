//! Écriture des lots d'ordres dans `WAFL_LLMCommander/inbox/bNNNNNN.lua`.
//! Le jeu lit ces fichiers avec `doscript` : on écrit donc une table Lua,
//! que le moteur décode nativement, sans parseur à écrire côté jeu.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Une IA parle dans le chat.
    Say {
        army: i64,
        text: String,
        group: &'static str,
    },
    /// Aller-retour de mesure.
    Ping { id: String, army: i64 },
    /// Levier sur une IA (étape 3) : `type` = order | give | focus | posture,
    /// champs texte (le sim convertit les nombres avec tonumber).
    Lever {
        army: i64,
        kind: &'static str,
        fields: Vec<(&'static str, String)>,
    },
    /// Annonce du modèle qui pilote une IA (chat « tous » au début de partie ; étiquette sur l'ACU).
    Announce {
        army: i64,
        label: String,
        icon: String,
        text: String,
    },
    /// Marqueurs des cibles virtuelles (issue #114) posés au nom de `army` : la liste COMPLÈTE à afficher
    /// (le sim ajoute, déplace et retire par différence) ; liste vide = tout retirer.
    Marks {
        army: i64,
        items: Vec<(i64, i64, String)>,
    },
    /// Demande d'un état complet immédiat (après un trou dans les deltas, issue #76).
    State,
}

/// Chaîne Lua 5.0 : on échappe guillemets, antislash et caractères de contrôle.
/// Les octets UTF-8 passent tels quels (le chat de FA est en UTF-8).
fn lua_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            '\t' => out.push(' '),
            c if (c as u32) < 32 || c as u32 == 127 => {
                out.push_str(&format!("\\{:03}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn render(seq: u64, actions: &[Action]) -> String {
    let mut s = String::new();
    s.push_str("-- ecrit par wafl-llm-bridge, ne pas modifier\n");
    s.push_str(&format!("Batch = {{\n  seq = {seq},\n  actions = {{\n"));
    for a in actions {
        match a {
            Action::Say { army, text, group } => s.push_str(&format!(
                "    {{ type = \"say\", army = {army}, group = {}, text = {} }},\n",
                lua_str(group),
                lua_str(text)
            )),
            Action::Ping { id, army } => s.push_str(&format!(
                "    {{ type = \"ping\", id = {}, army = {army} }},\n",
                lua_str(id)
            )),
            Action::Lever { army, kind, fields } => {
                s.push_str(&format!("    {{ type = {}, army = {army}", lua_str(kind)));
                for (k, v) in fields {
                    s.push_str(&format!(", {k} = {}", lua_str(v)));
                }
                s.push_str(" },\n");
            }
            Action::Announce { army, label, icon, text } => s.push_str(&format!(
                "    {{ type = \"announce\", army = {army}, label = {}, icon = {}, text = {} }},\n",
                lua_str(label),
                lua_str(icon),
                lua_str(text)
            )),
            Action::Marks { army, items } => {
                s.push_str(&format!("    {{ type = \"vmarks\", army = {army}, items = {{"));
                for (x, z, text) in items {
                    s.push_str(&format!(" {{ x = {x}, z = {z}, text = {} }},", lua_str(text)));
                }
                s.push_str(" } },\n");
            }
            Action::State => s.push_str("    { type = \"state\" },\n"),
        }
    }
    s.push_str("  },\n}\n");
    s
}

pub struct Inbox {
    dir: PathBuf,
}

impl Inbox {
    pub fn new(dir: PathBuf) -> Self {
        Inbox { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Écriture atomique : fichier temporaire puis renommage, pour que le jeu
    /// ne lise jamais un fichier à moitié écrit.
    pub fn write(&self, seq: u64, actions: &[Action]) -> io::Result<PathBuf> {
        let name = format!("b{seq:06}.lua");
        let tmp = self.dir.join(format!("b{seq:06}.tmp"));
        let path = self.dir.join(&name);
        fs::write(&tmp, render(seq, actions))?;
        fs::rename(&tmp, &path)?;
        Ok(path)
    }

    /// Supprime un lot déjà lu par le jeu (le dossier ne grossit plus pendant la partie).
    pub fn remove(&self, seq: u64) {
        let _ = fs::remove_file(self.dir.join(format!("b{seq:06}.lua")));
    }

    /// Vide les lots d'une partie précédente (ne touche qu'à bNNNNNN.lua / .tmp).
    pub fn clean(&self) -> io::Result<usize> {
        let mut n = 0;
        for e in fs::read_dir(&self.dir)?.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let ours = name.len() == 11
                && name.starts_with('b')
                && (name.ends_with(".lua") || name.ends_with(".tmp"))
                && name[1..7].chars().all(|c| c.is_ascii_digit());
            if ours && fs::remove_file(e.path()).is_ok() {
                n += 1;
            }
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn escapes() {
        assert_eq!(lua_str("a\"b\\c\nd"), "\"a\\\"b\\\\c\\nd\"");
        assert_eq!(lua_str("é\u{1}"), "\"é\\001\"");
    }

    #[test]
    fn marks_render() {
        let r = render(3, &[Action::Marks { army: 2, items: vec![(10, 20, "Eco 3k".into())] }, Action::Marks { army: 4, items: vec![] }]);
        assert!(r.contains("{ type = \"vmarks\", army = 2, items = { { x = 10, z = 20, text = \"Eco 3k\" }, } },"));
        assert!(r.contains("{ type = \"vmarks\", army = 4, items = { } },"));
    }

}
