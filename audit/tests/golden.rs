//! Parité avec `tools/audit.py` : trois parties de référence (log réduit aux lignes utiles à l'audit, section du
//! journal du pont) et leur sortie `audit.py` (`genere` fixé), octet pour octet.
use std::io::Read;

fn golden(id: &str) {
    let dir = format!("{}/tests/fixtures/{id}", env!("CARGO_MANIFEST_DIR"));
    let mut log = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(format!("{dir}/game_{id}.log.gz")).unwrap()).read_to_string(&mut log).unwrap();
    let bridge = std::fs::read_to_string(format!("{dir}/bridge.log")).unwrap();
    let expected = std::fs::read_to_string(format!("{dir}/audit-{id}.expected.xml")).unwrap();
    let got = wafl_llmc_audit::audit(id, &log, Some(&bridge), "2026-12-12T00:00:00Z").unwrap();
    if got != expected {
        let (a, b) = (got.lines().collect::<Vec<_>>(), expected.lines().collect::<Vec<_>>());
        let i = a.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
        panic!("{id}: première différence ligne {}\n got: {:?}\nwant: {:?}", i + 1, a.get(i), b.get(i));
    }
}

#[test]
fn game_28250491() {
    golden("28250491");
}

#[test]
fn game_28254878() {
    golden("28254878");
}

#[test]
fn game_28258445() {
    golden("28258445");
}
