//! Document `audit-<id>.xml` (schéma `tools/audit-1.1.xsd`) : arbre minimal sérialisé comme `xml.etree.ElementTree`
//! (`<a x="1" />` pour un élément vide, indentation de `ET.indent`), pour garder la même sortie qu'audit.py.
use crate::analyze::{Audit, CATS};
use crate::bridge::Bridge;
use crate::game::{Game, TICKS};
use crate::py::{self, flag, fmt_value, get, int, list, median_int, py_or_empty, py_str, text, Num};
use serde_json::Value;

const SCHEMA_VERSION: &str = "1.1";
const NS: &str = "urn:wafl:llmcommander:audit:1";

pub struct El {
    tag: &'static str,
    attrs: Vec<(String, String)>,
    text: Option<String>,
    tail: Option<String>,
    kids: Vec<El>,
}

impl El {
    fn new(tag: &'static str) -> El {
        El { tag, attrs: vec![], text: None, tail: None, kids: vec![] }
    }
    fn at(mut self, k: &str, v: impl Into<String>) -> El {
        self.attrs.push((k.to_string(), v.into()));
        self
    }
    fn txt(mut self, t: impl Into<String>) -> El {
        self.text = Some(t.into());
        self
    }
    fn set(&mut self, k: &str, v: impl Into<String>) {
        self.attrs.push((k.to_string(), v.into()));
    }
    fn add(&mut self, e: El) {
        self.kids.push(e);
    }
}

fn esc_text(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn esc_attr(s: &str) -> String {
    esc_text(s).replace('"', "&quot;").replace('\n', "&#10;").replace('\r', "&#13;").replace('\t', "&#09;")
}

fn blank(t: &Option<String>) -> bool {
    t.as_deref().is_none_or(|t| t.trim().is_empty())
}

/// `ET.indent(root)` : deux espaces par niveau ; les textes non vides existants sont gardés.
fn indent(e: &mut El, level: usize) {
    if e.kids.is_empty() {
        return;
    }
    let child = format!("\n{}", "  ".repeat(level + 1));
    if blank(&e.text) {
        e.text = Some(child.clone());
    }
    for k in &mut e.kids {
        indent(k, level + 1);
        if blank(&k.tail) {
            k.tail = Some(child.clone());
        }
    }
    if let Some(last) = e.kids.last_mut() {
        last.tail = Some(format!("\n{}", "  ".repeat(level)));
    }
}

fn write(e: &El, out: &mut String) {
    out.push('<');
    out.push_str(e.tag);
    for (k, v) in &e.attrs {
        out.push_str(&format!(" {k}=\"{}\"", esc_attr(v)));
    }
    if e.text.as_deref().is_some_and(|t| !t.is_empty()) || !e.kids.is_empty() {
        out.push('>');
        out.push_str(&esc_text(e.text.as_deref().unwrap_or("")));
        for k in &e.kids {
            write(k, out);
        }
        out.push_str(&format!("</{}>", e.tag));
    } else {
        out.push_str(" />");
    }
    if let Some(t) = e.tail.as_deref().filter(|t| !t.is_empty()) {
        out.push_str(&esc_text(t));
    }
}

fn b(v: bool) -> &'static str {
    if v { "true" } else { "false" }
}

/// `str(d.get(k, 0))`.
fn s0(v: &Value, k: &str) -> String {
    if v.get(k).is_none_or(Value::is_null) { "0".into() } else { py_str(get(v, k)) }
}

fn army_model(a: &Audit, x: &Value) -> String {
    let i = int(x, "i");
    if !a.g.llm_ais.contains(&i) {
        return String::new();
    }
    let labels = a.b.and_then(|b| b.ia_model.get(&text(x, "nick")));
    if let Some(l) = labels.filter(|l| !l.is_empty()) {
        return l.iter().cloned().collect::<Vec<_>>().join(" | ");
    }
    x.get("llm").and_then(Value::as_str).unwrap_or("").to_string()
}

fn losses(at: El, after: &Option<(Num, Num)>, before: &Option<(Num, Num)>) -> El {
    let mut at = at;
    if let Some(a) = after {
        at = at.at("pertesNous", a.0.py()).at("pertesAdversaire", a.1.py());
    }
    if let Some(x) = before {
        at = at.at("pertesNousAvant", x.0.py()).at("pertesAdversaireAvant", x.1.py());
    }
    at
}

