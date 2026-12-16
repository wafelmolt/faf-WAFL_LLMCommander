//! Flottes du repli naval (issue #110) : regroupement par bassin d'eau et rapport de force naval.
//!
//! Le sim envoie, par (bassin, zone), nos navires armés (nombre, barycentre, rayon) et, pour chaque classe,
//! `{o, e}` = notre camp et l'ennemi VU :
//!   sea : navires de surface (DPS total), sub : sous-marins (DPS total), asw : armes anti-marine (DPS anti-sous-marin).
//! Aucun bruit n'est ajouté : l'ennemi estimé = vu ÷ part vue, la seule part floue étant ce qu'on ne voit pas.
//!
//! Rapport d'une flotte (Lanchester linéaire, `ratio`), calculé séparément :
//!   surface : sea (nous) contre sea (ennemi estimé)
//!   sous-marins : sub (nous) contre asw (ennemi estimé)
//! La flotte prend le plus défavorable des rapports définis (un rapport n'existe que si les deux camps ont la classe).
//! Limite connue : les sous-marins ennemis ne comptent pas contre notre surface (seule l'anti-marine adverse
//! compte contre nos sous-marins), comme prévu dans l'étude.

use super::*;

/// Relevé naval d'un (bassin, zone) : `.0` = nous, `.1` = ennemi vu.
#[derive(Clone, Debug, Default)]
pub struct NavyZone {
    pub pond: i64,
    pub zone: String,
    /// nos navires armés
    pub n: i64,
    pub pos: Option<(f64, f64)>,
    pub gr: f64,
    pub sea: (Side, Side),
    pub sub: (Side, Side),
    pub asw: (Side, Side),
}

fn pair(v: &Value) -> (Side, Side) {
    if v.is_object() {
        (side(&v["o"]), side(&v["e"]))
    } else {
        Default::default()
    }
}

pub fn parse(power: &Value) -> Vec<NavyZone> {
    power["navy"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            Some(NavyZone {
                pond: e["p"].as_i64().unwrap_or(0),
                zone: e["zone"].as_str()?.to_string(),
                n: e["n"].as_i64().unwrap_or(0),
                pos: e["x"].as_f64().zip(e["z"].as_f64()),
                gr: e["gr"].as_f64().unwrap_or(0.0),
                sea: pair(&e["sea"]),
                sub: pair(&e["sub"]),
                asw: pair(&e["asw"]),
            })
        })
        .collect()
}

/// Flotte en cours de formation : entrées du bassin regroupées.
struct Fleet {
    pond: i64,
    members: Vec<usize>,
    /// navires de petites flottes fusionnées dans celle-ci
    absorbed: i64,
}

fn weight(z: &NavyZone) -> f64 {
    z.n as f64
}

fn centre(zs: &[NavyZone], f: &Fleet) -> (f64, f64) {
    let (mut sx, mut sz, mut w) = (0.0, 0.0, 0.0);
    for &m in &f.members {
        if let Some((x, z)) = zs[m].pos {
            sx += x * weight(&zs[m]);
            sz += z * weight(&zs[m]);
            w += weight(&zs[m]);
        }
    }
    (sx / w.max(1.0), sz / w.max(1.0))
}

fn count(zs: &[NavyZone], f: &Fleet) -> i64 {
    f.members.iter().map(|&m| zs[m].n).sum()
}

/// Rôle d'une flotte : sous-marin si les sous-marins armés dominent en nombre, sinon surface.
fn is_sub(zs: &[NavyZone], f: &Fleet) -> bool {
    let (mut sea, mut sub) = (0.0, 0.0);
    for &m in &f.members {
        sea += zs[m].sea.0.n;
        sub += zs[m].sub.0.n;
    }
    sub > sea
}

