#!/usr/bin/env python3
"""Test hors jeu de lua/sim/LLMPower.lua (puissance de combat, issue #66). Nécessite lupa.
Usage : python3 tools/test_power.py"""
import math
import os
import sys
from lupa import LuaRuntime

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')
lua = LuaRuntime(unpack_returned_tuples=True)
lua.execute('table.getn = function(t) return #t end')
lua.execute('math.mod = math.fmod')
env = lua.eval('setmetatable({}, {__index = _G})')
src = open(os.path.join(ROOT, 'mod/WAFL_LLMCommander/lua/sim/LLMPower.lua'), encoding='utf-8').read()
lua.eval('function(src, env) return assert(load(src, "LLMPower", "t", env))() end')(src, env)
P = env
ok = True


def check(name, cond):
    global ok
    print(('OK   ' if cond else 'ECHEC'), name)
    ok = ok and bool(cond)


def tbl(d):
    return lua.table_from(d) if not isinstance(d, dict) else lua.eval('function(d) return d end')(lua.table_from(d))


def bp(id, hp, weapons, shield=0):
    w = lua.table_from([lua.table_from(x) for x in weapons])
    defense = lua.table_from({'MaxHealth': hp, **({'Shield': lua.table_from({'ShieldMaxHealth': shield})} if shield else {})})
    return lua.table_from({'BlueprintId': id, 'Defense': defense, 'Weapon': w})


tank = P.CombatProfile(bp('tank', 200, [{'Label': 'Gun', 'Damage': 20, 'RateOfFire': 1, 'MaxRadius': 30, 'RangeCategory': 'UWRC_DirectFire'}]))
check('DPS char = 20', tank.dg == 20 and tank.da == 0 and tank.o == 20 and tank.r == 30)
flak = P.CombatProfile(bp('flak', 100, [{'Label': 'AA', 'Damage': 10, 'RateOfFire': 2, 'MaxRadius': 40, 'RangeCategory': 'UWRC_AntiAir'}]))
check('arme AA classée aa, pas sol', flak.da == 20 and flak.dg == 0)
death = P.CombatProfile(bp('mix', 100, [{'Label': 'DeathWeapon', 'WeaponCategory': 'Death', 'Damage': 9999},
                                        {'Label': 'Nuke', 'Damage': 5000, 'NukeWeapon': True, 'MaxRadius': 1500},
                                        {'Label': 'Cm', 'Damage': 1, 'RangeCategory': 'UWRC_Countermeasure'}]))
check('mort, nucléaire, contre-mesure ignorés', death.dg == 0 and death.da == 0)
art = P.CombatProfile(bp('art', 300, [{'Label': 'Near', 'Damage': 10, 'RateOfFire': 1, 'MaxRadius': 20},
                                      {'Label': 'Far', 'Damage': 100, 'RateOfFire': 0.2, 'MaxRadius': 150, 'MuzzleSalvoSize': 2}]))
check('ouverture = salve de l\'arme à plus grande portée', art.o == 200 and art.r == 150)
check('DPS cumulé des armes', abs(art.dg - (10 + 100 * 2 * 0.2)) < 1e-9)
sh = P.CombatProfile(bp('sh', 500, [{'Label': 'G', 'Damage': 5, 'MaxRadius': 20}], shield=1000))
check('bouclier lu', sh.sh == 1000)

check('alpha plein à 100 %', P.Alpha(100) == 1 and P.Alpha(75) == 1)
check('alpha courbe v3 : 50 % = 0,99 ; 35 % = 0,5 ; 12 % = 0,165', P.Alpha(50) == 0.99 and P.Alpha(35) == 0.5 and P.Alpha(12) == 0.165)
check('alpha à sec = plancher 0,16', P.Alpha(0) == 0.16 and P.Alpha(3) == 0.16)
check('alpha non soumise = 1', P.Alpha(None) == 1)

def side(n, prof, hp, alpha=1, air=False):
    s = P.NewSide()
    for _ in range(n):
        P.AddUnit(s, prof, hp, alpha, air, True)
    return s