pub fn to_xml(a: &Audit, game_id: &str, now: &str) -> String {
    let (g, br): (&Game, Option<&Bridge>) = (a.g, a.b);
    let mut root = El::new("audit")
        .at("xmlns", NS)
        .at("schemaVersion", SCHEMA_VERSION)
        .at("partie", game_id)
        .at("genere", now);
    let mut source = El::new("source").at("log", format!("game_{game_id}.log")).at("pont", if br.is_some() { "oui" } else { "non" });
    let mut extra: Vec<(&str, String)> = vec![("versionMod", g.mod_version.clone().unwrap_or_default())];
    if let Some(br) = br {
        extra.extend(br.banner.iter().map(|(k, v)| (*k, v.clone())));
    }
    for (k, v) in extra.into_iter().filter(|(_, v)| !v.is_empty()) {
        source.set(k, v);
    }
    root.add(source);
    let mut arm = El::new("armees");
    for x in &g.armies {
        let mut e = El::new("armee")
            .at("i", py_str(get(x, "i")))
            .at("nom", if x.get("nick").is_some() { py_str(get(x, "nick")) } else { "?".into() })
            .at("humain", flag(get(x, "human")))
            .at("llm", b(g.llm_ais.contains(&int(x, "i"))))
            .at("allies", list(x, "allies").iter().map(py_str).collect::<Vec<_>>().join(" "));
        let m = army_model(a, x);
        if !m.is_empty() {
            e.set("modele", m);
        }
        if let Some(pv) = a.b.and_then(|b| b.ia_providers.get(&text(x, "nick"))) {
            e.set("fournisseur", pv.iter().map(|(k, n)| format!("{k} ×{n}")).collect::<Vec<_>>().join(" | "));
        }
        arm.add(e);
    }
    root.add(arm);
    if let Some(p) = &a.perf {
        let mut pe = El::new("performance")
            .at("duree", p.duration.to_string())
            .at("heapFinal", format!("{:.0}", p.heap_final))
            .at("heapMax", format!("{:.0}", p.heap_max))
            .at("fin", p.end);
        for (game, speed, heap) in &p.rows {
            pe.add(El::new("echantillon").at("jeu", game.to_string()).at("vitesse", format!("{speed:.2}")).at("heap", format!("{heap:.0}")));
        }
        root.add(pe);
    }
    let mut pont = El::new("pont")
        .at("lots", g.sent.to_string())
        .at("appliques", g.acks.to_string())
        .at("refuses", g.bad.to_string())
        .at("erreursLua", g.errors.to_string());
    if !g.ack_lat.is_empty() {
        let lat = g.ack_lat.iter().sum::<i64>() as f64 / g.ack_lat.len() as f64 / TICKS as f64;
        pont.set("latenceMoyenne", format!("{lat:.1}"));
    }
    root.add(pont);
    if let Some(br) = br {
        root.add(llm(a, br));
    }
    let mut lv = El::new("leviers").at("marqueurs", g.levers.iter().filter(|l| py::truthy(get(l, "quiet"))).count().to_string());
    for l in g.levers.iter().filter(|l| !py::truthy(get(l, "quiet"))) {
        let mut el = El::new("levier")
            .at("t", int(l, "tick").to_string())
            .at("ia", py_str(get(l, "army")))
            .at("type", py_str(get(l, "type")))
            .at("arg", py_or_empty(get(l, "arg")))
            .at("cible", py_or_empty(get(l, "target")))
            .at("ok", flag(get(l, "ok")))
            .at("raison", py_or_empty(get(l, "why")));
        if py::truthy(get(l, "group")) {
            el = el.at("groupe", py_str(get(l, "group")));
        }
        lv.add(el);
    }
    root.add(lv);
    let mut dl = El::new("dialogue").at("messagesIA", a.ours.len().to_string());
    for &(mi, ri) in &a.requests {
        let m = &g.chat[mi];
        let mut e = El::new("demande").at("t", int(m, "tick").to_string()).at("joueur", if m.get("from").is_some() { py_str(get(m, "from")) } else { "?".into() })
            .at("repondu", b(ri.is_some()));
        if let Some(ri) = ri {
            e.set("delai", format!("{:.1}", (int(&g.chat[ri], "tick") - int(m, "tick")) as f64 / TICKS as f64));
        }
        e.text = Some(text(m, "text"));
        if let Some(ri) = ri {
            e.add(El::new("reponse").txt(text(&g.chat[ri], "text")));
        }
        dl.add(e);
    }
    for &(si, ri) in &a.signals {
        let s = &g.signals[si];
        let who = s.get("army").and_then(Value::as_i64).and_then(|i| g.nick.get(&i)).cloned().unwrap_or_else(|| "?".into());
        dl.add(El::new("signal").at("t", int(s, "tick").to_string()).at("joueur", who)
            .at("type", text(s, "type")).at("zone", text(s, "zone")).at("commente", b(ri.is_some())));
    }
    root.add(dl);
    let mut tc = El::new("tactique");
    for o in &a.orders {
        let l = &g.levers[o.lever];
        let strike = text(l, "arg") == "strike";
        let weak = strike && o.n[0].is_some_and(|x| x.f() <= crate::analyze::WEAK_ZONE as f64);
        let at = El::new("ordre")
            .at("t", int(l, "tick").to_string()).at("ia", py_str(get(l, "army"))).at("type", py_str(get(l, "arg"))).at("zone", o.zone.clone())
            .at("ennemisAvant", o.n[0].map_or(String::new(), Num::fmt))
            .at("ennemis60s", o.n[1].map_or(String::new(), Num::fmt))
            .at("ennemis120s", o.n[2].map_or(String::new(), Num::fmt))
            .at("faible", b(weak));
        tc.add(losses(at, &o.after, &o.before));
    }
    for gp in &a.gap_list {
        let at = El::new("creux").at("ia", gp.ai.to_string()).at("debut", gp.t0.to_string()).at("fin", gp.t1.to_string())
            .at("duree", ((gp.t1 - gp.t0) / TICKS).to_string());
        let mut at = at;
        if let Some(l) = gp.loss {
            at = at.at("pertesNous", l.0.py()).at("pertesAdversaire", l.1.py());
        }
        tc.add(at);
    }
    for t in &a.threats {
        tc.add(El::new("menace").at("debut", t.start.to_string()).at("fin", t.end.to_string())
            .at("ia", t.ai.map_or("None".into(), |x| x.to_string())).at("base", t.base.map_or("None".into(), |x| x.to_string()))
            .at("zone", py_or_empty(&t.zone)).at("pic", t.peak.py()).at("reaction", t.react));
    }
    root.add(tc);
    let mut sg = El::new("strategie");
    for d in &a.decisions {
        let l = &g.levers[d.lever];
        let mut e = El::new("decision").at("t", int(l, "tick").to_string()).at("ia", py_str(get(l, "army")))
            .at("type", py_str(get(l, "type"))).at("valeur", py_or_empty(get(l, "arg")));
        if let Some(before) = &d.before {
            for (c, cat) in CATS.iter().enumerate() {
                let mut f = El::new("force").at("categorie", *cat).at("nous", before[c].0.py()).at("ennemisVus", before[c].1.py())
                    .at("ennemisReels", before[c].2.py());
                if let Some(after) = &d.after {
                    f = f.at("nousApres3min", after[c].0.py()).at("ennemisReelsApres3min", after[c].2.py());
                }
                e.add(f);
            }
        }
        sg.add(e);
    }
    root.add(sg);
    let mut rs = El::new("renseignement");
    for (ai, res) in &a.intel {
        let mut e = El::new("ia").at("i", ai.to_string());
        for (c, v) in res.iter().enumerate() {
            if let Some(v) = v {
                e.add(El::new("vu").at("categorie", CATS[c]).at("part", format!("{v:.2}")));
            }
        }
        rs.add(e);
    }
    root.add(rs);
    if !a.acu_list.is_empty() || !g.acu_deaths.is_empty() {
        root.add(acus(a));
    }
    if let Some(br) = br {
        let _ = br;
        if !a.repli_events.is_empty() || a.repli_sim.iter().any(|(_, v)| *v != 0) {
            root.add(replis(a));
        }
    }
    if !a.target_list.is_empty() {
        let mut ci = El::new("cibles").at("changements", a.target_list.len().to_string()).at("cibles", a.target_last.len().to_string());
        for ((eq, id), (i, n)) in &a.target_last {
            let x = &a.target_list[*i];
            ci.add(El::new("cible").at("equipe", eq.to_string()).at("id", id.clone()).at("etat", x.etat.clone()).at("changements", n.to_string()).txt(x.detail.clone()));
        }
        root.add(ci);
    }
    let mut cs = El::new("constats");
    let rank = |l: &str| match l { "haute" => 0, "moyenne" => 1, _ => 2 };
    let mut fs: Vec<&crate::analyze::Finding> = a.findings.iter().collect();
    fs.sort_by_key(|f| (rank(f.level), f.tick));
    for f in fs {
        cs.add(El::new("constat").at("gravite", f.level).at("code", f.code).at("t", f.tick.to_string()).txt(f.text.clone()));
    }
    root.add(cs);
    indent(&mut root, 0);
    let mut out = String::from("<?xml version='1.0' encoding='utf-8'?>\n");
    write(&root, &mut out);
    out.push('\n');
    out
}

