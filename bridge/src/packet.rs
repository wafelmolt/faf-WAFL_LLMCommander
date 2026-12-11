//! Paquets d'état du sim : `WAFLLLM Y<type><schéma><seq : 2 lettres><lettres base 52>` (issue #76).
//! type `F` = état complet, `D` = delta (patch) ; schéma `R` = JSON brut, `L` = LZ77 puis base 52 ; seq = numéro modulo 2704.
//! Le pont reconstruit l'état complet ici ; le reste du code ne voit que des lignes `{"k":"state",…}` comme avant.
//! Format côté sim : `mod/WAFL_LLMCommander/lua/Json.lua` (Diff, LzCompress, EmitPacket).

use serde_json::{Map, Value};

const SEQ_MOD: u32 = 52 * 52;

/// Octets d'un texte en lettres seules (base 52, 3 octets pour 5 lettres, zéros de remplissage de fin retirés).
pub fn decode_letters(letters: &str) -> Result<Vec<u8>, String> {
    if letters.len() % 5 != 0 {
        return Err(format!("longueur {} non multiple de 5", letters.len()));
    }
    let mut bytes = Vec::with_capacity(letters.len() / 5 * 3);
    for group in letters.as_bytes().chunks(5) {
        let mut v: u32 = 0;
        for &c in group {
            v = v * 52 + u32::from(letter(c)?);
        }
        bytes.extend_from_slice(&[(v >> 16) as u8, (v >> 8) as u8, v as u8]);
    }
    while bytes.last() == Some(&0) {
        bytes.pop();
    }
    Ok(bytes)
}

fn letter(c: u8) -> Result<u8, String> {
    match c {
        b'A'..=b'Z' => Ok(c - b'A'),
        b'a'..=b'z' => Ok(c - b'a' + 26),
        _ => Err(format!("caractère {:?} hors alphabet", c as char)),
    }
}

/// LZ77 de `LzCompress` (Json.lua) : jeton < 128 = (jeton + 1) octets littéraux ; sinon copie de (jeton - 125) octets
/// depuis `décalage` octets en arrière (2 octets, recouvrement permis).
pub fn lz_decode(b: &[u8]) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::with_capacity(b.len() * 4);
    let mut i = 0;
    while i < b.len() {
        let t = b[i] as usize;
        i += 1;
        if t < 128 {
            let lit = b.get(i..i + t + 1).ok_or("littéral tronqué")?;
            out.extend_from_slice(lit);
            i += t + 1;
        } else {
            let off = b.get(i..i + 2).ok_or("décalage tronqué")?;
            let off = usize::from(off[0]) * 256 + usize::from(off[1]);
            i += 2;
            if off == 0 || off > out.len() {
                return Err(format!("décalage {off} hors tampon ({})", out.len()));
            }
            for _ in 0..t - 125 {
                out.push(out[out.len() - off]);
            }
        }
    }
    Ok(out)
}

/// Applique un patch de `Json.Diff` : un objet portant `~` (liste des clés supprimées) est fusionné récursivement ;
/// un objet portant `~a` patche une liste élément par élément (clés = indices à partir de 1) ; toute autre valeur remplace l'ancienne.
pub fn apply_patch(base: &mut Value, patch: &Value) {
    let Some(p) = patch.as_object() else {
        *base = patch.clone();
        return;
    };
    if p.contains_key("~a") {
        if let Some(list) = base.as_array_mut() {
            for (k, v) in p.iter().filter(|(k, _)| *k != "~a") {
                if let Some(e) = k.parse::<usize>().ok().and_then(|i| list.get_mut(i.wrapping_sub(1))) {
                    apply_patch(e, v);
                }
            }
        }
        return;
    }
    if !p.contains_key("~") {
        *base = patch.clone();
        return;
    }
    if !base.is_object() {
        *base = Value::Object(Map::new());
    }
    let obj = base.as_object_mut().expect("objet");
    // `~` : liste vide encodée `[]` côté sim (table vide), ou liste de clés
    for k in p["~"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        obj.remove(k);
    }
    for (k, v) in p.iter().filter(|(k, _)| *k != "~") {
        apply_patch(obj.entry(k.clone()).or_insert(Value::Null), v);
    }
}

