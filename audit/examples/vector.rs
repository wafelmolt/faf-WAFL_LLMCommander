//! Usage : cargo run --release --example vector -- input.json > expected.json   (sortie de `run` pour une entrée)
fn main() {
    let input = std::fs::read(std::env::args().nth(1).unwrap()).unwrap();
    println!("{}", wafl_llmc_audit::run_json(&input));
}