fn llm(a: &Audit, br: &Bridge) -> El {
    let mut le = El::new("llm")
        .at("appels", br.calls.values().sum::<i64>().to_string())
        .at("ras", br.ras.to_string())
        .at("promessesRetirees", br.removed.to_string())
        .at("refus429", br.r429.to_string())
        .at("cout", format!("{:.4}", br.cost));
    if let Some(m) = crate::bridge::first_median(br) {
        le.set("premierTexteMedian", m.to_string());
    }
    if !br.providers.is_empty() {
        le.set("fournisseur", br.providers.iter().map(|(k, n)| format!("{k} ×{n}")).collect::<Vec<_>>().join(" | "));
    }
    for (k, n) in &br.calls {
        for refl in [false, true] {
            let Some(st) = br.lat.get(&(k.clone(), refl)) else { continue };
            let mut at = El::new("appel").at("type", k.clone()).at("n", (if st.first.is_empty() { *n } else { st.first.len() as i64 }).to_string());
            if refl {
                at.set("reflexion", "true");
            }
            if !st.first.is_empty() {
                at.set("premierTexteMedian", median_int(&st.first).to_string());
                at.set("premierTexteMax", st.first.iter().max().unwrap().to_string());
            }
            if !st.prompt.is_empty() {
                at.set("jetonsPromptMedian", median_int(&st.prompt).to_string());
            }
            if !st.billed.is_empty() {
                at.set("jetonsEntreeMedian", median_int(&st.billed).to_string());
            }
            le.add(at);
        }
    }
    for [ia, modele, kind, t, entree, sortie, cout] in &br.spend {
        let mut e = El::new("coutAppel").at("ia", ia.clone()).at("modele", modele.clone()).at("type", kind.clone()).at("t", t.clone())
            .at("entree", entree.clone()).at("sortie", sortie.clone());
        if cout != "?" {
            e.set("cout", cout.clone());
        }
        le.add(e);
    }
    for (label, n_err) in &a.model_rows {
        let st = &br.models[label];
        let mut me = El::new("modele").at("nom", label.clone()).at("appels", st.calls.to_string()).at("reussites", st.ok.to_string())
            .at("erreursHttp", n_err.to_string()).at("reessais", st.retries.to_string());
        if !st.providers.is_empty() {
            me.set("fournisseur", st.providers.iter().cloned().collect::<Vec<_>>().join(" | "));
        }
        for (code, (n, msg)) in &st.http {
            me.add(El::new("erreur").at("code", code.clone()).at("n", n.to_string()).txt(msg.clone()));
        }
        le.add(me);
    }
    le
}

