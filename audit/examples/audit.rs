//! Usage : cargo run --release --example audit -- game_N.log [bridge.log] > audit-N.xml
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let log = std::fs::read_to_string(&a[1]).unwrap();
    let id = a[1].rsplit("game_").next().unwrap().trim_end_matches(".log").to_string();
    let bridge = a.get(2).map(|p| std::fs::read_to_string(p).unwrap());
    print!("{}", wafl_llmc_audit::audit(&id, &log, bridge.as_deref(), "2026-12-12T00:00:00Z").unwrap_or_default());
}
