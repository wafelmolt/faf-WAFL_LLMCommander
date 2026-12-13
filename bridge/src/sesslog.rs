//! Journal par partie : sous le lanceur (`--jeu`), `bridge.log` garde les messages généraux du
//! pont (lancement, arrêt) et, dès que le pont a trouvé la partie en cours, stdout/stderr sont
//! redirigés vers `bridge_<id>.log` (même dossier). Sans la variable d'environnement posée par
//! le lanceur (pont lancé à la main), rien ne change : la sortie reste sur le terminal.
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

/// Dossier des journaux, posé par le lanceur dans l'environnement du pont.
pub const ENV: &str = "WAFL_BRIDGE_LOG_DIR";

/// Id de partie d'un `game_<id>.log`.
pub fn game_id(path: &Path) -> Option<String> {
    let n = path.file_name()?.to_str()?;
    let id = n.strip_prefix("game_")?.strip_suffix(".log")?;
    (!id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric())).then(|| id.to_string())
}

/// Journal de la session `id` dans `dir`.
pub fn session_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("bridge_{id}.log"))
}

/// Redirige stdout et stderr vers `bridge_<id>.log` si le lanceur l'a demandé. Rend le chemin.
pub fn switch(path: &Path) -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os(ENV).filter(|v| !v.is_empty())?);
    let file = session_path(&dir, &game_id(path)?);
    let f = OpenOptions::new().create(true).append(true).open(&file).ok()?;
    redirect(&f);
    // la poignée doit rester ouverte : elle sert maintenant de stdout/stderr (une fuite par partie)
    std::mem::forget::<File>(f);
    Some(file)
}

#[cfg(unix)]
fn redirect(f: &File) {
    use std::os::fd::AsRawFd;
    extern "C" {
        fn dup2(old: i32, new: i32) -> i32;
    }
    // SAFETY : dup2 sur un descripteur valide ; 1 et 2 sont stdout et stderr
    unsafe {
        dup2(f.as_raw_fd(), 1);
        dup2(f.as_raw_fd(), 2);
    }
}

#[cfg(windows)]
fn redirect(f: &File) {
    use std::os::windows::io::AsRawHandle;
    extern "system" {
        fn SetStdHandle(id: u32, h: *mut core::ffi::c_void) -> i32;
    }
    // SAFETY : poignée valide ; STD_OUTPUT_HANDLE = -11, STD_ERROR_HANDLE = -12
    unsafe {
        SetStdHandle(-11i32 as u32, f.as_raw_handle());
        SetStdHandle(-12i32 as u32, f.as_raw_handle());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids() {
        assert_eq!(game_id(Path::new("/x/game_28265575.log")).as_deref(), Some("28265575"));
        assert_eq!(game_id(Path::new("game_.log")), None);
        assert_eq!(game_id(Path::new("foo.log")), None);
        assert_eq!(session_path(Path::new("/s"), "7"), Path::new("/s/bridge_7.log"));
    }
}