# 10 chars contre 40 chars de moitié moins forts (PV et DPS ÷ 2 : 1/4 de la puissance unitaire)
weak = P.CombatProfile(bp('weak', 100, [{'Label': 'Gun', 'Damage': 10, 'RateOfFire': 1, 'MaxRadius': 30}]))
a, b = side(10, tank, 200), side(40, weak, 100)
r = P.Ratios(a.sol, b.sol, 1.0)
lin = (10 * 200 * 20 * 10 / 10) / (40 * 100 * 10 * 40 / 40)
check('linéaire : H D / N', abs(r.lin - lin) < 1e-9)
check('quadratique : sqrt(H D)', abs(r.quad - math.sqrt(10 * 200 * 10 * 20) / math.sqrt(40 * 100 * 40 * 10)) < 1e-9)
check('confiance 1 → mélange = quadratique, 0 → linéaire',
      abs(r.mix - r.quad) < 1e-9 and abs(P.Ratios(a.sol, b.sol, 0).mix - r.lin) < 1e-9)
check('peu de grosses unités : le nombre seul ne suffit pas (comptes 10 contre 40)', r.quad > 10 / 40)
check('classe vide → pas de rapport', P.Ratios(a.air, b.air, 1.0) is None)

# ravitaillement : alpha 0,16 (plancher) divise le DPS par 6,25
dry = side(10, tank, 200, alpha=P.Alpha(0))
check('unités à sec : DPS × 0,16', abs(dry.sol.dps - a.sol.dps * 0.16) < 1e-9)

# air et aa séparés
s = P.NewSide()
P.AddUnit(s, tank, 200, 1, False, True)
P.AddUnit(s, flak, 100, 1, False, True)
P.AddUnit(s, tank, 150, 1, True, True)
check('classes sol / air / aa', s.sol.n == 1 and s.air.n == 1 and s.aa.n == 1 and s.aa.dps == 20)
# bouclier mobile compté dans les PV, pas celui d'un générateur fixe
s2 = P.NewSide(); P.AddUnit(s2, sh, 500, 1, False, True)
s3 = P.NewSide(); P.AddUnit(s3, sh, 500, 1, False, False)
check('bouclier mobile compté, fixe non', s2.sol.hp == 1500 and s3.sol.hp == 500)
# estimation : division par la part vue, bornée
e = P.Scale(a.sol, 0.5, 0.1)
check('Scale ÷ c', e.n == 20 and e.hp == a.sol.hp * 2)
check('Scale plancher', P.Scale(a.sol, 0.01, 0.1).n == 100)
o = P.Out(a.sol)
check('Out arrondi', o.n == 10 and o.hp == 2000)
# classes navales (repli naval, #110) : sea / sub / asw, indépendantes de sol
ship = P.CombatProfile(bp('ship', 800, [
    {'Label': 'Cannon', 'Damage': 40, 'RateOfFire': 1, 'MaxRadius': 60, 'RangeCategory': 'UWRC_DirectFire'},
    {'Label': 'Torp', 'Damage': 20, 'RateOfFire': 1, 'MaxRadius': 40, 'RangeCategory': 'UWRC_AntiNavy', 'WeaponCategory': 'Anti Navy'}]))
check('torpilles = dn, comprises dans dg', ship.dn == 20 and ship.dg == 60)
pure_aa = P.CombatProfile(bp('aaboat', 500, [{'Label': 'AA', 'Damage': 10, 'RateOfFire': 1, 'MaxRadius': 40, 'RangeCategory': 'UWRC_AntiAir'}]))
check('arme AA : pas de dn', pure_aa.dn == 0)
n1 = P.NewSide()
P.AddNaval(n1, ship, 800, 1, False, True)
P.AddNaval(n1, ship, 700, 1, True, True)
P.AddNaval(n1, pure_aa, 500, 1, False, True)
check('surface et sous-marins séparés', n1.sea.n == 1 and n1.sub.n == 1 and n1.sea.dps == 60 and n1.sub.hp == 700)
check('asw = armes anti-marine seulement', n1.asw.n == 2 and n1.asw.dps == 40)
check('AddNaval ne touche pas sol/air/aa', n1.sol.n == 0 and n1.air.n == 0 and n1.aa.n == 0)
dry_n = P.NewSide(); P.AddNaval(dry_n, ship, 800, P.Alpha(0), False, True)
check('navire à sec : DPS × 0,16', abs(dry_n.sea.dps - 60 * 0.16) < 1e-9 and abs(dry_n.asw.dps - 20 * 0.16) < 1e-9)
print('OK' if ok else 'ÉCHEC')
sys.exit(0 if ok else 1)