/// Regroupe nos navires : composantes connexes à `MERGE_DIST` dans un même bassin, puis fusion des flottes sous
/// `MIN_UNITS` avec la flotte de même rôle la plus proche du même bassin (sans voisin, elles restent petites : pas d'ordre).
fn clusters(zs: &[NavyZone]) -> Vec<Fleet> {
    let idx: Vec<usize> = (0..zs.len()).filter(|&i| zs[i].n > 0 && zs[i].pos.is_some()).collect();
    let mut comp: Vec<usize> = idx.clone();
    for (a, &i) in idx.iter().enumerate() {
        for &j in &idx[..a] {
            let ((xi, zi), (xj, zj)) = (zs[i].pos.unwrap(), zs[j].pos.unwrap());
            if zs[i].pond == zs[j].pond && dist(xi, zi, xj, zj) < MERGE_DIST {
                let (ci, cj) = (comp[a], comp[idx.iter().position(|&k| k == j).unwrap()]);
                for c in comp.iter_mut() {
                    if *c == ci {
                        *c = cj;
                    }
                }
            }
        }
    }
    let mut fleets: Vec<Fleet> = Vec::new();
    let mut done: Vec<usize> = Vec::new();
    for (a, &i) in idx.iter().enumerate() {
        if done.contains(&comp[a]) {
            continue;
        }
        done.push(comp[a]);
        let members = idx.iter().zip(&comp).filter(|(_, c)| **c == comp[a]).map(|(m, _)| *m).collect();
        fleets.push(Fleet { pond: zs[i].pond, members, absorbed: 0 });
    }
    // petites flottes : fusion avec la plus proche de même rôle dans le bassin, la plus petite d'abord
    loop {
        let small = (0..fleets.len())
            .filter(|&k| count(zs, &fleets[k]) < MIN_UNITS)
            .filter_map(|k| {
                let (x, z) = centre(zs, &fleets[k]);
                let target = (0..fleets.len())
                    .filter(|&t| t != k && fleets[t].pond == fleets[k].pond && is_sub(zs, &fleets[t]) == is_sub(zs, &fleets[k]))
                    .map(|t| {
                        let (tx, tz) = centre(zs, &fleets[t]);
                        (t, dist(x, z, tx, tz))
                    })
                    .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))?;
                Some((k, target.0, count(zs, &fleets[k])))
            })
            .min_by_key(|(_, _, n)| *n);
        let Some((k, t, _)) = small else { break };
        let units = count(zs, &fleets[k]);
        let moved = std::mem::take(&mut fleets[k].members);
        fleets[t].absorbed += fleets[k].absorbed + units;
        fleets[t].members.extend(moved);
        fleets.remove(k);
    }
    fleets
}

fn sum(it: impl Iterator<Item = Side>) -> Side {
    let mut s = Side::default();
    it.for_each(|x| s.add(x));
    s
}

/// Flottes de l'IA, mesurées contre l'ennemi estimé des zones voisines du même bassin.
pub fn fleets(power: &Power) -> Vec<Group> {
    let zs = &power.navy;
    let conf = power.conf_nav.clamp(CONF_FLOOR, 1.0);
    let mut out = Vec::new();
    for f in clusters(zs) {
        let (x, z) = centre(zs, &f);
        let n = count(zs, &f);
        let r = f
            .members
            .iter()
            .map(|&m| zs[m].pos.map_or(0.0, |(mx, mz)| dist(mx, mz, x, z)) + zs[m].gr)
            .fold(0.0, f64::max)
            .clamp(R_MIN, NAVY_R_MAX);
        let heavy = f.members.iter().max_by_key(|&&m| zs[m].n).map(|&m| zs[m].zone.clone()).unwrap_or_default();
        let mut near_z: Vec<&str> = Vec::new();
        for &m in &f.members {
            for nz in around(&zs[m].zone) {
                if !near_z.contains(&nz) {
                    near_z.push(nz);
                }
            }
        }
        let own = |g: fn(&NavyZone) -> Side| sum(f.members.iter().map(|&m| g(&zs[m])));
        let seen = |g: fn(&NavyZone) -> Side| {
            sum(zs.iter().filter(|e| e.pond == f.pond && near_z.contains(&e.zone.as_str())).map(g))
        };
        let (own_sea, own_sub) = (own(|e| e.sea.0), own(|e| e.sub.0));
        let (en_sea, en_asw) = (seen(|e| e.sea.1), seen(|e| e.asw.1));
        // axes définis : les deux camps ont la classe. Le plus défavorable fait foi (sans axe : surface, ou sous-marins si seuls)
        let mut axes: Vec<(&'static str, Side, Side)> = Vec::new();
        if own_sea.n > 0.0 && en_sea.n > 0.0 {
            axes.push(("sea", own_sea, en_sea));
        }
        if own_sub.n > 0.0 && en_asw.n > 0.0 {
            axes.push(("asw", own_sub, en_asw));
        }
        let worst = axes
            .iter()
            .copied()
            .min_by(|a, b| {
                ratio(a.1, a.2.scale(1.0 / conf)).partial_cmp(&ratio(b.1, b.2.scale(1.0 / conf))).unwrap_or(std::cmp::Ordering::Equal)
            })
            .unwrap_or(if own_sea.n > 0.0 { ("sea", own_sea, Side::default()) } else { ("asw", own_sub, Side::default()) });
        let (axis, own_axis, seen_axis) = worst;
        let est = seen_axis.scale(1.0 / conf);
        out.push(Group {
            id: format!("M{}-{}", f.pond, heavy),
            x,
            z,
            r,
            land: n,
            free: n,
            absorbed: f.absorbed,
            role: "mer",
            own: own_axis,
            near: near_z.iter().map(|nz| format!("{}:{axis}:{nz}", f.pond)).collect(),
            seen: seen_axis,
            est,
            ratio: ratio(own_axis, est),
            axis,
            own_sea,
            own_sub,
            pond: f.pond,
        });
    }
    out.sort_by(|a, b| b.land.cmp(&a.land));
    // deux flottes d'un même bassin dont la zone la plus lourde est la même : suffixe, pour que le nom reste unique
    for k in 1..out.len() {
        let mut i = 2;
        while out[..k].iter().any(|g| g.id == out[k].id) {
            out[k].id = format!("{}#{i}", out[k].id.split('#').next().unwrap_or(""));
            i += 1;
        }
    }
    out
}
