//! Petits outils pour lire les `serde_json::Value` comme le fait `audit.py` (Python) : valeur absente ou nulle =
//! `None`/0, nombres entiers ou flottants gardés tels quels, `str()` de Python pour l'affichage.
use serde_json::Value;

static NULL: Value = Value::Null;

/// `d.get(k)` : `Null` si la clé manque (le sim n'écrit jamais de `null`).
pub fn get<'a>(v: &'a Value, k: &str) -> &'a Value {
    v.get(k).unwrap_or(&NULL)
}

pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

pub fn text(v: &Value, k: &str) -> String {
    match get(v, k) {
        Value::String(s) => s.clone(),
        _ => String::new(),
    }
}

pub fn int(v: &Value, k: &str) -> i64 {
    match get(v, k) {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0),
        _ => 0,
    }
}

pub fn opt_int(v: &Value, k: &str) -> Option<i64> {
    match get(v, k) {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        _ => None,
    }
}

pub fn list<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    get(v, k).as_array().map_or(&[], |a| a.as_slice())
}

/// Nombre Python : `int` ou `float` (la somme de deux `int` reste un `int`, d'où l'affichage `12` ou `12.5`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Num {
    I(i64),
    F(f64),
}

impl Num {
    pub fn of(v: &Value) -> Num {
        match v {
            Value::Number(n) => n.as_i64().map_or_else(|| Num::F(n.as_f64().unwrap_or(0.0)), Num::I),
            Value::Bool(b) => Num::I(*b as i64),
            _ => Num::I(0),
        }
    }
    pub fn get(v: &Value, k: &str) -> Num {
        Num::of(get(v, k))
    }
    pub fn f(self) -> f64 {
        match self {
            Num::I(i) => i as f64,
            Num::F(f) => f,
        }
    }
    pub fn add(self, o: Num) -> Num {
        match (self, o) {
            (Num::I(a), Num::I(b)) => Num::I(a + b),
            (a, b) => Num::F(a.f() + b.f()),
        }
    }
    pub fn sub(self, o: Num) -> Num {
        match (self, o) {
            (Num::I(a), Num::I(b)) => Num::I(a - b),
            (a, b) => Num::F(a.f() - b.f()),
        }
    }
    /// `max(0, self)` de Python (renvoie le premier si égal).
    pub fn max0(self) -> Num {
        if self.f() > 0.0 {
            self
        } else {
            Num::I(0)
        }
    }
    /// `str(x)` de Python.
    pub fn py(self) -> String {
        match self {
            Num::I(i) => i.to_string(),
            Num::F(f) => float_repr(f),
        }
    }
    /// `fmt(x)` de audit.py : flottant à 2 décimales, entier tel quel.
    pub fn fmt(self) -> String {
        match self {
            Num::I(i) => i.to_string(),
            Num::F(f) => format!("{f:.2}"),
        }
    }
}

/// `repr(float)` de Python : plus court aller-retour, exposant sous 1e-4 et dès 1e16.
pub fn float_repr(f: f64) -> String {
    if f == 0.0 {
        return if f.is_sign_negative() { "-0.0" } else { "0.0" }.into();
    }
    let a = f.abs();
    if !(1e-4..1e16).contains(&a) {
        let s = format!("{f:e}"); // 1.5e-7, 1e16
        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
        let e: i32 = e.parse().unwrap_or(0);
        return format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs());
    }
    let s = format!("{f}");
    if s.contains('.') {
        s
    } else {
        format!("{s}.0")
    }
}

/// `str(v)` de Python pour une valeur JSON.
pub fn py_str(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(_) => Num::of(v).py(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// `str(x or '')`.
pub fn py_or_empty(v: &Value) -> String {
    if truthy(v) {
        py_str(v)
    } else {
        String::new()
    }
}

/// `fmt(x)` de audit.py sur une valeur JSON (`None` → vide, flottant → 2 décimales).
pub fn fmt_value(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Number(_) => Num::of(v).fmt(),
        other => py_str(other),
    }
}

/// `str(bool(x)).lower()`.
pub fn flag(v: &Value) -> String {
    truthy(v).to_string()
}

/// `clock(tick)` : h:mm:ss d'un tick (10 par seconde).
pub fn clock(tick: i64) -> String {
    let s = tick.div_euclid(10);
    format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
}

/// Médiane entière de `statistics.median` suivie de `int()`.
pub fn median_int(v: &[i64]) -> i64 {
    let mut s = v.to_vec();
    s.sort_unstable();
    let n = s.len();
    if n % 2 == 1 {
        s[n / 2]
    } else {
        (s[n / 2 - 1] + s[n / 2]) / 2
    }
}

/// Les `n` premiers caractères (`s[:n]`).
pub fn head(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}