fn acus(a: &Audit) -> El {
    let g = a.g;
    let nick = |v: &Value| v.get("army").and_then(Value::as_i64).and_then(|i| g.nick.get(&i)).cloned().unwrap_or_else(|| "?".into());
    let mut ac = El::new("acus");
    for v in &a.acu_list {
        let nom = if py::truthy(get(v, "nick")) { py_str(get(v, "nick")) } else { nick(v) };
        let mut e = El::new("acu").at("e", py_str(get(v, "e"))).at("ia", py_str(get(v, "army"))).at("nom", nom)
            .at("blueprint", py_str(get(v, "bp"))).at("legacy", flag(get(v, "legacy")))
            .at("coutAmeliorations", s0(v, "cost")).at("valeurTactique", s0(v, "tact")).at("pv", s0(v, "hp")).at("pvMax", s0(v, "maxhp"))
            .at("dps", s0(v, "dps")).at("s", s0(v, "s")).at("valeurPerte", s0(v, "value_loss")).at("victoire", py_or_empty(get(v, "victory")))
            .at("t", s0(v, "tick"));
        for en in list(v, "enh") {
            e.add(El::new("amelioration").at("nom", py_str(get(en, "n"))).at("masse", s0(en, "m")).at("classe", py_str(get(en, "c"))));
        }
        ac.add(e);
    }
    for d in &g.acu_deaths {
        let nom = if py::truthy(get(d, "nick")) { py_str(get(d, "nick")) } else { "?".into() };
        let mut mort = El::new("mort").at("t", s0(d, "tick")).at("ia", py_str(get(d, "army"))).at("nom", nom)
            .at("blueprint", py_str(get(d, "bp"))).at("legacy", flag(get(d, "legacy")))
            .at("ameliorations", list(d, "enh").len().to_string()).at("coutAmeliorations", s0(d, "cost")).at("s", s0(d, "s"))
            .at("pvPourcent", fmt_value(get(d, "hp_frac"))).at("zone", py_or_empty(get(d, "zone"))).at("valeurPerte", s0(d, "value_loss"))
            .at("critique", flag(get(d, "critical"))).at("detruiteFenetre", s0(d, "own_delta")).at("rythmeNormal", s0(d, "base"))
            .at("explosion", s0(d, "blast")).at("bilan", s0(d, "net")).at("ennemisProches", s0(d, "foes_n"))
            .at("masseEnnemisProches", s0(d, "foes_mass")).at("poussee", flag(get(d, "push"))).at("detection", py_or_empty(get(d, "how")));
        // trajectoire des dernières secondes (issue #162) : PV %, ordre en tête, appelants M28
        for r in list(d, "trace") {
            mort.add(El::new("trace").at("t", s0(r, "t")).at("pvPourcent", fmt_value(get(r, "hp")))
                .at("ordre", py_or_empty(get(r, "cmd"))).at("appelants", py_or_empty(get(r, "ord"))).at("fuite", py_or_empty(get(r, "ttd")))
                .at("x", s0(r, "x")).at("z", s0(r, "z")));
        }
        ac.add(mort);
    }
    ac
}