/// `armies` et `intel` arrivent en cartes indexées par numéro d'armée : retour aux listes triées par numéro.
fn maps_to_lists(state: &Value) -> Value {
    let mut v = state.clone();
    for key in ["armies", "intel"] {
        if let Some(m) = v[key].as_object() {
            let mut e: Vec<(i64, Value)> = m.iter().map(|(k, x)| (k.parse().unwrap_or(i64::MAX), x.clone())).collect();
            e.sort_by_key(|(n, _)| *n);
            v[key] = Value::Array(e.into_iter().map(|(_, x)| x).collect());
        }
    }
    v["k"] = Value::from("state");
    v
}

pub enum Out {
    /// État complet reconstruit (ligne `state` à transmettre).
    State(Value),
    /// Trou de séquence, ou delta sans base : deltas ignorés, un état complet est à redemander au sim.
    Gap,
}

#[derive(Default)]
pub struct Rebuilder {
    state: Option<Value>,
    seq: u32,
    /// Une demande d'état complet est déjà partie : pas la peine de la répéter à chaque delta ignoré.
    asked: bool,
}

impl Rebuilder {
    pub fn reset(&mut self) {
        *self = Rebuilder::default();
    }

    /// `payload` = ce qui suit `Y` dans la ligne.
    pub fn handle(&mut self, payload: &str) -> Result<Option<Out>, String> {
        let h = payload.as_bytes();
        if h.len() < 4 {
            return Err("en-tête trop court".into());
        }
        let seq = u32::from(letter(h[2])?) * 52 + u32::from(letter(h[3])?);
        let body = decode_letters(&payload[4..])?;
        let body = match h[1] {
            b'R' => body,
            b'L' => lz_decode(&body)?,
            c => return Err(format!("schéma {:?} inconnu", c as char)),
        };
        let v: Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
        match h[0] {
            b'F' => self.state = Some(v),
            b'D' => {
                let in_order = self.state.is_some() && seq == (self.seq + 1) % SEQ_MOD;
                if !in_order {
                    self.state = None; // les deltas suivants repartent d'un trou : on attend l'état complet
                    return Ok(self.ask());
                }
                apply_patch(self.state.as_mut().expect("base"), &v);
            }
            c => return Err(format!("type {:?} inconnu", c as char)),
        }
        self.seq = seq;
        self.asked = false;
        Ok(self.state.as_ref().map(|s| Out::State(maps_to_lists(s))))
    }

