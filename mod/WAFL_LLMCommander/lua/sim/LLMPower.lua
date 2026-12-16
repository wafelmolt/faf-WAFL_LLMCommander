--------------------------------------------------------------------------------
-- [WAFL] LLM Commander - puissance de combat des groupes (issue #66, etape 1 :
-- MESURE SEULE, aucune decision n'en depend).
--
-- Fonctions pures : elles ne lisent que des blueprints et des nombres que l'appelant
-- (LLMSim.lua) fournit. Testables hors jeu (tools/test_power.py).
--
-- Trois classes par camp :
--   sol : unites de surface armees contre le sol / la mer (PV + bouclier mobile, DPS sol)
--   air : unites aeriennes armees contre le sol (bombardiers, canonnieres)
--   aa  : toutes les unites armees contre l'air (PV, DPS anti-air)
-- Une unite peut etre dans deux classes (char avec flak : sol et aa).
-- Classes navales (repli naval, issue #110), en plus des trois ci-dessus :
--   sea : navires de surface armes (PV + bouclier mobile, DPS)
--   sub : sous-marins armes (PV, DPS)
--   asw : toutes les unites armees contre les sous-marins (PV, DPS des armes anti-marine)
--
-- Pour chaque classe : n, hp (PV reels), dps (DPS soutenu x alpha du ravitaillement),
-- o (degats d'ouverture : salve de l'arme sol a plus grande portee, sommee), r (portee max).
--
-- Lois de Lanchester ecrites en « rapport de force » (>1 = avantage du camp A) :
--   lineaire    S = N h d       = H D / N     (combat a distance par salves, unites separees)
--   quadratique S = sqrt(N^2 h d) = sqrt(H D) (tout le monde tire sur tout le monde)
-- avec H = somme des PV, D = somme des DPS, N = nombre d'unites.
-- Melange selon la confiance c (part de la force ennemie vue ou estimee recemment) :
--   peu d'info (c bas) -> lineaire ; bonne info (c haut) -> quadratique ; melange geometrique.
--------------------------------------------------------------------------------

local CLASSES = { 'sol', 'air', 'aa', 'sea', 'sub', 'asw' }

-- Efficacite de cadence d'une unite selon sa reserve de ravitaillement (%), copie de
-- WAFL_SupplyNetwork SupplyConfig.Levels v3 (rof, 38 niveaux, plancher 0,16). Remplacee par la
-- vraie table si le mod Supply est charge (SetLevels).
local Levels = {
    { 75, 1 }, { 72.5, 1 }, { 70, 1 }, { 67.5, 0.999 }, { 65, 0.999 },
    { 62.5, 0.998 }, { 60, 0.997 }, { 57.5, 0.996 }, { 55, 0.995 }, { 52.5, 0.993 },
    { 50, 0.99 }, { 47.5, 0.969 }, { 45, 0.93 }, { 42.5, 0.875 }, { 40, 0.8 },
    { 37.5, 0.7 }, { 35, 0.5 }, { 32.5, 0.403 }, { 30, 0.34 }, { 27.5, 0.296 },
    { 25, 0.26 }, { 22.5, 0.22 }, { 20, 0.19 }, { 17.5, 0.177 }, { 15, 0.17 },
    { 12.5, 0.168 }, { 10, 0.165 }, { 9, 0.164 }, { 8, 0.163 }, { 7, 0.162 },
    { 6, 0.161 }, { 5, 0.16 }, { 4, 0.16 }, { 3, 0.16 }, { 2, 0.16 },
    { 1, 0.16 }, { 0.01, 0.16 }, { -1, 0.16 },
}

function SetLevels(levels)
    if type(levels) ~= 'table' then return end
    local out = {}
    for _, l in ipairs(levels) do
        if l.Min and l.rof and l.Min >= 0 then table.insert(out, { l.Min, l.rof }) end
    end
    if table.getn(out) > 0 then Levels = out end
end

--- Facteur alpha (0..1) applique au DPS d'une unite de reserve `res` (%). nil = non soumise : 1.
function Alpha(res)
    if type(res) ~= 'number' then return 1 end
    for _, l in ipairs(Levels) do
        if res >= l[1] then return l[2] end
    end
    return Levels[table.getn(Levels)][2]
end

local Cache = {}   -- BlueprintId -> profil de combat

--- DPS et degats d'une salve d'une arme. Approximation volontaire : degats x salve / cycle.
local function WeaponNumbers(w)
    local dmg = w.Damage or 0
    if (w.DoTPulses or 0) > 0 then dmg = dmg * w.DoTPulses end
    local n = w.MuzzleSalvoSize or 1
    if n < 1 then n = 1 end
    local rof = w.RateOfFire or 1
    if rof <= 0 then rof = 1 end
    local cycle = 1 / rof + (n - 1) * (w.MuzzleSalvoDelay or 0) + (w.RackSalvoReloadTime or 0)
    if cycle < 0.1 then cycle = 0.1 end
    local volley = dmg * n
    local dps
    if (w.BeamLifetime or 0) > 0 or w.BeamCollisionDelay then
        -- faisceau : une impulsion tous les BeamCollisionDelay pendant BeamLifetime (0 = continu)
        local step = math.max(w.BeamCollisionDelay or 0.1, 0.1)
        local life = w.BeamLifetime or 0
        local duty = 1
        if life > 0 then duty = life / (life + 1 / rof) end
        dps = dmg / step * duty
        volley = dmg * (life > 0 and life / step or 1)
    else
        dps = volley / cycle
    end
    return dps, volley
end

--- Profil de combat d'un blueprint : { dg, da, dn, o, r, sh, hp }.
--- dg = DPS contre le sol/la mer, da = DPS anti-air, dn = part de dg des armes anti-marine (torpilles), o = salve de l'arme sol a plus grande portee,
--- r = sa portee, sh = PV du bouclier integre, hp = PV du blueprint (sans recherche).
function CombatProfile(bp)
    if not bp then return { dg = 0, da = 0, dn = 0, o = 0, r = 0, sh = 0, hp = 0 } end
    local id = bp.BlueprintId or 'x'
    local p = Cache[id]
    if p then return p end
    p = { dg = 0, da = 0, dn = 0, o = 0, r = 0, sh = 0, hp = (bp.Defense and bp.Defense.MaxHealth) or 0 }
    for _, w in ipairs(bp.Weapon or {}) do
        local lbl = string.lower(w.Label or '')
        local wc = string.lower(w.WeaponCategory or '')
        local rc = w.RangeCategory or ''
        local skip = wc == 'death' or string.find(lbl, 'death') or rc == 'UWRC_Countermeasure'
            or wc == 'defense' or wc == 'teleport' or w.NukeWeapon or w.NukeInnerRingDamage
            or (w.Damage or 0) <= 0
        if not skip then
            local dps, volley = WeaponNumbers(w)
            if rc == 'UWRC_AntiAir' or wc == 'anti air' then
                p.da = p.da + dps
            else
                p.dg = p.dg + dps
                if rc == 'UWRC_AntiNavy' or wc == 'anti navy' then p.dn = p.dn + dps end
                local r = w.MaxRadius or 0
                if r > p.r and r < 2000 then
                    p.r = r
                    p.o = volley
                end
            end
        end
    end
    local sh = bp.Defense and bp.Defense.Shield
    if sh and (sh.ShieldMaxHealth or 0) > 0 then p.sh = sh.ShieldMaxHealth end
    Cache[id] = p
    return p
end

--- Camp vide : trois classes.
function NewSide()
    local s = { units = 0 }
    for _, k in ipairs(CLASSES) do s[k] = { n = 0, hp = 0, dps = 0, o = 0, r = 0 } end
    return s
end

local function AddTo(c, hp, dps, o, r)
    c.n = c.n + 1
    c.hp = c.hp + hp
    c.dps = c.dps + dps
    c.o = c.o + o
    if r > c.r then c.r = r end
end

--- Ajoute une unite au camp. `p` = CombatProfile, `hp` = PV reels (recherche comprise, fraction
--- de sante deja appliquee), `alpha` = efficacite ravitaillement, `isAir` = unite aerienne,
--- `mobile` : le bouclier integre compte (pas un generateur fixe).
function AddUnit(side, p, hp, alpha, isAir, mobile)
    alpha = alpha or 1
    side.units = side.units + 1
    if p.dg > 0 then
        local sh = mobile and p.sh or 0
        AddTo(isAir and side.air or side.sol, hp + sh, p.dg * alpha, p.o * alpha, p.r)
    end
    if p.da > 0 then
        AddTo(side.aa, hp, p.da * alpha, 0, 0)
    end
end

--- Ajoute une unite navale : `isSub` = sous-marin. Classes sea/sub (DPS total) et asw (armes anti-marine).
--- Independant de AddUnit (une unite navale y est aussi comptee en sol) : les classes navales ne servent
--- qu'au repli naval, qui compare la surface a la surface et les sous-marins a l'anti-sous-marin.
function AddNaval(side, p, hp, alpha, isSub, mobile)
    alpha = alpha or 1
    if p.dg > 0 then
        local sh = mobile and p.sh or 0
        AddTo(isSub and side.sub or side.sea, hp + sh, p.dg * alpha, p.o * alpha, p.r)
    end
    if (p.dn or 0) > 0 then
        AddTo(side.asw, hp, p.dn * alpha, 0, 0)
    end
end

--- Lineaire : N h d = H D / N.
function Linear(c)
    if c.n <= 0 then return 0 end
    return c.hp * c.dps / c.n
end

--- Quadratique (racine de N^2 h d) = sqrt(H D).
function Quadratic(c)
    return math.sqrt(math.max(c.hp * c.dps, 0))
end

--- Copie d'une classe avec n, hp, dps divises par c (part vue) : estimation de la force totale.
--- c est borne par floor (pas plus de 1/floor fois le vu).
function Scale(c, conf, floor)
    local k = 1 / math.max(conf or 1, floor or 0.1)
    return { n = c.n * k, hp = c.hp * k, dps = c.dps * k, o = c.o * k, r = c.r }
end

--- Rapports de force a / b pour une classe : { lin, quad, mix, w } ou nil si un camp est vide.
--- w = poids du quadratique = confiance c (0..1).
function Ratios(a, b, conf)
    if a.n <= 0 or b.n <= 0 then return nil end
    local la, lb = Linear(a), Linear(b)
    local qa, qb = Quadratic(a), Quadratic(b)
    if la <= 0 or lb <= 0 or qa <= 0 or qb <= 0 then return nil end
    local w = math.min(math.max(conf or 1, 0), 1)
    local lin, quad = la / lb, qa / qb
    local mix = math.exp((1 - w) * math.log(lin) + w * math.log(quad))
    return { lin = lin, quad = quad, mix = mix, w = w }
end

local function R(x, d)
    local m = 10 ^ (d or 0)
    return math.floor(x * m + 0.5) / m
end

--- Classe prete a etre journalisee (nombres arrondis).
function Out(c)
    return { n = R(c.n), hp = R(c.hp), dps = R(c.dps), o = R(c.o), r = R(c.r) }
end

--- Sortie compacte des rapports (arrondis a 2 decimales).
function OutRatios(r)
    if not r then return nil end
    return { lin = R(r.lin, 2), quad = R(r.quad, 2), mix = R(r.mix, 2), w = R(r.w, 2) }
end