fn replis(a: &Audit) -> El {
    let g = a.g;
    let mut rp = El::new("replis");
    for (k, v) in &a.repli_sim {
        rp.set(k, v.to_string());
    }
    for bl in &a.repli_bilan {
        let mut e = El::new("bilan").at("nature", bl.nature);
        for (k, v) in &bl.vals {
            e.set(k, v.to_string());
        }
        rp.add(e);
    }
    for ev in &a.repli_events {
        let mut e = El::new("evenement").at("nature", ev.nature).at("evt", ev.evt.clone()).at("nom", ev.nick.clone()).at("groupe", ev.groupe.clone());
        if let Some(ia) = ev.ia.filter(|i| *i != 0) {
            e.set("ia", ia.to_string());
        }
        if let Some(t) = ev.field("t") {
            e.set("s", t);
        }
        for k in ["r", "seuil", "sortie", "via", "raison", "part", "n", "est", "uid", "succ", "from"] {
            if let Some(v) = ev.field(k) {
                e.set(k, v);
            }
        }
        rp.add(e);
    }
    for (li, after, before) in &a.retreat_sim {
        let l = &g.levers[*li];
        let at = El::new("repliSim").at("t", int(l, "tick").to_string()).at("ia", py_str(get(l, "army"))).at("ok", flag(get(l, "ok")))
            .at("raison", py_or_empty(get(l, "why")));
        rp.add(losses(at, after, before));
    }
    rp
}