    fn ask(&mut self) -> Option<Out> {
        if self.asked {
            return None;
        }
        self.asked = true;
        Some(Out::Gap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lz_litteraux_et_copie() {
        // 'a','b','c' littéraux, puis copie de 6 octets 3 en arrière (recouvrement) : abcabcabc
        assert_eq!(lz_decode(&[2, b'a', b'b', b'c', 131, 0, 3]).unwrap(), b"abcabcabc");
        assert!(lz_decode(&[131, 0, 3]).is_err());
        assert!(lz_decode(&[5, b'a']).is_err());
    }

    #[test]
    fn patch_fusion_suppression_remplacement() {
        let mut s = json!({"tick": 1, "armies": {"1": {"i": 1, "dead": false}, "2": {"i": 2}}, "z": [1, 2]});
        let p = json!({"~": [], "tick": 2, "armies": {"~": ["2"], "1": {"~": [], "dead": true}}, "z": [3]});
        apply_patch(&mut s, &p);
        assert_eq!(s, json!({"tick": 2, "armies": {"1": {"i": 1, "dead": true}}, "z": [3]}));
    }

    #[test]
    fn patch_de_liste_element_par_element() {
        let mut s = json!({"z": [{"n": 1, "e": 5}, {"n": 2, "e": 6}], "t": [1, 2]});
        apply_patch(&mut s, &json!({"~": [], "z": {"~a": 1, "2": {"~": [], "n": 3}}, "t": [9]}));
        assert_eq!(s, json!({"z": [{"n": 1, "e": 5}, {"n": 3, "e": 6}], "t": [9]}));
    }

    #[test]
    fn cartes_en_listes_triees() {
        let s = json!({"armies": {"10": {"i": 10}, "2": {"i": 2}}, "intel": {}});
        let v = maps_to_lists(&s);
        assert_eq!(v["armies"], json!([{"i": 2}, {"i": 10}]));
        assert_eq!(v["k"], "state");
    }

    fn lettres(raw: &[u8]) -> String {
        let a = |d: u32| (if d < 26 { b'A' + d as u8 } else { b'a' + d as u8 - 26 }) as char;
        let mut s = String::new();
        for c in raw.chunks(3) {
            let v = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
            s.extend([v / 52 / 52 / 52 / 52, v / 52 / 52 / 52 % 52, v / 52 / 52 % 52, v / 52 % 52, v % 52].map(a));
        }
        s
    }

    fn paquet(kind: char, seq: u32, json: &str) -> String {
        let a = |d: u32| (if d < 26 { b'A' + d as u8 } else { b'a' + d as u8 - 26 }) as char;
        format!("{kind}R{}{}{}", a(seq / 52), a(seq % 52), lettres(format!("{json}\n").as_bytes()))
    }

    #[test]
    fn complet_puis_deltas_puis_trou() {
        let mut r = Rebuilder::default();
        let Some(Out::State(s)) = r.handle(&paquet('F', 2703, r#"{"tick":1,"armies":{"1":{"i":1}},"intel":{}}"#)).unwrap() else { panic!() };
        assert_eq!(s["tick"], 1);
        // la séquence boucle : 2703 -> 0
        let Some(Out::State(s)) = r.handle(&paquet('D', 0, r#"{"~":[],"tick":2}"#)).unwrap() else { panic!() };
        assert_eq!((s["tick"].as_i64(), &s["armies"]), (Some(2), &json!([{"i": 1}])));
        // trou (seq 5 au lieu de 1) : Gap une seule fois, puis silence jusqu'à l'état complet
        assert!(matches!(r.handle(&paquet('D', 5, r#"{"~":[],"tick":3}"#)).unwrap(), Some(Out::Gap)));
        assert!(r.handle(&paquet('D', 6, r#"{"~":[],"tick":4}"#)).unwrap().is_none());
        assert!(matches!(r.handle(&paquet('F', 7, r#"{"tick":5,"armies":{},"intel":{}}"#)).unwrap(), Some(Out::State(_))));
        assert!(matches!(r.handle(&paquet('D', 8, r#"{"~":[],"tick":6}"#)).unwrap(), Some(Out::State(_))));
    }

    #[test]
    fn delta_sans_base() {
        let mut r = Rebuilder::default();
        assert!(matches!(r.handle(&paquet('D', 1, r#"{"~":[]}"#)).unwrap(), Some(Out::Gap)));
    }

    #[test]
    fn complet_lz_ecrit_par_le_sim() {
        // sortie de tools/test_state_packets.lua sous Lua 5.0 (premier paquet : état complet, schéma L)
        let p = "FLzuAFqZuAtVpJAxGXnAPxeTAPwmJAAAYiAtVLgBIeoPAQxICArWJuAupNtAuivOAvlTABBopYAQCACAbGTwAQCaBAuRduAbEzFAQDukAPwrFAAEjxAADVMAXcbEAQomqAQDwQAADaMAupNuBClZjAADGbAzZCtAydoQAZtVsAyqBeAzBPmAAIHYAybImAvOmoAALIyBFUTcBHiPkAAEeoAAFKrAzXgxBBTFMBKYAxAUfDkBHiSBABIDTAzaRsBRXorAQBgSAbGfUAAEhOAzYeVBHiROBIGcHABxLlAVHtOBqgCaAADNsAAKmoAAMohBGRpeAAKaZAWwKCAAKaYAXjvEAzmPGBJbOnAAdETBMQkfAAEvIAAKaaAXzwtBIGjiACbqxAycFwAvQBNBmJuZCMPCoAMGKMBIewbBHiWqAAAxM";
        let mut r = Rebuilder::default();
        let Some(Out::State(s)) = r.handle(p).unwrap() else { panic!() };
        assert_eq!((s["tick"].as_i64(), s["armies"].as_array().map(Vec::len)), (Some(10), Some(2)));
    }
}
