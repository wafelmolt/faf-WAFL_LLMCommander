//! Lancement côte à côte (« side launch ») : `wafl-llm-bridge [options] --jeu JEU [ARGS…]`.
//! Le pont démarre en arrière-plan avec ses options, le jeu est lancé tel quel, et le pont est
//! arrêté quand le jeu se ferme. Même rôle que launcher/wafl-llm-run.sh, sans bash : c'est la
//! voie Windows (une seule ligne dans le client FAF), et elle marche aussi sous Linux.
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

pub const FLAG: &str = "--jeu";

/// Coupe la ligne de commande en (options du pont, commande du jeu) si `--jeu` est présent.
pub fn split(args: &[OsString]) -> Option<(&[OsString], &[OsString])> {
    let pos = args.iter().position(|a| a == FLAG)?;
    Some((&args[..pos], &args[pos + 1..]))
}

/// Dossier du journal : %LOCALAPPDATA%\wafl-llm sous Windows, ~/.local/state/wafl-llm ailleurs.
pub fn state_dir() -> PathBuf {
    let env = |k| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if cfg!(windows) {
        if let Some(d) = env("LOCALAPPDATA") {
            return d.join("wafl-llm");
        }
    }
    env("XDG_STATE_HOME")
        .unwrap_or_else(|| super::home().join(".local").join("state"))
        .join("wafl-llm")
}

fn stamp() -> String {
    let s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (d, t) = (s / 86400, s % 86400);
    // date civile (UTC) depuis le nombre de jours, algorithme de Howard Hinnant
    let z = d as i64 + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        t / 3600,
        t % 3600 / 60,
        t % 60
    )
}

/// Lance le pont puis le jeu ; rend le code de sortie du jeu.
pub fn run(bridge_args: &[OsString], game: &[OsString]) -> i32 {
    let Some((exe, game_args)) = game.split_first() else {
        eprintln!("{FLAG} attend la commande du jeu (dans le client FAF : … {FLAG} \"%s\")");
        return 2;
    };
    let dir = state_dir();
    let _ = fs::create_dir_all(&dir);
    let log_path = dir.join("bridge.log");
    let log = OpenOptions::new().create(true).append(true).open(&log_path);
    let note = |msg: String| {
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path) {
            let _ = writeln!(f, "=== {} : {msg} ===", stamp());
        }
    };
    let mut bridge = match (std::env::current_exe(), log) {
        (Ok(me), Ok(f)) => {
            note(format!("lancement du pont ({})", me.display()));
            let mut cmd = Command::new(me);
            cmd.args(bridge_args).stdin(Stdio::null()).env(super::sesslog::ENV, &dir);
            match f.try_clone() {
                Ok(f2) => cmd.stdout(f2).stderr(f),
                Err(_) => cmd.stdout(Stdio::null()).stderr(Stdio::null()),
            };
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW : pas de fenêtre en plus
            }
            match cmd.spawn() {
                Ok(c) => Some(c),
                Err(e) => {
                    note(format!("pont non lancé ({e}) : jeu lancé sans lui"));
                    None
                }
            }
        }
        _ => {
            eprintln!(
                "[WAFL] journal {} inaccessible : jeu lancé sans le pont",
                log_path.display()
            );
            None
        }
    };
    let code = match Command::new(exe).args(game_args).status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            note(format!("jeu non lancé ({}) : {e}", exe.to_string_lossy()));
            eprintln!("[WAFL] jeu non lancé ({}) : {e}", exe.to_string_lossy());
            1
        }
    };
    if let Some(b) = bridge.as_mut() {
        let _ = b.kill();
        let _ = b.wait();
        note(format!("jeu fermé (code {code}), pont arrêté"));
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_at_flag() {
        let a: Vec<OsString> = [
            "--mode",
            "ecoute",
            "--jeu",
            "C:\\FA\\ForgedAlliance.exe",
            "/init",
            "x",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        let (b, g) = split(&a).unwrap();
        assert_eq!(b.len(), 2);
        assert_eq!(g[0], "C:\\FA\\ForgedAlliance.exe");
        assert_eq!(g.len(), 3);
        assert!(split(&a[..2]).is_none());
    }

    #[test]
    fn stamp_shape() {
        let s = stamp();
        assert_eq!(s.len(), 23, "{s}");
        assert!(s.starts_with("20"));
    }
}
