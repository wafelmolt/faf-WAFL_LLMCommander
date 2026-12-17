--------------------------------------------------------------------------------
-- [WAFL] LLM Commander - partie simulation.
-- 1) Toutes les STATE_PERIOD secondes, loggue un resume compact de chaque armee.
-- 2) Recoit les lots d'ordres du pont (SimCallback 'WAFL_LLM') et les applique.
--    Ces lots arrivent chez tous les joueurs au meme tick : on peut agir sur le
--    sim sans desync. Le log, lui, n'a aucun effet sur la partie.
--------------------------------------------------------------------------------

local Json = import('/mods/WAFL_LLMCommander/lua/Json.lua')
local Power = import('/mods/WAFL_LLMCommander/lua/sim/LLMPower.lua')

local STATE_PERIOD = 5       -- secondes de jeu entre deux tours de la boucle (leviers, releves ACU)
-- Cadence de l'etat (le LOG du moteur garde la memoire des lignes : 10 s par defaut). Option de lobby
-- WAFL_LLM_StatePeriod (5, 10 ou 15 s), lue au demarrage du fil d'etat ; annoncee au pont dans sim_hello.
-- every : un resume tous les `every` tours ; secs : periode reelle ; scans/trend : fenetre de tendance
-- (~15 s de jeu, au moins 1 releve) ; closing : baisse de distance minimale d'un ennemi qui se rapproche.
local Cad = { every = 2, secs = 10, scans = 2, trend = 20, closing = 6 }
local function SetCadence(secs)
    secs = tonumber(secs)
    if secs ~= 5 and secs ~= 15 then secs = 10 end
    Cad.secs = secs
    Cad.every = secs / STATE_PERIOD
    Cad.scans = math.max(1, math.floor(15 / secs + 0.5))
    Cad.trend = Cad.scans * secs
    Cad.closing = 0.6 * secs   -- 3 pour 5 s
end
local NEAR_BASE = 0.2        -- rayon "pres de la base", en part de la taille de carte
local MAX_SCAN = 1500        -- unites ennemies examinees au plus par resume
local MAX_TEXT = 300         -- caracteres max par message de chat d'IA
local PROTOCOL = 1

local MasterSource = nil     -- source de commande du premier pont qui parle
local LastSeq = 0

local function Round(x) return math.floor(x + 0.5) end

--- Une combinaison de categories (`*`, `+`, `-`) construit un ensemble de milliers de plans d'unites, dans la memoire
--- du moteur (hors tas Lua, donc invisible au ramasse-miettes Lua qui laisse s'accumuler ces ensembles).
--- Construite a chaque releve, elle faisait monter la memoire du jeu de ~100 Mo/min (bissection des parties
--- 28241681 et 28241939) : on la construit une seule fois, par cle.
local CatMemo = {}
local function Memo(key, build)
    local c = CatMemo[key]
    if c == nil then
        local ok, v = pcall(build)
        c = ok and v or false
        CatMemo[key] = c
    end
    return c or nil
end

--------------------------------------------------------------------------------
-- Zones : la carte est coupee en 3 x 3 (NO, N, NE, O, C, E, SO, S, SE).
--------------------------------------------------------------------------------
local ZONE_NAMES = {
    { 'NO', 'N', 'NE' },
    { 'O',  'C', 'E'  },
    { 'SO', 'S', 'SE' },
}

local function MapSize()
    local size = ScenarioInfo.size or { 1024, 1024 }
    return size[1] or 1024, size[2] or 1024
end

local function ZoneOf(x, z)
    local w, h = MapSize()
    local col = math.min(3, math.max(1, math.floor(x / w * 3) + 1))
    local row = math.min(3, math.max(1, math.floor(z / h * 3) + 1))
    return ZONE_NAMES[row][col]
end

local function StartPos(brain)
    local ok, x, z = pcall(brain.GetArmyStartPos, brain)
    if ok and x and z then return x, z end
    return nil, nil
end

--- L'equipe voit-elle cette unite ennemie (vue, radar, sonar, omni) ?
--- Les requetes d'IA du moteur ignorent le brouillard : on filtre nous-memes.
local function Visible(unit, army)
    local ok, blip = pcall(unit.GetBlip, unit, army)
    if not ok or not blip then return false end
    local ok2, seen = pcall(function()
        return blip:IsSeenNow(army) or blip:IsOnRadar(army) or blip:IsOnSonar(army) or blip:IsOnOmni(army)
    end)
    return ok2 and seen and true or false
end

--- Union du renseignement de l'equipe : une unite est vue si UN membre de l'equipe de `army`
--- (IA ou humain, vivant) la voit. Les parts vues et les ennemis comptes sont ainsi ceux de l'equipe.
local function TeamVisible(unit, army, mates)
    if Visible(unit, army) then return true end
    for _, j in ipairs(mates) do
        if j ~= army and Visible(unit, j) then return true end
    end
    return false
end

local function Kind(unit)
    if EntityCategoryContains(categories.EXPERIMENTAL, unit) then return 'exp' end
    if EntityCategoryContains(categories.STRUCTURE, unit) then return 'struct' end
    if EntityCategoryContains(categories.AIR, unit) then return 'air' end
    if EntityCategoryContains(categories.NAVAL, unit) then return 'naval' end
    if EntityCategoryContains(categories.ENGINEER, unit) then return 'eng' end
    if EntityCategoryContains(categories.LAND, unit) then return 'land' end
    return nil
end

local LastIntel = {}   -- army -> derniers releves { zone -> unites mobiles }, pour la tendance
local Known = {}       -- army -> { entityId -> fiche d'une unite ennemie deja reperee }

-- Part des forces ennemies mobiles que l'equipe de l'IA connait (vues depuis moins de RECENT),
-- par categorie : le sim connait le total reel, l'IA non. Sert a ESTIMER les forces ennemies
-- (vu / part) avant un garde-fou offensif (partie 28239085 : terre 27-46 %, air 11-50 % vus).
local SHARE_MIN_TOTAL = 10   -- sous ce total reel, la part n'a pas de sens : on garde l'ancienne
local SHARE_FLOOR = 0.1      -- plancher : une estimation ne depasse jamais 10x le vu
local SHARE_SMOOTH = 0.5     -- lissage exponentiel entre releves
local VisShare = {}          -- army -> { land, air, naval }
local VIS_RECENT = 300
local function UpdateVisShare(i, total, now)
    local cnt = { land = 0, air = 0, naval = 0 }
    for _, f in pairs(Known[i] or {}) do
        if cnt[f.kind] and f.seen and now - f.seen <= VIS_RECENT then cnt[f.kind] = cnt[f.kind] + 1 end
    end
    local vs = VisShare[i]
    if not vs then vs = {}; VisShare[i] = vs end
    for k, n in pairs(total) do
        if n >= SHARE_MIN_TOTAL then
            local share = math.min(1, cnt[k] / n)
            vs[k] = vs[k] and (vs[k] * (1 - SHARE_SMOOTH) + share * SHARE_SMOOTH) or share
        end
    end
end

local function ShareOut(i)
    local vs = VisShare[i]
    if not vs then return nil end
    local o = {}
    for k, v in pairs(vs) do o[k] = math.floor(v * 100 + 0.5) / 100 end
    return o
end

local LOST_MOBILE = 1800   -- ticks (3 min) sans revoir une unite mobile : on l'oublie
local CHECK_RADIUS = 40    -- une unite alliee a moins de 40 de l'epave : sa destruction est vue

local function IsGone(u)
    if u.Dead then return true end
    local ok, gone = pcall(u.BeenDestroyed, u)
    return ok and gone and true or false
end

--- Production theorique d'un batiment (blueprint) : masse/s, energie/s.
local function Production(u)
    local ok, bp = pcall(u.GetBlueprint, u)
    local eco = ok and bp and bp.Economy
    if not eco then return 0, 0 end
    return eco.ProductionPerSecondMass or 0, eco.ProductionPerSecondEnergy or 0
end

--- Une unite de notre equipe est-elle assez pres de ce point pour voir l'epave ?
local function Watched(brain, pos)
    local ok, near = pcall(brain.GetUnitsAroundPoint, brain, categories.ALLUNITS, pos, CHECK_RADIUS, 'Ally')
    return ok and near and table.getn(near) > 0
end

--- Comptabilite des ennemis par observation : chaque unite reperee est notee a sa
--- decouverte, et retiree quand sa destruction est vue (vue au releve precedent,
--- ou epave pres de nos unites). Une unite mobile non revue depuis 3 min est oubliee.
--- Cibles strategiques ennemies vues detruites (hauts faits), par IA observatrice, en attente
--- du prochain etat.
local PendingFeats = {}
local FEAT_TAGS = {
    { 'acu', function() return categories.COMMAND end },
    { 'exp', function() return categories.EXPERIMENTAL end },
    { 'sml', function() return Memo('nuke_silo', function() return categories.NUKE * categories.SILO * categories.STRUCTURE end) end },
    { 'smd', function() return Memo('smd_silo', function() return categories.ANTIMISSILE * categories.SILO * categories.STRUCTURE end) end },
    { 'arty', function() return Memo('arty_strat', function() return categories.ARTILLERY * categories.STRATEGIC * categories.STRUCTURE end) end },
}
local function FeatTag(u)
    for _, t in ipairs(FEAT_TAGS) do
        local ok, yes = pcall(function() return EntityCategoryContains(t[2](), u) end)
        if ok and yes then return t[1] end
    end
    return nil
end

--- Sites ennemis (issue #114) : categorie d'une structure, pour les cibles virtuelles.
--- eco = production de masse/energie, def = defense (tourelles, DCA, boucliers, torpilles),
--- lr = longue portee (artillerie, lance-missiles). Calcule une fois, a la decouverte de la fiche.
WAFL_LLMSite = { CELL = 60, MAX = 12 }
WAFL_LLMSite.TAGS = {
    { 'lr', function() return Memo('site_lr', function() return categories.STRUCTURE * (categories.ARTILLERY + categories.NUKE * categories.SILO + categories.TACTICALMISSILEPLATFORM) end) end },
    { 'eco', function() return Memo('site_eco', function() return categories.STRUCTURE * (categories.MASSEXTRACTION + categories.MASSFABRICATION + categories.HYDROCARBON + categories.ENERGYPRODUCTION) end) end },
    { 'def', function() return Memo('site_def', function() return categories.STRUCTURE * (categories.DEFENSE + categories.SHIELD) end) end },
}
function WAFL_LLMSite.Tag(u)
    for _, t in ipairs(WAFL_LLMSite.TAGS) do
        local ok, yes = pcall(function() return EntityCategoryContains(t[2](), u) end)
        if ok and yes then return t[1] end
    end
    return false
end

--- Cout en masse d'une unite (blueprint) : poids d'un site.
function WAFL_LLMSite.Cost(u)
    local ok, bp = pcall(u.GetBlueprint, u)
    local eco = ok and bp and bp.Economy
    return eco and eco.BuildCostMass or 0
end


local function UpdateKnown(i, brain, visibleUnits, now, prevTick)
    local book = Known[i]
    if not book then book = {}; Known[i] = book end
    for _, u in ipairs(visibleUnits) do
        local id = u:GetEntityId()
        local f = book[id]
        if not f then
            local m, e = Production(u)
            f = { unit = u, army = u:GetArmy(), kind = Kind(u), m = m, e = e }
            if f.kind == 'struct' then f.site, f.cost = WAFL_LLMSite.Tag(u), WAFL_LLMSite.Cost(u) end
            book[id] = f
        end
        -- position du releve precedent : sert a savoir si l'unite se rapproche d'un point
        if f.pos and f.seen and f.seen < now then f.ppos, f.pseen = f.pos, f.seen end
        f.seen = now
        f.pos = u:GetPosition()
    end
    local killed = {}
    local ids = {}
    for id in pairs(book) do table.insert(ids, id) end
    table.sort(ids)
    for _, id in ipairs(ids) do
        local f = book[id]
        if IsGone(f.unit) then
            if f.seen >= prevTick or (f.pos and Watched(brain, f.pos)) then
                killed[f.army] = (killed[f.army] or 0) + 1
                local tag = f.tag
                if tag == nil then tag = FeatTag(f.unit) end
                if tag and tag ~= 'usine' and f.pos then
                    local list = PendingFeats[i] or {}
                    PendingFeats[i] = list
                    table.insert(list, { k = tag, o = f.army, x = Round(f.pos[1]), z = Round(f.pos[3]),
                        zone = ZoneOf(f.pos[1], f.pos[3]) })
                end
                book[id] = nil
            elseif f.kind ~= 'struct' and now - f.seen > LOST_MOBILE then
                book[id] = nil
            end
        elseif f.kind ~= 'struct' and now - f.seen > LOST_MOBILE then
            book[id] = nil
        end
    end
    -- estimation par armee ennemie
    local per = {}
    for _, id in ipairs(ids) do
        local f = book[id]
        if f and f.kind then
            local a = per[f.army]
            if not a then
                a = { army = f.army, land = 0, air = 0, naval = 0, eng = 0, struct = 0, exp = 0, m_est = 0, e_est = 0, killed = 0 }
                per[f.army] = a
            end
            a[f.kind] = a[f.kind] + 1
            if f.kind == 'struct' then
                a.m_est = a.m_est + f.m
                a.e_est = a.e_est + f.e
            end
        end
    end
    for army, n in pairs(killed) do
        if not per[army] then
            per[army] = { army = army, land = 0, air = 0, naval = 0, eng = 0, struct = 0, exp = 0, m_est = 0, e_est = 0, killed = 0 }
        end
        per[army].killed = n
    end
    local out = {}
    for j = 1, table.getn(ArmyBrains) do
        local a = per[j]
        if a then
            a.m_est = Round(a.m_est)
            a.e_est = Round(a.e_est)
            table.insert(out, a)
        end
    end
    return out
end
local LastScanTick = {} -- army -> tick du releve precedent
local Centroid = {}     -- army -> { zone -> {x, z} } des ennemis mobiles vus (cible d'une frappe)
local LastNear = {}    -- army -> derniers releves { base -> unites mobiles ennemies pres de la base }

--- Ce que l'equipe de l'IA `i` voit de l'ennemi, par zone, et pres de chaque base alliee.
local RECENT = 300      -- ticks (30 s) : une unite mobile compte dans sa zone si vue depuis moins longtemps

--- Ce que l'equipe de l'IA `i` sait de l'ennemi, par zone, et pres de chaque base alliee.
--- On part de la comptabilite des unites reperees (derniere position connue) plutot que
--- de la seule vue instantanee : un eclaireur qui passe ne fait plus varier les zones de 40 unites.
--#DEBUG-BEGIN
-- Bissection memoire (WAFL_LLM_Bisect = etapes) : 1 = rien, 2 = + balayage des ennemis, 3 = + memorisation et zones,
-- 4 = + leviers et blobs, 5 = + points d'interet, 6 = + forces, 7 = + marqueurs de blobs, 8 = tout.
-- Pilote par StateThread selon le temps de jeu ; 8 en usage normal.
local IntelStage = 8
--#DEBUG-END
local function EmptyIntel(i) return { army = i, zones = {}, near = {}, enemies = {}, levers = {} } end

local function TeamIntel(i, brain, markBlobs)
    if IntelStage < 2 then return EmptyIntel(i) end --#DEBUG
    local w, h = MapSize()
    local center = { w / 2, 0, h / 2 }
    local radius = math.sqrt(w * w + h * h) / 2 + 10
    local units = brain:GetUnitsAroundPoint(Memo('all_nowall', function() return categories.ALLUNITS - categories.WALL end), center, radius, 'Enemy') or {}
    local visible = {}
    local scanned = 0
    local total = { land = 0, air = 0, naval = 0 }
    local mates = {}
    for j, other in ipairs(ArmyBrains) do
        if j ~= i and IsAlly(i, j) and not ArmyIsCivilian(j) and not other:IsDefeated() then table.insert(mates, j) end
    end
    for _, u in ipairs(units) do
        if scanned >= MAX_SCAN then break end
        -- les armees civiles (structures et unites neutres de la carte) ne sont jamais des cibles ni des menaces
        if not u.Dead and ArmyIsCivilian(u:GetArmy()) then
            -- ignoree : ne compte ni dans les totaux, ni dans le carnet, ni dans le plafond de balayage
        else
        scanned = scanned + 1
        if not u.Dead then
            local k = Kind(u)
            if total[k] then total[k] = total[k] + 1 end
            if TeamVisible(u, i, mates) then table.insert(visible, u) end
        end
        end
    end
    if IntelStage < 3 then return EmptyIntel(i) end --#DEBUG
    local now = GetGameTick()
    local seen = UpdateKnown(i, brain, visible, now, LastScanTick[i] or 0)
    LastScanTick[i] = now
    UpdateVisShare(i, total, now)

    local bases = {}
    for j, other in ipairs(ArmyBrains) do
        if (j == i or IsAlly(i, j)) and not ArmyIsCivilian(j) and not other:IsDefeated() then
            local x, z = StartPos(other)
            if x then table.insert(bases, { army = j, x = x, z = z, n = 0 }) end
        end
    end
    local near2 = (math.max(w, h) * NEAR_BASE) ^ 2
    local zones, order = {}, {}
    for _, f in pairs(Known[i] or {}) do
        local kind = f.kind
        local recent = kind == 'struct' or (now - f.seen <= RECENT)
        if kind and f.pos and recent then
            local pos = f.pos
            local zn = ZoneOf(pos[1], pos[3])
            local zt = zones[zn]
            if not zt then
                zt = { z = zn, land = 0, air = 0, naval = 0, eng = 0, struct = 0, exp = 0, mob = 0, sx = 0, sz = 0 }
                zones[zn] = zt
                table.insert(order, zn)
            end
            zt[kind] = zt[kind] + 1
            if kind ~= 'struct' then
                zt.mob = zt.mob + 1
                zt.sx = zt.sx + pos[1]
                zt.sz = zt.sz + pos[3]
                for _, b in ipairs(bases) do
                    local dx, dz = pos[1] - b.x, pos[3] - b.z
                    if dx * dx + dz * dz <= near2 then b.n = b.n + 1 end
                end
            end
        end
    end
    table.sort(order)
    local hist = LastIntel[i] or {}
    local prev = hist[1] or {}            -- releve d'il y a TREND_SCANS releves
    local cur = {}
    local out = {}
    Centroid[i] = {}
    for _, zn in ipairs(order) do
        local zt = zones[zn]
        if zt.mob > 0 then Centroid[i][zn] = { zt.sx / zt.mob, zt.sz / zt.mob } end
        zt.sx = nil
        zt.sz = nil
        cur[zn] = zt.mob
        zt.d = zt.mob - (prev[zn] or 0)
        table.insert(out, zt)
    end
    for zn, n in pairs(prev) do
        if not cur[zn] and n > 0 then
            table.insert(out, { z = zn, land = 0, air = 0, naval = 0, eng = 0, struct = 0, exp = 0, mob = 0, d = -n })
        end
    end
    table.insert(hist, cur)
    while table.getn(hist) > Cad.scans do table.remove(hist, 1) end
    LastIntel[i] = hist
    local nhist = LastNear[i] or {}
    local prevNear = nhist[1] or {}
    local curNear = {}
    local near = {}
    for _, b in ipairs(bases) do
        curNear[b.army] = b.n
        table.insert(near, { army = b.army, zone = ZoneOf(b.x, b.z), n = b.n, d = b.n - (prevNear[b.army] or 0) })
    end
    table.insert(nhist, curNear)
    while table.getn(nhist) > Cad.scans do table.remove(nhist, 1) end
    LastNear[i] = nhist
    if IntelStage < 4 then return EmptyIntel(i) end --#DEBUG
    local lv = {}
    if LeverState then lv = LeverState(i) end
    -- blobs d'abord : Danger() s'appuie sur le vecteur de chaque blob
    local okb, blobs, found = pcall(Blobs, i, now)
    if not okb then Json.Emit('err', { where = 'blobs', msg = tostring(blobs) }); blobs = nil end
    if IntelStage < 5 then return { army = i, zones = out, near = near, enemies = seen, levers = lv, blobs = blobs } end --#DEBUG
    local okp, poi = pcall(Poi, i)
    if not okp then Json.Emit('err', { where = 'poi', msg = tostring(poi) }); poi = nil end
    if okb and okp and poi and found then
        local okj, err = pcall(ProjectBlobs, found, poi.team)
        if not okj then Json.Emit('err', { where = 'blob_proj', msg = tostring(err) }) end
    end
    if IntelStage < 6 then return { army = i, zones = out, near = near, enemies = seen, levers = lv, blobs = blobs, poi = poi } end --#DEBUG
    local okf, forces = pcall(Forces, i)
    if not okf then Json.Emit('err', { where = 'forces', msg = tostring(forces) }); forces = nil end
    local oks, sites = pcall(Sites, i)
    if not oks then Json.Emit('err', { where = 'sites', msg = tostring(sites) }); sites = nil end
    local feats = PendingFeats[i]
    PendingFeats[i] = nil
    if IntelStage < 7 then markBlobs = false end --#DEBUG
    if okb and markBlobs then
        local okm, err = pcall(MarkBlobs, i, found)
        if not okm then Json.Emit('err', { where = 'blob_marks', msg = tostring(err) }) end
    end
    if IntelStage < 8 then return { army = i, zones = out, near = near, enemies = seen, levers = lv, blobs = blobs, poi = poi, forces = forces, feats = feats } end --#DEBUG
    local okw, power = pcall(PowerIntel, i, now)
    if not okw then Json.Emit('err', { where = 'power', msg = tostring(power) }); power = nil end
    return { army = i, zones = out, near = near, enemies = seen, levers = lv, poi = poi, forces = forces,
        feats = feats, blobs = blobs, share = ShareOut(i), power = power, sites = sites }
end


--- Amas de structures ennemies connues par categorie (eco, def, lr), pour les cibles virtuelles
--- (issue #114). Une structure n'est retiree du carnet que si sa destruction a ete vue : un amas
--- qui disparait est donc bien detruit. Grille de WAFL_LLMSite.CELL ; les plus lourds d'abord, WAFL_LLMSite.MAX au plus.
function Sites(i)
    local cells = {}
    for _, f in pairs(Known[i] or {}) do
        if f.kind == 'struct' and f.site and f.pos then
            local key = f.site .. ':' .. math.floor(f.pos[1] / WAFL_LLMSite.CELL) .. ':' .. math.floor(f.pos[3] / WAFL_LLMSite.CELL)
            local c = cells[key]
            if not c then
                c = { k = f.site, n = 0, sx = 0, sz = 0, m = 0, o = f.army, key = key }
                cells[key] = c
            end
            c.n = c.n + 1
            c.sx = c.sx + f.pos[1]
            c.sz = c.sz + f.pos[3]
            c.m = c.m + (f.cost or 0)
        end
    end
    local list = {}
    for _, c in pairs(cells) do table.insert(list, c) end
    table.sort(list, function(a, b) if a.m ~= b.m then return a.m > b.m end return a.key < b.key end)
    local out = {}
    for n = 1, math.min(table.getn(list), WAFL_LLMSite.MAX) do
        local c = list[n]
        table.insert(out, { k = c.k, x = Round(c.sx / c.n), z = Round(c.sz / c.n), n = c.n, m = Round(c.m), o = c.o })
    end
    return out
end

--------------------------------------------------------------------------------
-- Points cles : ACU, SACU, experimentaux, defenses antimissiles, lance-missiles
-- nucleaires, Centre logistique, relais, bases et postes avances de l'equipe, avec
-- un indice de danger ; et les cibles ennemies connues (meme sous le brouillard).
--------------------------------------------------------------------------------
local Profiles = {}          -- blueprintId -> { r = portee max, v = vitesse, m = cout masse }
local DANGER_ETA = 60        -- s : un ennemi qui peut etre a portee en moins de 60 s "approche"
local MAX_POI = { acu = 8, sacu = 6, exp = 8, smd = 6, sml = 4, centre = 4, relais = 5, poste = 8 }
local POSTE_DIST = 0.12      -- usine a plus de 12 % de la carte de la base de depart : poste avance
local MAX_FORCES = 2000      -- unites mobiles examinees par IA pour ses groupes (cout borne)
local DRY = 5                -- reserve de ravitaillement (%) sous laquelle une unite est « a sec »

--- Reserve de ravitaillement d'une unite en % (Supply Network), nil si le mod est absent
--- ou si l'unite n'y est pas soumise. A sec : cadence 0,10 et vitesse 0,05, pas de repli seul.
local SupplyMgr
local function Reserve(u)
    if SupplyMgr == nil then
        local ok, m = pcall(import, '/mods/WAFL_SupplyNetwork/lua/SupplyManager.lua')
        SupplyMgr = ok and m and m.IsActive and m or false
    end
    if not SupplyMgr then return nil end
    local ok, active = pcall(SupplyMgr.IsActive)
    if not ok or not active then return nil end
    local r = rawget(u, 'SNReserve')
    if type(r) ~= 'number' then return nil end
    return r
end

local function Cat(name)
    local ok, c = pcall(function() return categories[name] end)
    return ok and c or nil
end

local function Profile(u)
    local ok, bp = pcall(u.GetBlueprint, u)
    if not ok or not bp then return { r = 0, v = 0, m = 0 } end
    local id = bp.BlueprintId or 'x'
    local p = Profiles[id]
    if p then return p end
    local r = 0
    for _, w in ipairs(bp.Weapon or {}) do
        local lbl = string.lower(w.Label or '')
        local wc = string.lower(w.WeaponCategory or '')
        -- armes qui menacent un point au sol : ni anti-aerien, ni contre-mesure, ni arme de mort
        local rc = w.RangeCategory or ''
        if wc ~= 'death' and not string.find(lbl, 'death') and rc ~= 'UWRC_AntiAir' and rc ~= 'UWRC_Countermeasure'
            and (w.MaxRadius or 0) > r and (w.MaxRadius or 0) < 2000 then
            r = w.MaxRadius
        end
    end
    local v = (bp.Air and bp.Air.MaxAirspeed) or (bp.Physics and bp.Physics.MaxSpeed) or 0
    if bp.Physics and bp.Physics.MotionType == 'RULEUMT_None' then v = 0 end
    p = { r = r, v = v or 0, m = (bp.Economy and bp.Economy.BuildCostMass) or 0 }
    Profiles[id] = p
    return p
end

local function Pct(u)
    local ok, hp = pcall(function() return u:GetHealth() / math.max(1, u:GetMaxHealth()) end)
    return ok and Round(hp * 100) or nil
end

--- Ennemis connus de l'equipe i, prets pour le calcul du danger (une fois par releve).
local function Threats(i, now)
    local out = {}
    for _, f in pairs(Known[i] or {}) do
        if f.kind and f.pos and (f.kind == 'struct' or now - f.seen <= RECENT) then
            f.prof = f.prof or Profile(f.unit)
            if f.prof.r > 0 then table.insert(out, f) end
        end
    end
    return out
end

local BLOB_MOVING = 1.5       -- vitesse (unites/s) au-dessus de laquelle le blob est en marche
--- Vecteur d'un blob : position le long de sa route et distance de passage minimale (CPA) au point
--- (x, z). nil si le blob est immobile ou pas encore suivi sur deux releves (vitesse non fiable).
local function BlobAim(b, x, z)
    local sp = b.speed
    if not sp or sp < BLOB_MOVING or (b.age or 1) < 2 then return nil end
    local ux, uz = b.vx / sp, b.vz / sp
    local rx, rz = x - b.x, z - b.z
    return rx * ux + rz * uz, math.abs(rx * uz - rz * ux)
end

--- Indice de danger d'un point : ennemis a portee de tir, et ceux qui peuvent l'etre en moins de 60 s.
--- Danger = ennemis a portee de tir, ou vus en ce moment qui se rapprochent et peuvent y etre en
--- moins de 60 s. Risque = ennemis qui pourraient y etre en moins de 60 s mais ne s'en rapprochent
--- pas (immobiles, qui s'eloignent, ou plus vus depuis le releve). Seul le danger fait le niveau.
--- Unite d'un blob suivi : le vecteur du blob (cap, distance de passage minimale) remplace le test par unite.
-- Masse par classe de menace (land, air, naval) : une structure menace le sol. Globale (limite de locales).
function ClassAdd(t, f)
    local c = (f.kind == 'air' or f.kind == 'naval') and f.kind or 'land'
    t[c] = (t[c] or 0) + f.prof.m
end

local function Danger(threats, x, z, now)
    local d = { n = 0, m = 0, an = 0, am = 0, eta = nil, rn = 0, rm = 0, k = {}, cl = {}, ci = {} }
    for _, f in ipairs(threats) do
        local dx, dz = f.pos[1] - x, f.pos[3] - z
        local dist = math.sqrt(dx * dx + dz * dz)
        local r = f.prof.r + 3
        if dist <= r and f.kind ~= 'struct' and f.seen ~= now then
            -- derniere position connue a portee, mais plus vu : un risque, pas un fait
            d.rn = d.rn + 1
            d.rm = d.rm + f.prof.m
        elseif dist <= r then
            d.n = d.n + 1
            d.m = d.m + f.prof.m
            ClassAdd(d.cl, f)
            d.k[f.kind] = (d.k[f.kind] or 0) + 1
        elseif f.kind ~= 'struct' and f.prof.v > 0 then
            local eta = (dist - r) / f.prof.v
            local along, cpa
            if f.blob and f.seen == now then along, cpa = BlobAim(f.blob, x, z) end
            if along then
                -- unite d'un blob suivi : le vecteur du blob decide (cap, distance de passage, arrivee)
                local b = f.blob
                local beta = (along - r - b.rad) / b.speed
                if beta < 0 then beta = 0 end
                if along > 0 and cpa <= r + b.rad + 20 and beta <= DANGER_ETA then
                    d.an = d.an + 1
                    d.am = d.am + f.prof.m
                    ClassAdd(d.ci, f)
                    if not d.eta or beta < d.eta then d.eta = Round(beta) end
                elseif eta <= DANGER_ETA then
                    d.rn = d.rn + 1
                    d.rm = d.rm + f.prof.m
                end
            elseif eta <= DANGER_ETA then
                local closing = false
                if f.seen == now and f.ppos and f.pseen and now - f.pseen <= 120 then
                    local px, pz = f.ppos[1] - x, f.ppos[3] - z
                    closing = math.sqrt(px * px + pz * pz) - dist >= Cad.closing
                end
                if closing then
                    d.an = d.an + 1
                    d.am = d.am + f.prof.m
                    ClassAdd(d.ci, f)
                    if not d.eta or eta < d.eta then d.eta = Round(eta) end
                else
                    d.rn = d.rn + 1
                    d.rm = d.rm + f.prof.m
                end
            end
        end
    end
    local score = d.m + d.am / 2
    d.lvl = (d.n + d.an == 0) and 0 or score < 600 and 1 or score < 3000 and 2 or score < 12000 and 3 or 4
    d.m = Round(d.m)
    d.am = Round(d.am)
    d.rm = Round(d.rm)
    for _, t in ipairs({ d.cl, d.ci }) do
        for key, v in pairs(t) do t[key] = Round(v) end
    end
    return d
end

--------------------------------------------------------------------------------
-- Blobs : gros rassemblements d'unites mobiles ennemies (armee qui se masse ou formation
-- en marche), trouves par grille : cases de BLOB_CELL, voisines reliees. Chaque blob est
-- suivi d'un releve a l'autre (centroide, vitesse) et marque sur la carte par une IA de
-- l'equipe ; le marqueur suit son centroide.
--------------------------------------------------------------------------------
local BLOB_CELL = 40          -- rayon minimal d'affichage d'un blob (unites de carte)
local BLOB_EPS = 30           -- deux unites a moins de 30 sont voisines (densite point a point)
local BLOB_MINPTS = 4         -- une unite est « dense » avec au moins 4 voisines (elle comprise)
local BLOB_MIN = 20           -- seuil numeraire de base (voir BlobMinUnits)
local BLOB_MIN_FLOOR, BLOB_MIN_CEIL = 12, 80
local BLOB_MASS = 15000       -- ...ou cette masse (quelques experimentaux)
local BLOB_MATCH = 160        -- un blob du releve suivant a moins de 160 : le meme
local BLOB_MARKS = 4          -- blobs marques au plus (les plus lourds)
local BLOB_MARK_MOVE = 40     -- le marqueur suit le centroide des qu'il s'eloigne de 40
local BLOB_RECENT = 100       -- ticks (10 s) : seules les unites vues depuis moins longtemps comptent (sinon fantomes)
local BlobTrack = {}          -- army -> { blobs du releve precedent }
local BlobSeq = {}            -- army -> dernier numero de blob

--- Seuil numeraire d'un blob pour l'equipe de l'IA `i` (revue PR #39 de Wafelmolt) : il croit avec
--- l'avancee economique de la partie (revenu de masse du plus riche des deux camps) et avec le rapport
--- des capacites de production ennemie / alliee. Capacite de production = revenu de masse (poids 1/2)
--- et usines terrestres/aeriennes/navales, chacune comptee 1 + 0,5 par stockage de masse adjacent
--- (DarkLegacy booste fortement la vitesse de production de ces usines), 4 stockages au plus.
--- 20 a 40 de revenu de masse par seconde ; borne entre BLOB_MIN_FLOOR et BLOB_MIN_CEIL.
local FactoryPower = {}           -- army -> { t = tick, v = capacite des usines }
local FACTORY_POWER_EVERY = 300   -- ticks (30 s) entre deux recomptages

local function FactoryCapacity(j)
    local c = FactoryPower[j]
    local now = GetGameTick()
    if c and now - c.t < FACTORY_POWER_EVERY then return c.v end
    local v = 0
    local brain = ArmyBrains[j]
    local list = brain and brain:GetListOfUnits(Memo('fact_struct', function() return categories.FACTORY * categories.STRUCTURE end), false) or {}
    for n, u in ipairs(list) do
        if n > 40 then break end
        if not u.Dead and u:GetFractionComplete() >= 1 then
            local w = 1
            local p = u:GetPosition()
            local near = GetUnitsInRect(Rect(p[1] - 8, p[3] - 8, p[1] + 8, p[3] + 8)) or {}
            local st = 0
            for _, o in ipairs(near) do
                if st < 4 and not o.Dead and o:GetAIBrain() == brain and o:GetFractionComplete() >= 1
                    and EntityCategoryContains(Memo('massstor', function() return categories.MASSSTORAGE * categories.STRUCTURE end), o) then
                    st = st + 1
                end
            end
            v = v + 1 + 0.5 * st
        end
    end
    FactoryPower[j] = { t = now, v = v }
    return v
end

function BlobMinUnits(i)
    local ally, foe, allyF, foeF = 0, 0, 0, 0
    for j, other in ipairs(ArmyBrains) do
        if not ArmyIsCivilian(j) and not other:IsDefeated() then
            local inc = (other:GetEconomyIncome('MASS') or 0) * 10
            local fac = FactoryCapacity(j)
            if j == i or IsAlly(i, j) then ally, allyF = ally + inc, allyF + fac else foe, foeF = foe + inc, foeF + fac end
        end
    end
    local top = math.max(ally, foe, 1)
    -- capacite de production : moyenne du revenu et des usines (une usine ~ 5 de revenu de masse par seconde)
    local pAlly, pFoe = 0.5 * ally + 0.5 * 5 * allyF, 0.5 * foe + 0.5 * 5 * foeF
    local ratio = math.max(0.75, math.min(1.5, (pFoe + 1) / (pAlly + 1)))
    local x = BLOB_MIN * math.sqrt(top / 40) * ratio
    return math.max(BLOB_MIN_FLOOR, math.min(BLOB_MIN_CEIL, math.floor(x + 0.5)))
end

function Blobs(i, now)
    local book = Known[i] or {}
    local pts = {}
    for id, f in pairs(book) do
        if f.kind and f.kind ~= 'struct' and f.pos and now - f.seen <= BLOB_RECENT then table.insert(pts, id) end
    end
    table.sort(pts)
    for _, f in pairs(book) do f.blob = nil end    -- rattache de nouveau plus bas
    -- grille de pas BLOB_EPS pour chercher les voisines ; densite point a point (type DBSCAN) :
    -- une colonne etalee se scinde quand sa densite chute et se recolle quand elle remonte
    local grid = {}
    for _, id in ipairs(pts) do
        local f = book[id]
        local key = math.floor(f.pos[1] / BLOB_EPS) * 4096 + math.floor(f.pos[3] / BLOB_EPS)
        f.gkey = key
        local c = grid[key]
        if not c then c = {}; grid[key] = c end
        table.insert(c, f)
    end
    local eps2 = BLOB_EPS * BLOB_EPS
    local function Neighbours(f)
        local out = {}
        local cx, cz = math.floor(f.pos[1] / BLOB_EPS), math.floor(f.pos[3] / BLOB_EPS)
        for dx = -1, 1 do
            for dz = -1, 1 do
                local c = grid[(cx + dx) * 4096 + (cz + dz)]
                if c then
                    for _, g in ipairs(c) do
                        local ex, ez = g.pos[1] - f.pos[1], g.pos[3] - f.pos[3]
                        if ex * ex + ez * ez <= eps2 then table.insert(out, g) end
                    end
                end
            end
        end
        return out
    end
    local minUnits = BlobMinUnits(i)
    local found, label = {}, {}
    for _, id in ipairs(pts) do
        local f0 = book[id]
        if not label[f0] then
            local nb = Neighbours(f0)
            if table.getn(nb) >= BLOB_MINPTS then
                local b = { n = 0, m = 0, sx = 0, sz = 0, sxx = 0, szz = 0, members = {}, land = 0, air = 0, naval = 0, exp = 0, eng = 0, armies = {} }
                local queue, head = {}, 1
                label[f0] = b
                table.insert(queue, f0)
                while queue[head] do
                    local f = queue[head]
                    head = head + 1
                    f.prof = f.prof or Profile(f.unit)
                    b.n = b.n + 1
                    b.m = b.m + (f.prof.m or 0)
                    b.sx = b.sx + f.pos[1]
                    b.sz = b.sz + f.pos[3]
                    b.sxx = b.sxx + f.pos[1] * f.pos[1]
                    b.szz = b.szz + f.pos[3] * f.pos[3]
                    table.insert(b.members, f)
                    b[f.kind] = (b[f.kind] or 0) + 1
                    b.armies[f.army] = true
                    local fn = Neighbours(f)
                    if table.getn(fn) >= BLOB_MINPTS then      -- seules les unites denses etendent le blob
                        for _, g in ipairs(fn) do
                            if not label[g] then label[g] = b; table.insert(queue, g) end
                        end
                    end
                end
                if b.n >= minUnits or b.m >= BLOB_MASS then
                    b.x, b.z = b.sx / b.n, b.sz / b.n
                    -- rayon du rassemblement (ecart-type de position), au moins une demi-case
                    local var = (b.sxx / b.n - b.x * b.x) + (b.szz / b.n - b.z * b.z)
                    b.rad = math.max(BLOB_CELL / 2, math.sqrt(math.max(0, var)))
                    for _, mf in ipairs(b.members) do mf.blob = b end
                    b.sx, b.sz, b.sxx, b.szz, b.members = nil, nil, nil, nil, nil
                    table.insert(found, b)
                end
            end
        end
    end
    table.sort(found, function(a, b) return a.m > b.m end)
    -- suivi : chaque blob reprend le numero du plus proche du releve precedent
    local prev = BlobTrack[i] or {}
    local used = {}
    local dt = 0
    for _, b in ipairs(found) do
        local best, bd = nil, BLOB_MATCH * BLOB_MATCH
        for n, p in ipairs(prev) do
            local dx, dz = p.x - b.x, p.z - b.z
            local d = dx * dx + dz * dz
            if not used[n] and d < bd then best, bd = n, d end
        end
        if best then
            local p = prev[best]
            used[best] = true
            b.id, b.mark, b.mx, b.mz = p.id, p.mark, p.mx, p.mz
            b.age = (p.age or 1) + 1
            dt = (now - p.t) / 10
            if dt > 0 then
                b.vx = (tonumber(p.vx) or 0) * 0.5 + ((b.x - p.x) / dt) * 0.5
                b.vz = (tonumber(p.vz) or 0) * 0.5 + ((b.z - p.z) / dt) * 0.5
            end
        else
            BlobSeq[i] = (BlobSeq[i] or 0) + 1
            b.id = BlobSeq[i]
            b.age = 1
        end
        b.t = now
    end
    -- blobs disparus : leur marqueur part avec eux
    for n, p in ipairs(prev) do
        if not used[n] and p.mark then DeleteMark(i, p.mark) end
    end
    BlobTrack[i] = found
    local out = {}
    for n, b in ipairs(found) do
        -- vitesse : 0 tant que le blob n'a pas ete suivi sur deux releves
        local vx, vz = tonumber(b.vx) or 0, tonumber(b.vz) or 0
        b.vx, b.vz = vx, vz
        local speed = math.sqrt(vx * vx + vz * vz)
        b.speed = speed
        local e = { id = b.id, x = Round(b.x), z = Round(b.z), zone = ZoneOf(b.x, b.z), n = b.n, m = Round(b.m),
            land = b.land, air = b.air, naval = b.naval, exp = b.exp }
        if speed >= BLOB_MOVING then
            e.v = Round(speed * 10) / 10
            -- ou il sera dans 30 s a cette allure
            local w, h = MapSize()
            local tx = math.min(w, math.max(0, b.x + vx * 30))
            local tz = math.min(h, math.max(0, b.z + vz * 30))
            e.to = ZoneOf(tx, tz)
            e.tx, e.tz = Round(tx), Round(tz)
        end
        if n <= BLOB_MARKS then table.insert(out, e) end
        b.out = e
    end
    return out, found
end

local PROJ_PRIO = { acu = 1, centre = 2, sml = 3, sacu = 4, exp = 5, base = 6, poste = 7 }
local PROJ_MERGE = 60      -- cibles a moins de 60 : un seul objectif (ex. l'ACU dans sa base)
local PROJ_OTHER = 0.05    -- poids de « ailleurs / autre cible » dans la repartition
local PROJ_MIN = 0.05      -- probabilite minimale (5 %) pour figurer dans la sortie
local PROJ_TOP = 3

--- Projections simultanees : pour chaque blob en marche, la probabilite qu'il vise chacun des
--- objectifs de l'equipe (ACU, Centre, bases, postes...), d'apres son cap. Poids gaussien sur la
--- distance de passage (incertitude = rayon du blob + 12 % de la distance, x1,5 si suivi < 3 releves),
--- affaibli avec le temps d'arrivee ; un blob qui s'eloigne d'un objectif ne le vise pas.
function ProjectBlobs(found, team)
    local targets = {}
    for _, e in ipairs(team or {}) do
        if PROJ_PRIO[e.k] then
            local tg
            for _, c in ipairs(targets) do
                local dx, dz = c.x - e.x, c.z - e.z
                if dx * dx + dz * dz <= PROJ_MERGE * PROJ_MERGE then tg = c; break end
            end
            if not tg then
                tg = { x = e.x, z = e.z, zone = e.zone, o = e.o, kinds = {}, prio = 99 }
                table.insert(targets, tg)
            end
            if not tg.kinds[e.k] then
                tg.kinds[e.k] = true
                if PROJ_PRIO[e.k] < tg.prio then tg.prio = PROJ_PRIO[e.k]; tg.o = e.o end
            end
        end
    end
    for _, tg in ipairs(targets) do
        local names = {}
        for k in pairs(tg.kinds) do table.insert(names, k) end
        table.sort(names, function(a, b) return PROJ_PRIO[a] < PROJ_PRIO[b] end)
        local label = ''
        for n, k in ipairs(names) do label = label .. (n > 1 and '+' or '') .. k end
        tg.label = label
    end
    for _, b in ipairs(found) do
        if b.out then
            local list, total = {}, PROJ_OTHER
            for _, tg in ipairs(targets) do
                local along, cpa = BlobAim(b, tg.x, tg.z)
                if along and along > 0 then
                    local sig = (b.rad + 0.12 * along) * ((b.age or 1) < 3 and 1.5 or 1)
                    local eta = along / b.speed
                    local w = math.exp(-0.5 * (cpa / sig) * (cpa / sig)) * math.exp(-eta / 240)
                    total = total + w
                    table.insert(list, { w = w, tg = tg, eta = eta, cpa = cpa })
                end
            end
            if table.getn(list) > 0 then
                table.sort(list, function(a, c) return a.w > c.w end)
                local proj = {}
                for n = 1, math.min(table.getn(list), PROJ_TOP) do
                    local it = list[n]
                    local p = it.w / total
                    if p >= PROJ_MIN then
                        table.insert(proj, { t = it.tg.label, o = it.tg.o, zone = it.tg.zone, x = it.tg.x, z = it.tg.z,
                            p = Round(p * 100), eta = Round(it.eta), cpa = Round(it.cpa) })
                    end
                end
                if table.getn(proj) > 0 then
                    b.out.proj = proj
                    b.out.proj_other = Round(PROJ_OTHER / total * 100)
                end
            end
        end
    end
end

--- Marqueurs des blobs de l'equipe (une seule IA par equipe les pose).
function MarkBlobs(i, found)
    for n, b in ipairs(found) do
        if n > BLOB_MARKS then
            if b.mark then DeleteMark(i, b.mark); b.mark = nil end
        elseif not b.mark or not b.mx or (b.mx - b.x) * (b.mx - b.x) + (b.mz - b.z) * (b.mz - b.z) > BLOB_MARK_MOVE * BLOB_MARK_MOVE then
            if b.mark then DeleteMark(i, b.mark) end
            local text = 'Blob ' .. b.n .. ' u. ' .. Round(b.m / 1000) .. 'k'
            if b.out and b.out.to then text = text .. ' > ' .. b.out.to end
            b.mark = MarkQuiet(i, b.x, b.z, text)
            b.mx, b.mz = b.x, b.z
        end
    end
end

local function TeamArmies(i)
    local team = {}
    for j, other in ipairs(ArmyBrains) do
        if (j == i or IsAlly(i, j)) and not ArmyIsCivilian(j) and not other:IsDefeated() then
            table.insert(team, j)
        end
    end
    return team
end

-- Defenses alliees autour d'un point (valeur en masse par classe de menace repondue, boucliers, murs),
-- pour la securite de zone du pont (bridge/src/safety.rs). Globales (limite de locales). Une structure
-- anti-air compte pour l'air, anti-sous-marin pour le naval, le reste des armes sol pour la terre.
DefProfiles = {}
function DefClass(u)
    local ok, bp = pcall(u.GetBlueprint, u)
    if not ok or not bp then return nil end
    local id = bp.BlueprintId or 'x'
    local c = DefProfiles[id]
    if c ~= nil then return c end
    c = false
    if EntityCategoryContains(categories.WALL, u) then c = 'wall'
    elseif EntityCategoryContains(categories.SHIELD, u) then c = 'shield'
    else
        local l, a, n = false, false, false
        for _, w in ipairs(bp.Weapon or {}) do
            local rc = w.RangeCategory or ''
            if rc == 'UWRC_AntiAir' then a = true
            elseif rc == 'UWRC_AntiNavy' then n = true
            elseif rc == 'UWRC_DirectFire' or rc == 'UWRC_IndirectFire' then l = true end
        end
        if a or n or l then c = { l = l, a = a, n = n } end
    end
    DefProfiles[id] = c
    return c
end

DEF_RADIUS = 45
DEF_MAX_UNITS = 600
function DefScan(brain)
    local out = {}
    local cat = Memo('def_scan', function() return categories.STRUCTURE * (categories.DEFENSE + categories.SHIELD + categories.WALL) end)
    for n, u in ipairs(brain:GetListOfUnits(cat, false) or {}) do
        if n > DEF_MAX_UNITS then break end
        if not u.Dead then
            local c = DefClass(u)
            if c then
                local pos = u:GetPosition()
                local ok, bp = pcall(u.GetBlueprint, u)
                local m = (ok and bp and bp.Economy and bp.Economy.BuildCostMass) or 0
                local hp = 1
                pcall(function() hp = u:GetHealth() / math.max(1, u:GetMaxHealth()) end)
                table.insert(out, { c = c, x = pos[1], z = pos[3], m = m * hp })
            end
        end
    end
    return out
end

-- Forces mobiles alliees de combat de l'armee (masse par classe), pour la tenue d'un lieu. Hors ACU et ingenieurs.
MOB_MAX_UNITS = 500
function MobScan(brain)
    local out = {}
    local cat = Memo('combat_nosacu', function()
        return categories.MOBILE * (categories.LAND + categories.NAVAL + categories.AIR)
            - categories.ENGINEER - categories.COMMAND - Cat('SUBCOMMANDER')
    end)
    for n, u in ipairs(brain:GetListOfUnits(cat, false) or {}) do
        if n > MOB_MAX_UNITS then break end
        if not u.Dead then
            local m = Profile(u).m
            if m > 0 then
                local pos = u:GetPosition()
                local c = EntityCategoryContains(categories.AIR, u) and 'a' or EntityCategoryContains(categories.NAVAL, u) and 'n' or 'l'
                table.insert(out, { c = c, x = pos[1], z = pos[3], m = m })
            end
        end
    end
    return out
end

function MobAround(scan, x, z)
    local d = { l = 0, a = 0, n = 0 }
    local r2 = DEF_RADIUS * DEF_RADIUS
    for _, e in ipairs(scan) do
        if (e.x - x) ^ 2 + (e.z - z) ^ 2 <= r2 then d[e.c] = d[e.c] + e.m end
    end
    for key, v in pairs(d) do d[key] = Round(v) end
    return d
end

function DefAround(scan, x, z)
    local d = { l = 0, a = 0, n = 0, s = 0, w = 0 }
    local r2 = DEF_RADIUS * DEF_RADIUS
    for _, e in ipairs(scan) do
        if (e.x - x) ^ 2 + (e.z - z) ^ 2 <= r2 then
            if e.c == 'wall' then d.w = d.w + e.m
            elseif e.c == 'shield' then d.s = d.s + e.m
            else
                if e.c.l then d.l = d.l + e.m end
                if e.c.a then d.a = d.a + e.m end
                if e.c.n then d.n = d.n + e.m end
            end
        end
    end
    for key, v in pairs(d) do d[key] = Round(v) end
    return d
end

--- Fiche d'un point cle de l'equipe.
local function PoiEntry(k, army, x, z, threats, extra)
    local e = { k = k, o = army, x = Round(x), z = Round(z), zone = ZoneOf(x, z), danger = Danger(threats, x, z, GetGameTick()) }
    for key, v in pairs(extra or {}) do e[key] = v end
    return e
end

--- Groupes de combat mobiles de l'armee i, par zone : nombre, masse, reserve moyenne de
--- ravitaillement et unites a sec. Sert au tableau d'arbitrage du pont.
-- Roles aeriens du repli par groupe (issue #111) : chasse = anti-air, frappe = bombardiers, canonnieres, torpilleurs.
-- Globale (limite de 200 locales par fonction en Lua 5.0).
function AirCat(role)
    return Memo('air_' .. role, function()
        if role == 'chasse' then
            return categories.AIR * categories.ANTIAIR - categories.BOMBER - categories.GROUNDATTACK - categories.EXPERIMENTAL
        end
        return categories.AIR * (categories.BOMBER + categories.GROUNDATTACK) - categories.EXPERIMENTAL
    end)
end

function Forces(i)
    local brain = ArmyBrains[i]
    local cat = Memo('combat_nosacu', function()
        return categories.MOBILE * (categories.LAND + categories.NAVAL + categories.AIR)
            - categories.ENGINEER - categories.COMMAND - Cat('SUBCOMMANDER')
    end)
    local units = brain:GetListOfUnits(cat, false) or {}
    local zones, order = {}, {}
    local nowS = GetGameTimeSeconds()
    for n, u in ipairs(units) do
        if n > MAX_FORCES then break end
        if not u.Dead then
            local pos = u:GetPosition()
            local zn = ZoneOf(pos[1], pos[3])
            local g = zones[zn]
            if not g then
                g = { zone = zn, n = 0, m = 0, x = 0, z = 0, air = 0, rn = 0, rs = 0, dry = 0, land = 0, lfree = 0, lx = 0, lz = 0, l2 = 0, ac = 0, acx = 0, acz = 0, af = 0, afx = 0, afz = 0 }
                zones[zn] = g
                table.insert(order, zn)
            end
            g.n = g.n + 1
            g.m = g.m + Profile(u).m
            g.x = g.x + pos[1]
            g.z = g.z + pos[3]
            if EntityCategoryContains(categories.AIR, u) then
                g.air = g.air + 1
                -- roles aeriens (repli par groupe, issue #111) : chasse (anti-air) et frappe (bombardiers, canonnieres, torpilleurs) ; sommes seulement
                if EntityCategoryContains(AirCat('chasse'), u) then
                    g.ac = g.ac + 1; g.acx = g.acx + pos[1]; g.acz = g.acz + pos[3]
                elseif EntityCategoryContains(AirCat('frappe'), u) then
                    g.af = g.af + 1; g.afx = g.afx + pos[1]; g.afz = g.afz + pos[3]
                end
            end

            -- terrestres seulement : centre et dispersion (repli par groupe, issue #106) ; sommes, aucune liste gardee
            if EntityCategoryContains(Memo('land_only', function() return categories.LAND end), u) then
                g.land = g.land + 1
                g.lx = g.lx + pos[1]
                g.lz = g.lz + pos[3]
                g.l2 = g.l2 + pos[1] * pos[1] + pos[3] * pos[3]
                -- prenables par un repli : meme categorie que l'ordre, terminees, hors mission longue (compte seulement)
                if LLMRetreat.LandCat() and EntityCategoryContains(LLMRetreat.LandCat(), u) and u:GetFractionComplete() >= 1 and not LLMRetreat.Busy(u, nowS) then
                    g.lfree = g.lfree + 1
                end
            end
            local res = Reserve(u)
            if res then
                g.rn = g.rn + 1
                g.rs = g.rs + res
                if res < DRY then g.dry = g.dry + 1 end
            end
        end
    end
    local out = {}
    for _, zn in ipairs(order) do
        local g = zones[zn]
        local e = { zone = zn, n = g.n, m = Round(g.m), x = Round(g.x / g.n), z = Round(g.z / g.n), air = g.air }
        if g.rn > 0 then e.res = Round(g.rs / g.rn); e.dry = g.dry end
        if g.land > 0 then
            local cx, cz = g.lx / g.land, g.lz / g.land
            e.land = g.land
            e.lfree = g.lfree
            e.lx = Round(cx)
            e.lz = Round(cz)
            e.gr = Round(math.sqrt(math.max(0, g.l2 / g.land - cx * cx - cz * cz)))  -- rayon quadratique moyen
        end
        if g.ac > 0 then e.ac = g.ac; e.acx = Round(g.acx / g.ac); e.acz = Round(g.acz / g.ac) end
        if g.af > 0 then e.af = g.af; e.afx = Round(g.afx / g.af); e.afz = Round(g.afz / g.af) end
        table.insert(out, e)
    end
    table.sort(out, function(a, b) return a.m > b.m end)
    return out
end

--------------------------------------------------------------------------------
-- Puissance de combat (issue #66, etape 1 : MESURE SEULE, aucune decision n'en depend).
-- Voir LLMPower.lua. Journalise, pour l'equipe de l'IA i, la puissance de ses groupes et celle
-- de l'ennemi connu (vu depuis moins de RECENT), en lineaire et en quadratique, avec la
-- confiance c (part vue de la force ennemie reelle, VisShare) et, si Supply est actif, le
-- facteur de cadence alpha selon la reserve (ACU exempt : exclu de la mesure, voir #67).
-- Limite connue : les PV d'une unite ennemie sont ses PV max reels (recherche comprise) et
-- sa sante au dernier contact ; les bonus de degats de recherche ne sont pas pris en compte.
--------------------------------------------------------------------------------
local POWER_EVERY = 3        -- une mesure tous les 3 releves (15 s) : cout borne
local PowerCount = {}
local PowerLevelsDone = false

local function PowerZone(zones, zn)
    local z = zones[zn]
    if not z then
        z = { own = Power.NewSide(), en = Power.NewSide() }
        zones[zn] = z
    end
    return z
end

local function SupplyAcc() return { n = 0, res = 0, alpha = 0, dry = 0 } end
local function SupplyAdd(a, res, alpha)
    if not res then return end
    a.n = a.n + 1
    a.res = a.res + res
    a.alpha = a.alpha + alpha
    if res < DRY then a.dry = a.dry + 1 end
end
local function SupplyOut(a)
    if a.n <= 0 then return nil end
    return { n = a.n, res = Round(a.res / a.n), alpha = Round(100 * a.alpha / a.n) / 100, dry = a.dry }
end

function PowerIntel(i, now)
    PowerCount[i] = (PowerCount[i] or 0) + 1
    local q = PowerCount[i] - 1
    if q - math.floor(q / POWER_EVERY) * POWER_EVERY ~= 0 then return nil end  -- pas de % en Lua 5.0
    if not PowerLevelsDone then
        PowerLevelsDone = true
        local ok, m = pcall(import, '/mods/WAFL_SupplyNetwork/lua/SupplyConfig.lua')
        if ok and m and m.Config then Power.SetLevels(m.Config.Levels) end
    end
    local own, en = Power.NewSide(), Power.NewSide()
    local zones = {}
    local supOwn, supEn, relays = SupplyAcc(), SupplyAcc(), 0
    -- nos groupes : toute l'equipe, ACU exclu (SACU inclus)
    local cat = Memo('combat_acu_out', function()
        return categories.MOBILE * (categories.LAND + categories.NAVAL + categories.AIR)
            - categories.ENGINEER - categories.COMMAND
    end)
    for _, j in ipairs(TeamArmies(i)) do
        local units = ArmyBrains[j]:GetListOfUnits(cat, false) or {}
        for n, u in ipairs(units) do
            if n > MAX_FORCES then break end
            if not u.Dead then
                local ok, bp = pcall(u.GetBlueprint, u)
                if ok and bp then
                    local p = Power.CombatProfile(bp)
                    if p.dg > 0 or p.da > 0 then
                        local okh, hp = pcall(function() return u:GetHealth() end)
                        local res = Reserve(u)
                        local alpha = Power.Alpha(res)
                        SupplyAdd(supOwn, res, alpha)
                        local air = EntityCategoryContains(categories.AIR, u)
                        local pos = u:GetPosition()
                        Power.AddUnit(own, p, okh and hp or p.hp, alpha, air, true)
                        local pz = PowerZone(zones, ZoneOf(pos[1], pos[3]))
                        Power.AddUnit(pz.own, p, okh and hp or p.hp, alpha, air, true)
                        -- chasse : nos unites aeriennes anti-air seules (classe aa de pz.ach), pour le repli par groupe air
                        if air and p.da > 0 then
                            pz.ach = pz.ach or Power.NewSide()
                            Power.AddUnit(pz.ach, p, okh and hp or p.hp, alpha, true, true)
                        end
                    end
                end
            end
        end
    end
    -- ennemis connus (mobiles, vus recemment)
    for _, f in pairs(Known[i] or {}) do
        local u = f.unit
        if f.kind == 'struct' then
            if f.relay == nil then
                f.relay = Cat('SUPPLYRELAY') and EntityCategoryContains(Cat('SUPPLYRELAY'), u) and true or false
            end
            if f.relay then relays = relays + 1 end
        elseif f.kind and f.kind ~= 'eng' and f.pos and now - f.seen <= RECENT then
            if f.cp == nil then
                local ok, bp = pcall(u.GetBlueprint, u)
                f.cp = ok and bp and Power.CombatProfile(bp) or false
                f.mob = EntityCategoryContains(categories.MOBILE, u) and true or false
                f.air = EntityCategoryContains(categories.AIR, u) and true or false
                f.cmd = EntityCategoryContains(categories.COMMAND, u) and true or false
            end
            if f.cp and f.mob and not f.cmd and (f.cp.dg > 0 or f.cp.da > 0) then
                if f.seen == now then
                    local ok, frac = pcall(function() return u:GetHealth() / math.max(1, u:GetMaxHealth()) end)
                    f.hpf = ok and frac or 1
                    f.res = Reserve(u)
                end
                local okm, mx = pcall(u.GetMaxHealth, u)
                local hp = (okm and mx or f.cp.hp) * (f.hpf or 1)
                local alpha = Power.Alpha(f.res)
                SupplyAdd(supEn, f.res, alpha)
                Power.AddUnit(en, f.cp, hp, alpha, f.air, true)
                Power.AddUnit(PowerZone(zones, ZoneOf(f.pos[1], f.pos[3])).en, f.cp, hp, alpha, f.air, true)
            end
        end
    end
    local vs = VisShare[i] or {}
    local c = { sol = vs.land or vs.naval or 1, air = vs.air or 1 }
    c.aa = c.sol
    local r, rv, est = {}, {}, {}
    for _, k in ipairs({ 'sol', 'air', 'aa' }) do
        local e = Power.Scale(en[k], c[k], SHARE_FLOOR)
        est[k] = Power.Out(e)
        r[k] = Power.OutRatios(Power.Ratios(own[k], e, c[k]))
        rv[k] = Power.OutRatios(Power.Ratios(own[k], en[k], c[k]))
    end
    local zout = {}
    for zn, z in pairs(zones) do
        local e = { z = zn }
        local any = false
        for _, k in ipairs({ 'sol', 'air' }) do
            if z.own[k].n > 0 or z.en[k].n > 0 then
                any = true
                e[k] = { o = Power.Out(z.own[k]), e = Power.Out(z.en[k]) }
            end
        end
        -- anti-air ennemi vu (mobiles) et notre chasse : adversaire et force du repli par groupe air
        if z.en.aa.n > 0 then e.aae = Power.Out(z.en.aa); any = true end
        if z.ach then e.ach = Power.Out(z.ach.aa); any = true end
        if any then table.insert(zout, e) end
    end
    table.sort(zout, function(a, b) return a.z < b.z end)
    local sup = nil
    if SupplyMgr then
        sup = { own = SupplyOut(supOwn), en = SupplyOut(supEn), relays = relays }
    end
    return {
        own = { sol = Power.Out(own.sol), air = Power.Out(own.air), aa = Power.Out(own.aa) },
        en = { sol = Power.Out(en.sol), air = Power.Out(en.air), aa = Power.Out(en.aa) },
        est = est, c = { sol = Round(c.sol * 100) / 100, air = Round(c.air * 100) / 100 },
        r = r, rv = rv, sup = sup, zones = zout,
    }
end

local POI_CATS = {
    { 'acu', function() return categories.COMMAND end },
    { 'sacu', function() return Cat('SUBCOMMANDER') end },
    { 'exp', function() return Memo('exp_mobile', function() return categories.EXPERIMENTAL * categories.MOBILE end) end },
    { 'smd', function() return Memo('smd_silo', function() return categories.ANTIMISSILE * categories.SILO * categories.STRUCTURE end) end },
    { 'sml', function() return Memo('nuke_silo', function() return categories.NUKE * categories.SILO * categories.STRUCTURE end) end },
    { 'centre', function() return Cat('EVOCAP') end },
    { 'relais', function() return Cat('SUPPLYRELAY') end },
}

function Poi(i)
    local now = GetGameTick()
    local threats = Threats(i, now)
    local w, h = MapSize()
    local team, enemy = {}, {}
    for _, j in ipairs(TeamArmies(i)) do
        local brain = ArmyBrains[j]
        for _, pc in ipairs(POI_CATS) do
            local k = pc[1]
            local okc, cat = pcall(pc[2])
            if okc and cat then
                local units = brain:GetListOfUnits(cat, false) or {}
                local list = {}
                for _, u in ipairs(units) do
                    if not u.Dead and (k ~= 'exp' or not EntityCategoryContains(categories.STRUCTURE, u)) then
                        local pos = u:GetPosition()
                        local done = true
                        pcall(function() done = u:GetFractionComplete() >= 1 end)
                        if done then
                            local extra = { hp = Pct(u), m = Profile(u).m }
                            if k == 'acu' then
                                local oks, sbp = pcall(u.GetBlueprint, u)
                                extra.spd = oks and sbp and sbp.Physics and sbp.Physics.MaxSpeed or nil
                            end
                            local res = Reserve(u)
                            if res and res < 100 then extra.res = Round(res) end
                            table.insert(list, PoiEntry(k, j, pos[1], pos[3], threats, extra))
                        end
                    end
                end
                -- relais : seulement ceux en danger ; les autres sont trop nombreux
                if k == 'relais' then
                    local hot = {}
                    for _, e in ipairs(list) do if e.danger.lvl > 0 then table.insert(hot, e) end end
                    list = hot
                end
                table.sort(list, function(a, b) return a.danger.lvl > b.danger.lvl end)
                for n = 1, math.min(table.getn(list), MAX_POI[k] or 4) do table.insert(team, list[n]) end
            end
        end
        -- base de depart et postes avances (usines loin de la base, regroupees par zone)
        local bx, bz = StartPos(brain)
        local dscan, mscan = DefScan(brain), MobScan(brain)
        if bx then table.insert(team, PoiEntry('base', j, bx, bz, threats, { def = DefAround(dscan, bx, bz), mob = MobAround(mscan, bx, bz) })) end
        local far2 = (math.max(w, h) * POSTE_DIST) ^ 2
        local postes, porder = {}, {}
        for _, u in ipairs(brain:GetListOfUnits(Memo('fact_struct', function() return categories.FACTORY * categories.STRUCTURE end), false) or {}) do
            local pos = u:GetPosition()
            if not bx or (pos[1] - bx) ^ 2 + (pos[3] - bz) ^ 2 > far2 then
                local zn = ZoneOf(pos[1], pos[3])
                local pt = postes[zn]
                if not pt then pt = { n = 0, x = 0, z = 0 }; postes[zn] = pt; table.insert(porder, zn) end
                pt.n = pt.n + 1
                pt.x = pt.x + pos[1]
                pt.z = pt.z + pos[3]
            end
        end
        table.sort(porder)
        for n = 1, math.min(table.getn(porder), MAX_POI.poste) do
            local pt = postes[porder[n]]
            table.insert(team, PoiEntry('poste', j, pt.x / pt.n, pt.z / pt.n, threats, { usines = pt.n, def = DefAround(dscan, pt.x / pt.n, pt.z / pt.n), mob = MobAround(mscan, pt.x / pt.n, pt.z / pt.n) }))
        end
    end
    -- cibles ennemies connues : ACU et experimentaux (vus depuis peu), batiments strategiques et
    -- bases (usines) gardes en memoire sous le brouillard jusqu'a ce qu'on les voie detruits
    local bases, border = {}, {}
    for id, f in pairs(Known[i] or {}) do
        if f.pos and f.tag == nil then
            local u = f.unit
            local tag = false
            pcall(function()
                if EntityCategoryContains(categories.COMMAND, u) then tag = 'acu'
                elseif EntityCategoryContains(categories.EXPERIMENTAL, u) then tag = 'exp'
                elseif EntityCategoryContains(Memo('nuke_silo', function() return categories.NUKE * categories.SILO * categories.STRUCTURE end), u) then tag = 'sml'
                elseif EntityCategoryContains(Memo('smd_silo', function() return categories.ANTIMISSILE * categories.SILO * categories.STRUCTURE end), u) then tag = 'smd'
                elseif EntityCategoryContains(Memo('arty_strat', function() return categories.ARTILLERY * categories.STRATEGIC * categories.STRUCTURE end), u) then tag = 'arty'
                elseif EntityCategoryContains(Memo('fact_struct', function() return categories.FACTORY * categories.STRUCTURE end), u) then tag = 'usine'
                end
            end)
            f.tag = tag
        end
        if f.pos and f.tag then
            if f.tag == 'usine' then
                local key = f.army .. ':' .. ZoneOf(f.pos[1], f.pos[3])
                local b = bases[key]
                if not b then
                    b = { k = 'base', o = f.army, zone = ZoneOf(f.pos[1], f.pos[3]), n = 0, x = 0, z = 0 }
                    bases[key] = b
                    table.insert(border, key)
                end
                b.n = b.n + 1
                b.x = b.x + f.pos[1]
                b.z = b.z + f.pos[3]
            elseif f.kind == 'struct' or now - f.seen <= LOST_MOBILE then
                table.insert(enemy, { k = f.tag, o = f.army, x = Round(f.pos[1]), z = Round(f.pos[3]),
                    zone = ZoneOf(f.pos[1], f.pos[3]), age = Round((now - f.seen) / 10) })
            end
        end
    end
    table.sort(border)
    for _, key in ipairs(border) do
        local b = bases[key]
        table.insert(enemy, { k = 'base', o = b.o, zone = b.zone, x = Round(b.x / b.n), z = Round(b.z / b.n), usines = b.n })
    end
    table.sort(enemy, function(a, b) return (a.age or 0) < (b.age or 0) end)
    while table.getn(enemy) > 20 do table.remove(enemy) end
    return { team = team, enemy = enemy, w = w, h = h }
end

local function CountUnits(brain, cat)
    local units = brain:GetListOfUnits(cat, false)
    return units and table.getn(units) or 0
end

function LobbyTeam(brain)
    local setup = ScenarioInfo and ScenarioInfo.ArmySetup and ScenarioInfo.ArmySetup[brain.Name]
    return setup and setup.Team and (setup.Team - 1) or 0
end

--- Choix du lobby pour une IA (option de joueur WAFL_LLM) : identifiant de modele (chaine),
--- 'default' pour l'ancienne case cochee (true, PR #86), nil si non pilotee.
local function LobbyLLM(setup)
    local v = setup and setup.WAFL_LLM
    if v == true then return 'default' end
    if type(v) == 'string' and v ~= '' then return v end
    return nil
end

local function ArmySummary(i, brain)
    local s = {
        i = i,
        nick = brain.Nickname,
        human = (brain.BrainType == 'Human'),
        dead = brain:IsDefeated() and true or false,
        lt = LobbyTeam(brain),   -- equipe du lobby (diagnostic : le pont l'affiche avec les allies reels)
    }
    if s.dead then return s end
    -- personnage M28 (voix et ton du pont) : numéro de M28Chat.refiAssignedPersonality
    if not s.human then
        local ok, pers = pcall(function() return rawget(brain, 'M28ChatPers') end)
        if ok and type(pers) == 'number' then s.pers = pers end
    end
    local setup = ScenarioInfo and ScenarioInfo.ArmySetup and ScenarioInfo.ArmySetup[brain.Name]
    s.llm = LobbyLLM(setup)   -- modele choisi dans le lobby ; le pont prend le defaut si absent ou inconnu
    s.allies = {}
    for j, other in ipairs(ArmyBrains) do
        if j ~= i and not ArmyIsCivilian(j) and IsAlly(i, j) then
            table.insert(s.allies, j)
        end
    end
    -- GetEconomyIncome rend un revenu par tick : x10 pour l'avoir par seconde
    s.m_in = Round(brain:GetEconomyIncome('MASS') * 10)
    s.e_in = Round(brain:GetEconomyIncome('ENERGY') * 10)
    s.m_st = Round(brain:GetEconomyStored('MASS'))
    s.e_st = Round(brain:GetEconomyStored('ENERGY'))
    s.m_use = Round(brain:GetEconomyRequested('MASS') * 10)
    s.e_use = Round(brain:GetEconomyRequested('ENERGY') * 10)
    s.m_pct = Round(brain:GetEconomyStoredRatio('MASS') * 100)
    s.e_pct = Round(brain:GetEconomyStoredRatio('ENERGY') * 100)
    local x, z = StartPos(brain)
    if x then s.home = ZoneOf(x, z) end
    s.land = CountUnits(brain, Memo('land_mobile_noeng', function() return categories.LAND * categories.MOBILE - categories.ENGINEER end))
    s.air = CountUnits(brain, Memo('air_mobile', function() return categories.AIR * categories.MOBILE end))
    s.naval = CountUnits(brain, Memo('naval_mobile', function() return categories.NAVAL * categories.MOBILE end))
    s.eng = CountUnits(brain, categories.ENGINEER)
    s.struct = CountUnits(brain, categories.STRUCTURE)
    s.exp = CountUnits(brain, categories.EXPERIMENTAL)
    s.acu = CountUnits(brain, categories.COMMAND)
    -- masse ennemie detruite depuis le debut (statistique du moteur) : score des hauts faits
    pcall(function() s.kmass = Round(brain:GetArmyStat('Enemies_MassValue_Destroyed', 0).Value or 0) end)
    local rpOf = rawget(_G, 'WAFL_LLM_RP')
    if rpOf then
        local ok, rp = pcall(rpOf, i)
        if ok and rp then s.rp = Round(rp) end
    end
    return s
end

--- Option de lobby WAFL_LLM_Piloted (identique chez tous les joueurs et dans le replay) :
--- allies (defaut : IA alliees d'un humain), none, team1 a team8 (equipe du lobby), all.
--- Le numero d'equipe du lobby est ArmySetup.Team - 1 (Team 1 = « sans equipe »).
local function PilotedMode()
    local o = ScenarioInfo and ScenarioInfo.Options and ScenarioInfo.Options.WAFL_LLM_Piloted
    if o == 'none' or o == 'all' then return o end
    if o == 'slots' or (type(o) == 'string' and string.find(o, '^team[1-8]$')) then return o end
    return 'allies'
end

--- L'armee i est-elle dans l'equipe `n` du lobby ET dans la meme equipe reelle (alliance du moteur)
--- que la premiere armee de cette equipe ? Une seule equipe reelle est pilotee, jamais un melange.
function InLobbyTeam(i, brain, n)
    if LobbyTeam(brain) ~= n then return false end
    for j, other in ipairs(ArmyBrains) do
        if not ArmyIsCivilian(j) and LobbyTeam(other) == n then
            return j == i or IsAlly(i, j)
        end
    end
    return false
end

--- Mode debug (option de lobby, lue ici : identique chez tous) : les equipes 100 % IA parlent
--- dans le chat « tous ».
local function DebugChat()
    local o = ScenarioInfo and ScenarioInfo.Options and ScenarioInfo.Options.WAFL_LLM_Debug
    return o == 'on' or o == 2
end

--- L'equipe de l'IA i compte-t-elle un humain ?
local function TeamHasHuman(i)
    for j, other in ipairs(ArmyBrains) do
        if j ~= i and other.BrainType == 'Human' and IsAlly(i, j) then return true end
    end
    return false
end

--- L'IA i est-elle pilotee par le pont, selon l'option de lobby WAFL_LLM_Piloted.
local function TalksToHumans(i, brain)
    if brain.BrainType == 'Human' or ArmyIsCivilian(i) or brain:IsDefeated() then return false end
    local mode = PilotedMode()
    if mode == 'none' then return false end
    if mode == 'all' then return true end
    if mode == 'slots' then
        local setup = ScenarioInfo and ScenarioInfo.ArmySetup and ScenarioInfo.ArmySetup[brain.Name]
        return LobbyLLM(setup) ~= nil
    end
    local n = tonumber(string.sub(mode, 5))   -- 'teamN' : equipe N du lobby
    if string.sub(mode, 1, 4) == 'team' and n then return InLobbyTeam(i, brain, n) end
    return TeamHasHuman(i)
end

--- Production recente d'une IA : unites mobiles terminees depuis 2 min, par type.
--- Une unite est comptee la premiere fois qu'on la voit terminee (le premier releve sert de base).
local BUILT_WINDOW = 120
local OwnSeen = {}   -- army -> { entityId -> true }
local Built = {}     -- army -> liste { t = secondes, kind = 'land'|'air'|'naval'|'exp'|'eng' }
local EngStat = {}   -- army -> { built = total construits, lost = total perdus, times = { secondes des pertes } }
local ENG_LOST_WINDOW = 300
local AirLost = {}   -- army -> { secondes des pertes d'avions } (letalite de l'air ennemi, fenetre ENG_LOST_WINDOW)
-- Parametres : i (indice de l'armee), brain (son AIBrain). Rend { land, air, naval, exp, eng } = unites terminees
-- dans les BUILT_WINDOW dernieres secondes, plus eng_total/eng_lost/eng_lost5 (ingenieurs) et air_lost5 (avions
-- perdus en ENG_LOST_WINDOW secondes, indicateur de la letalite de l'air ennemi).
local function RecentProduction(i, brain)
    local now = GetGameTimeSeconds()
    local first = OwnSeen[i] == nil
    local seen = OwnSeen[i] or {}
    OwnSeen[i] = seen
    local list = Built[i] or {}
    Built[i] = list
    local eng = EngStat[i] or { built = 0, lost = 0, times = {} }
    EngStat[i] = eng
    local units = brain:GetListOfUnits(categories.MOBILE, false) or {}
    local alive = {}
    for _, u in ipairs(units) do
        local id = u:GetEntityId()
        local done = true
        pcall(function() done = u:GetFractionComplete() >= 1 end)
        if done then
            alive[id] = true
            if not seen[id] then
                local kind = Kind(u)
                seen[id] = kind or true
                if kind and not first then table.insert(list, { t = now, kind = kind }) end
                if kind == 'eng' then eng.built = eng.built + 1 end
            end
        end
    end
    for id, kind in pairs(seen) do
        if not alive[id] then
            -- un ingenieur qui disparait (mort, pas transforme) compte comme perdu
            if kind == 'eng' and not first then
                eng.lost = eng.lost + 1
                table.insert(eng.times, now)
            end
            if kind == 'air' and not first then
                local al = AirLost[i] or {}
                AirLost[i] = al
                table.insert(al, now)
            end
            seen[id] = nil
        end
    end
    local air5 = {}
    for _, t in ipairs(AirLost[i] or {}) do
        if now - t <= ENG_LOST_WINDOW then table.insert(air5, t) end
    end
    AirLost[i] = air5
    local recent = {}
    for _, t in ipairs(eng.times) do
        if now - t <= ENG_LOST_WINDOW then table.insert(recent, t) end
    end
    eng.times = recent
    local out = { land = 0, air = 0, naval = 0, exp = 0, eng = 0,
        eng_total = eng.built, eng_lost = eng.lost, eng_lost5 = table.getn(recent),
        air_lost5 = table.getn(air5) }
    local keep = {}
    for _, b in ipairs(list) do
        if now - b.t <= BUILT_WINDOW then
            table.insert(keep, b)
            if out[b.kind] then out[b.kind] = out[b.kind] + 1 end
        end
    end
    Built[i] = keep
    return out
end

--- Construit l'etat de toutes les armees (sans l'ecrire) : separe pour que le banc mesure construction et ecriture.
function BuildState()
    local armies = {}
    local intel = {}
    local marked = {}   -- equipes dont une IA pose deja les marqueurs de blobs
    for i, brain in ipairs(ArmyBrains) do
        if not ArmyIsCivilian(i) then
            local summary = ArmySummary(i, brain)
            summary.piloted = TalksToHumans(i, brain)
            table.insert(armies, summary)
            if TalksToHumans(i, brain) then
                local okb, built = pcall(RecentProduction, i, brain)
                if okb then summary.built = built end
                local lead = true
                for j in pairs(marked) do
                    if IsAlly(i, j) then lead = false end
                end
                if lead then marked[i] = true end
                local ok, res = pcall(TeamIntel, i, brain, lead)
                if ok then
                    table.insert(intel, res)
                else
                    Json.Emit('err', { where = 'intel', msg = tostring(res) })
                end
            end
        end
    end
    return { tick = GetGameTick(), armies = armies, intel = intel, debug = DebugChat(), piloted = PilotedMode() }
end

-- Etat en deltas (issue #76) : un etat complet au depart, sur demande du pont (Actions.state, apres un trou de sequence) et tous
-- les Delta.every paquets ; sinon le patch depuis le dernier etat envoye. `armies` (cle `i`) et `intel` (cle `army`) passent en
-- cartes indexees par numero d'armee pour que le diff ne depende pas de la position ; le pont les remet en listes triees.
-- (une seule locale : le chunk est a 199 sur 200, limite de Lua 5.0)
local Delta = { sent = nil, seq = -1, since = 0, every = 12 }

function EmitState(full)
    local s = BuildState()
    for _, f in ipairs({ { 'armies', 'i' }, { 'intel', 'army' } }) do
        local m = {}
        for _, e in ipairs(s[f[1]]) do m[tostring(e[f[2]])] = e end
        s[f[1]] = m
    end
    Delta.seq = math.mod(Delta.seq + 1, 2704)
    if full or not Delta.sent or Delta.since >= Delta.every then
        Json.EmitPacket('F', Delta.seq, s)
        Delta.since = 0
    else
        Json.EmitPacket('D', Delta.seq, Json.Diff(Delta.sent, s))
        Delta.since = Delta.since + 1
    end
    Delta.sent = Json.Copy(s)
end

-- ===== Mesure de la valeur des ACU (issue #67, etape 1 : journalisation SEULE, aucune decision changee) =====
-- Emet dans le log (« WAFLLLM {json} ») :
--   k='acu'       : etat d'un ACU (ameliorations, cout, valeur tactique, PV, DPS des armes, S = racine(PV x DPS)),
--                   a la creation, a chaque changement d'amelioration, puis toutes les ACU_REPORT_S secondes ;
--   k='acu_death' : mort d'un ACU, tout de suite (contexte, PV, ennemis a 40, poussee, trace), puis k='acu_death_end' 12 s apres
--                   (le temps de l'explosion) : masse detruite par l'armee de l'ACU
--                   pendant la fenetre (« own_delta »), son rythme normal (« base ») et l'estimation de l'explosion
--                   (« blast » = own_delta - base), valeur de perte, bilan net, contexte (PV, ennemis a 40, poussee).
-- Le cout en masse ne suffit pas (Legacy ACU est tres desequilibre, certaines ameliorations n'ont pas de lien
-- lineaire cout/puissance) : chaque amelioration recoit une CLASSE et un coefficient de valeur tactique
-- (table ACU_CLASSES, a calibrer sur les mesures). Les ameliorations de classe inconnue sont listees (`unknown`).
local ACU_REPORT_S = 60
local ACU_DEATH_WINDOW = 12
local ACU_BASE_MASS = 4000       -- masse de base d'un ACU (hors ameliorations) : valeur initiale, a calibrer
local ACU_VICTORY_MULT = 3       -- majoration de la valeur de perte si la victoire depend de l'ACU (Victory = demoralization)
-- { motif Lua sur le nom d'amelioration (insensible a la casse), classe, coefficient de valeur tactique par masse }
local ACU_CLASSES = {
    -- ordre : le premier motif qui colle gagne ('nuke' avant 'missile' : TacticalNukeMissile est strategique)
    { 'nuke', 'strategique', 1.0 },
    { 'cannon', 'dps', 1.2 }, { 'rateoffire', 'dps', 1.2 }, { 'cooling', 'dps', 1.2 },
    { 'laser', 'dps', 1.2 }, { 'blast', 'dps', 1.2 }, { 'overcharge', 'dps', 1.0 }, { 'missile', 'dps', 1.0 },
    -- Legacy ACU : armes (Left/Right comptent chacune), bonus de degats/portee/rayon, torpilles, AA, orbital, stun
    { 'plasma', 'dps', 1.2 }, { 'minigun', 'dps', 1.2 }, { 'ripper', 'dps', 1.2 }, { 'megacanon', 'dps', 1.2 },
    { 'powerup', 'dps', 1.0 }, { 'highrange', 'dps', 1.0 }, { 'ordnance', 'dps', 1.0 }, { 'orbital', 'dps', 1.0 },
    { 'torpedo', 'dps', 1.0 }, { 'stunfield', 'dps', 1.0 }, { 'antiair', 'dps', 1.0 },
    { 'shield', 'survie', 1.0 }, { 'stabli', 'survie', 1.0 }, { 'stabil', 'survie', 1.0 }, { 'repair', 'survie', 1.0 },
    { 'regen', 'survie', 1.0 }, { 'barrier', 'survie', 1.0 },
    { 'armor', 'survie', 1.0 }, { 'health', 'survie', 1.0 }, { 'hunker', 'survie', 1.0 }, { 'integrity', 'survie', 1.0 },
    -- Necro : ressuscite chaque unite une fois (Thibaud, 12/12) ; Recovery : bouton de retour (a etalonner)
    { 'necro', 'soutien', 1.0 }, { 'recovery', 'soutien', 0.5 },
    { 'tele', 'mobilite', 0.6 }, { 'speed', 'mobilite', 0.6 },
    { 'resourceall', 'eco', 0.4 }, { 'engineering', 'build', 0.3 }, { 'pod', 'build', 0.3 },
    { 'snbattery', 'logistique', 0.3 }, { 'snrelay', 'logistique', 0.3 },
    { 'stealth', 'intel', 0.2 }, { 'cloak', 'intel', 0.2 }, { 'sensor', 'intel', 0.2 }, { 'radar', 'intel', 0.2 },
    { 'jammer', 'intel', 0.2 }, { 'intel', 'intel', 0.2 },
}
local ACU_UNKNOWN_COEF = 0.5
local AcuWatch = {}   -- entityId -> { dernier releve du ACU vivant }
local KHist = {}      -- army -> { { s = secondes, k = kmass } ... } (derniers releves)

local function AcuClass(name)
    local low = string.lower(name)
    for _, c in ipairs(ACU_CLASSES) do
        if string.find(low, c[1], 1, true) then return c[2], c[3] end
    end
    return 'inconnue', ACU_UNKNOWN_COEF
end

local function KMassOf(brain)
    local v = 0
    pcall(function() v = brain:GetArmyStat('Enemies_MassValue_Destroyed', 0).Value or 0 end)
    return v
end

--- Releve d'un ACU vivant : ameliorations, cout, valeur tactique, PV, DPS soutenu des armes (hors anti-air, mort,
--- tir manuel, nucleaire) d'apres les blueprints d'armes (les bonus d'ameliorations appliques par buff n'y sont pas).
local function AcuSnapshot(u, army)
    local bp = u:GetBlueprint()
    local id = bp and bp.BlueprintId or 'ACU'
    local enh, cost, tact, unknown = {}, 0, 0, nil
    local classes = {}
    if bp and bp.Enhancements then
        for name, e in pairs(bp.Enhancements) do
            if type(e) == 'table' and e.BuildCostMass and not string.find(name, 'Remove$') then
                local has = false
                pcall(function() has = u:HasEnhancement(name) end)
                if has then
                    local class, coef = AcuClass(name)
                    table.insert(enh, { n = name, m = Round(e.BuildCostMass), c = class })
                    cost = cost + e.BuildCostMass
                    tact = tact + e.BuildCostMass * coef
                    classes[class] = (classes[class] or 0) + Round(e.BuildCostMass * coef)
                    if class == 'inconnue' then unknown = unknown or {}; table.insert(unknown, name) end
                end
            end
        end
    end
    table.sort(enh, function(a, b) return a.n < b.n end)
    local hp, maxhp = u:GetHealth() or 0, u:GetMaxHealth() or 0
    local dps = 0
    pcall(function()
        for w = 1, u:GetWeaponCount() do
            local wb = u:GetWeapon(w):GetBlueprint()
            if wb and (wb.Damage or 0) > 0 and not wb.ManualFire and not wb.NukeWeapon
                and wb.WeaponCategory ~= 'Death' and wb.WeaponCategory ~= 'Anti Air' and wb.Label ~= 'OverCharge'
                and wb.Label ~= 'DeathWeapon' and wb.Label ~= 'DeathImpact' then
                dps = dps + wb.Damage * (wb.MuzzleSalvoSize or 1) * (wb.RateOfFire or 1)
            end
        end
    end)
    local pos = u:GetPosition()
    local victory = ScenarioInfo and ScenarioInfo.Options and ScenarioInfo.Options.Victory
    local value = ACU_BASE_MASS + cost
    local critical = victory == 'demoralization'
    return {
        e = u:GetEntityId(), army = army, bp = id, legacy = string.sub(string.lower(id), 1, 1) == 'g',
        enh = enh, enh_n = table.getn(enh), cost = Round(cost), tact = Round(tact), classes = classes, unknown = unknown,
        hp = Round(hp), maxhp = Round(maxhp), dps = Round(dps), s = Round(math.sqrt(math.max(0, maxhp * dps))),
        value = Round(value), victory = victory, critical = critical,
        value_loss = Round(value * (critical and ACU_VICTORY_MULT or 1)),
        x = Round(pos[1]), z = Round(pos[3]), zone = ZoneOf(pos[1], pos[3]),
    }
end

local function AcuNote(brain)
    return brain and brain.Nickname or '?'
end

--- Mort d'un ACU : `acu_death` tout de suite (contexte, trace), puis `acu_death_end` (bilan de l'explosion) apres ACU_DEATH_WINDOW secondes.
local function AcuDied(e, how)
    local rec = AcuWatch[e]
    if not rec or rec.dead then return end
    rec.dead = true
    local army = rec.army
    local brain = ArmyBrains[army]
    local t0 = GetGameTimeSeconds()
    local ctx = { foes_n = 0, foes_mass = 0 }
    pcall(function()
        local foes = brain:GetUnitsAroundPoint(Memo('mob_or_def', function() return categories.MOBILE + categories.STRUCTURE * categories.DEFENSE end),
            { rec.x, 0, rec.z }, 40, 'Enemy') or {}
        for _, f in ipairs(foes) do
            ctx.foes_n = ctx.foes_n + 1
            local fb = f:GetBlueprint()
            ctx.foes_mass = ctx.foes_mass + ((fb and fb.Economy and fb.Economy.BuildCostMass) or 0)
        end
    end)
    ctx.foes_mass = Round(ctx.foes_mass)
    local hist = KHist[army] or {}
    local own0 = KMassOf(brain)
    local foe0 = 0
    for j, b in ipairs(ArmyBrains) do
        if j ~= army and not ArmyIsCivilian(j) and not IsAlly(army, j) then foe0 = foe0 + KMassOf(b) end
    end
    -- 1) tout de suite : la partie peut s'arreter a cette mort (victoire par decapitation) avant la fin de la fenetre
    Json.Emit('acu_death', {
        army = army, nick = rec.nick, e = e, bp = rec.bp, legacy = rec.legacy, how = how,
        enh = rec.enh, cost = rec.cost, tact = rec.tact, s = rec.s, hp_last = rec.hp, maxhp = rec.maxhp,
        hp_frac = rec.maxhp > 0 and math.floor(rec.hp / rec.maxhp * 100) or nil,
        x = rec.x, z = rec.z, zone = rec.zone, t = Round(t0), age_s = Round(t0 - (rec.born or t0)),
        value = rec.value, value_loss = rec.value_loss, victory = rec.victory, critical = rec.critical,
        foes_n = ctx.foes_n, foes_mass = ctx.foes_mass, push = rec.push, tick = GetGameTick(),
        trace = rec.ring,
    })
    -- 2) apres la fenetre : bilan de l'explosion (`acu_death_end`, rattache a la mort par `e`)
    ForkThread(function()
        WaitSeconds(ACU_DEATH_WINDOW)
        local own1 = KMassOf(brain)
        local foe1 = 0
        for j, b in ipairs(ArmyBrains) do
            if j ~= army and not ArmyIsCivilian(j) and not IsAlly(army, j) then foe1 = foe1 + KMassOf(b) end
        end
        -- rythme normal de destruction de l'armee de l'ACU avant la mort (derniers 60 s de releves)
        local base = 0
        local first = hist[1]
        if first and t0 - first.s > 5 then base = (own0 - first.k) / (t0 - first.s) * ACU_DEATH_WINDOW end
        local own_delta = own1 - own0
        local blast = math.max(0, own_delta - base)
        Json.Emit('acu_death_end', {
            army = army, e = e, window_s = ACU_DEATH_WINDOW, own_delta = Round(own_delta), base = Round(base),
            blast = Round(blast), foe_delta = Round(foe1 - foe0), net = Round(blast - rec.value_loss),
            tick = GetGameTick(),
        })
        AcuWatch[e] = nil
    end)
end

--- Releves periodiques (appele depuis StateThread, STATE_PERIOD) : nouveaux ACU, changements, morts.
local function AcuTick()
    local now = GetGameTimeSeconds()
    local alive = {}
    for i, brain in ipairs(ArmyBrains) do
        if not ArmyIsCivilian(i) then
            local h = KHist[i] or {}
            KHist[i] = h
            table.insert(h, { s = now, k = KMassOf(brain) })
            while table.getn(h) > 13 do table.remove(h, 1) end
            for _, u in ipairs(brain:GetListOfUnits(categories.COMMAND, false) or {}) do
                if not u.Dead and not u:IsDead() and u:GetFractionComplete() >= 1 then
                    local e = u:GetEntityId()
                    alive[e] = true
                    local snap = AcuSnapshot(u, i)
                    local old = AcuWatch[e]
                    snap.nick = AcuNote(brain)
                    snap.born = old and old.born or now
                    snap.ring = old and old.ring   -- trajectoire (AcuCmdTick), issue #162
                    snap.reported = old and old.reported
                    snap.sig = tostring(snap.enh_n) .. ':' .. tostring(snap.cost)
                    local push = brain.WAFL_ACUPushUntil
                    snap.push = push and push > now or false
                    AcuWatch[e] = snap
                    if not old then
                        -- mort immediate si le moteur le permet (sinon relevee par le releve suivant)
                        pcall(function()
                            u:AddUnitCallback(function(unit)
                                local r = AcuWatch[e]
                                if r and unit then
                                    pcall(function()
                                        local p = unit:GetPosition()
                                        r.x, r.z, r.zone = Round(p[1]), Round(p[3]), ZoneOf(p[1], p[3])
                                        r.hp = Round(unit:GetHealth() or r.hp)
                                    end)
                                end
                                AcuDied(e, 'callback')
                            end, 'OnKilled')
                        end)
                    end
                    if not old or old.sig ~= snap.sig or now - (old.reported or 0) >= ACU_REPORT_S then
                        snap.reported = now
                        local out = {}
                        for k, v in pairs(snap) do out[k] = v end
                        out.reported = nil; out.born = nil; out.sig = nil; out.dead = nil; out.ring = nil
                        out.t = Round(now); out.tick = GetGameTick(); out.why = not old and 'nouveau' or (old.sig ~= snap.sig and 'amelioration' or 'periodique')
                        Json.Emit('acu', out)
                    end
                end
            end
        end
    end
    -- ACU disparus sans callback
    for e, rec in pairs(AcuWatch) do
        if not alive[e] and not rec.dead then AcuDied(e, 'releve') end
    end
end

-- Trace des ordres d'ACU : l'ordre en tete de file de chaque ACU d'IA M28, toutes les ACU_CMD_PERIOD s,
-- journalise seulement les changements (`k:'acu_cmd'`). Partie 28243197 (video : ACU a mouvements
-- erratiques) : le log ne dit pas qui change l'ordre ; une alternance rapide de types (Move / Attack /
-- BuildMobile / Guard...) revele plusieurs pilotes. Mesure seule, aucune decision modifiee.
-- Dans un bloc do...end : Lua 5.0 limite le chunk a 200 locales.
local AcuCmdThread
do
local ACU_CMD_PERIOD = 2
local AcuCmd = {}   -- entityId -> { sig, t0, n = changements dans la fenetre, w0 }

local function CmdField(v)
    local t = type(v)
    if t == 'number' then return tostring(Round(v)) end
    if t == 'string' or t == 'boolean' then return tostring(v) end
    if t == 'table' then
        if v[1] and v[3] then return Round(v[1]) .. ',' .. Round(v[3]) end
        if v.x and v.z then return Round(v.x) .. ',' .. Round(v.z) end
        return nil
    end
    if v ~= nil and v.GetEntityId then
        local bp = ''
        pcall(function() bp = v:GetUnitId() or '' end)
        return 'e' .. tostring(v:GetEntityId()) .. bp
    end
    return nil
end

local function AcuCmdTick()
    local now = GetGameTimeSeconds()
    for i, brain in ipairs(ArmyBrains) do
        if not ArmyIsCivilian(i) and brain.M28AI then
            for _, u in ipairs(brain:GetListOfUnits(categories.COMMAND, false) or {}) do
                if u and not u.Dead and u:GetFractionComplete() >= 1 then
                    local q = u:GetCommandQueue() or {}
                    local c = q[1]
                    local parts = {}
                    if c then
                        for k, v in pairs(c) do
                            local f = CmdField(v)
                            if f then table.insert(parts, tostring(k) .. '=' .. f) end
                        end
                        table.sort(parts)
                    end
                    local sig = c and table.concat(parts, ' ') or 'aucun'
                    local e = u:GetEntityId()
                    -- orders attempted by M28 since the last sample (Coop Patch hook AI/M28Orders.lua), then cleared
                    local ord = nil
                    local lg = u.WAFL_OrderLog
                    if lg and table.getn(lg) > 0 then
                        local o = {}
                        for _, x in ipairs(lg) do
                            table.insert(o, x.tag .. (x.n > 1 and ('*' .. x.n) or ''))
                        end
                        ord = table.concat(o, ' | ')
                        u.WAFL_OrderLog = nil
                    end
                    -- trajectoire des 180 dernieres secondes, 1 releve / 2 s (position, PV %, ordre en tete, appelants M28), jointe a `acu_death`
                    local watch = AcuWatch[e]
                    local ring = watch and watch.ring
                    if watch and not ring then ring = {}; watch.ring = ring end
                    local mh = u:GetMaxHealth()
                    if ring then
                        local rp = u:GetPosition()
                        -- amelioration en cours (etat moteur 'Enhancing', vrai meme si la file ne la montre plus) :
                        -- l'ACU qui se deplace pendant une amelioration (parties 28275027, 28278151) ; suffixe ' UPG' dans `cmd` (donc `ordre` de l'audit)
                        local upg = nil
                        pcall(function() upg = u:IsUnitState('Enhancing') end)
                        table.insert(ring, { t = Round(now), hp = mh and mh > 0 and math.floor(u:GetHealth() / mh * 100) or nil,
                            cmd = upg and (sig .. ' UPG') or sig, ord = ord, ttd = u.WAFL_TtdInfo, x = Round(rp[1]), z = Round(rp[3]) })
                        if table.getn(ring) > 90 then table.remove(ring, 1) end
                    end
                    local old = AcuCmd[e]
                    if not old then
                        AcuCmd[e] = { sig = sig, w0 = now, n = 0 }
                    elseif old.sig ~= sig then
                        if now - old.w0 > 30 then old.w0 = now; old.n = 0 end
                        old.n = old.n + 1
                        old.sig = sig
                        local p = u:GetPosition()
                        Json.Emit('acu_cmd', {
                            army = i, nick = AcuNote(brain), cmd = sig, q = table.getn(q), n30 = old.n,
                            x = Round(p[1]), z = Round(p[3]), zone = ZoneOf(p[1], p[3]), ord = ord,
                            push = (brain.WAFL_ACUPushUntil or 0) > now, t = Round(now),
                        })
                    end
                end
            end
        end
    end
end

function AcuCmdThread()
    WaitSeconds(5)
    while true do
        local ok, err = pcall(AcuCmdTick)
        if not ok then Json.Emit('err', { where = 'acu_cmd', msg = tostring(err) }) end
        WaitSeconds(ACU_CMD_PERIOD)
    end
end
end

local LeverTick  -- defini plus bas, avec les leviers

--#DEBUG-BEGIN
--- Sonde memoire (issue « Reduire la memoire du sim », mesure SEULE) : toutes les MEM_PERIOD secondes,
--- tas Lua en Ko (gcinfo(), Lua 5.0 = Ko), effectif de chaque memorisation du mod et nombre
--- d'unites vivantes. Avec WAFL_LLM_Debug on, un ramasse-miettes complet precede la 2e mesure (`ret` = tas
--- retenu, sans les dechets) : coute quelques dizaines de ms, donc pas hors debug.
local MEM_PERIOD = 60
local function Size(t)
    local n = 0
    for _ in pairs(t or {}) do n = n + 1 end
    return n
end
local function SizeNested(t)
    local n = 0
    for _, v in pairs(t or {}) do n = n + Size(v) end
    return n
end
local MemProbe  -- defini apres les memorisations des leviers (LastGift, LastMark, Scout*)

--- Banc de fonctions du sim (WAFL_LLM_Bisect = bench) : apres 2 min de jeu, une fonction REELLE du sim par fenetre de
--- BENCH_WINDOW secondes, appelee BENCH_CALLS fois toutes les 0,5 s (quelques dizaines de fois le rythme normal).
--- Aucun envoi au pont, aucune decision. La fenetre dont la pente de fa-mem.log depasse nettement la base
--- (~15 Mo/min) designe la fonction qui fait croitre la memoire du jeu. `bench` = indice de fenetre dans la sonde `mem`.
--- Resultat du 2e banc (28243384) : Poi, Forces, Blobs, PowerIntel isoles ne montent pas ; TeamIntel +154 Mo/min ;
--- EmitState environ 9 Mo de memoire du moteur par appel, d'ou ~100 Mo/min au rythme normal (1 appel / 5 s).
--- Resultat du 1er banc (appels moteur isoles : GetListOfUnits, GetUnitsAroundPoint, GetPosition, GetBlueprint,
--- GetHealth, EntityCategoryContains, combinaison de categories, LOG) : aucun ne fait monter la memoire (~17 Mo/min).
local BENCH_START = 120
local BenchIndex = 0
local BenchPre = nil   -- etat construit une fois, rejoue par les fenetres encode/emit (v3)
-- Chaque test : { nom, fonction(brain, n, unites) }. Trois jeux selectionnables par WAFL_LLM_Bisect :
-- bench1 = appels moteur isoles (120 s/fenetre), bench2 = fonctions du sim (90 s), bench3 (ou bench) = EmitState decoupe (90 s).
local function Cycle(units, j)
    local k = table.getn(units)
    return units[1 + math.floor(j - math.floor(j / k) * k)]
end
local BENCH_SETS = {
    bench1 = { window = 120, calls = 2500, tests = {
        { 'noop', function(brain, n) for _ = 1, n do pcall(function() return 1 end) end end },
        { 'list', function(brain, n) for _ = 1, n / 50 do brain:GetListOfUnits(categories.MOBILE, false) end end },
        { 'around', function(brain, n)
            local w, h = MapSize()
            local cat = Memo('all_nowall', function() return categories.ALLUNITS - categories.WALL end)
            for _ = 1, n / 125 do brain:GetUnitsAroundPoint(cat, { w / 2, 0, h / 2 }, math.sqrt(w * w + h * h) / 2 + 10, 'Enemy') end end },
        { 'pos', function(brain, n, units)
            for j = 1, n do local u = Cycle(units, j); if u and not u.Dead then u:GetPosition() end end end },
        { 'bp', function(brain, n, units)
            for j = 1, n do local u = Cycle(units, j); if u and not u.Dead then u:GetBlueprint() end end end },
        { 'health', function(brain, n, units)
            for j = 1, n do local u = Cycle(units, j); if u and not u.Dead then u:GetHealth(); u:GetMaxHealth() end end end },
        { 'ecc', function(brain, n, units)
            local cat = categories.LAND
            for j = 1, n do local u = Cycle(units, j); if u and not u.Dead then EntityCategoryContains(cat, u) end end end },
        { 'catalg', function(brain, n)
            for _ = 1, n / 25 do local c = categories.MOBILE * (categories.LAND + categories.AIR) - categories.ENGINEER end end },
        { 'emit', function(brain, n)
            local pad = string.rep('x', 12000)
            for _ = 1, 4 do Json.Emit('bench', { pad = pad }) end end },
    } },
    bench2 = { window = 90, calls = 6, tests = {
        { 'poi', function(brain, n) for _ = 1, n do Poi(1) end end },
        { 'forces', function(brain, n) for _ = 1, n do Forces(1) end end },
        { 'blobs', function(brain, n) for _ = 1, n do Blobs(1, GetGameTick()) end end },
        { 'power', function(brain, n) for _ = 1, n do PowerIntel(1, GetGameTick()) end end },
        { 'intel', function(brain, n) for _ = 1, n do TeamIntel(1, brain, false) end end },
        { 'state', function(brain, n) for _ = 1, n / 3 do EmitState() end end },
        { 'summary', function(brain, n)
            for _ = 1, n do
                for i, b in ipairs(ArmyBrains) do
                    if not ArmyIsCivilian(i) then ArmySummary(i, b); RecentProduction(i, b) end
                end
            end end },
        { 'noop', function(brain, n) for _ = 1, n * 100 do pcall(function() return 1 end) end end },
    } },
    bench3 = { window = 90, calls = 6, tests = {
        { 'encode', function(brain, n) for _ = 1, n do Json.Encode(BenchPre) end end },
        { 'emit', function(brain, n) for _ = 1, n do Json.Emit('state', BenchPre) end end },
        { 'summary', function(brain, n)
            for _ = 1, n do
                for i, b in ipairs(ArmyBrains) do
                    if not ArmyIsCivilian(i) then ArmySummary(i, b); RecentProduction(i, b) end
                end
            end end },
        { 'build', function(brain, n) for _ = 1, n / 3 do BuildState() end end },
        { 'state', function(brain, n) for _ = 1, n / 3 do EmitState() end end },
    } },
}
-- bench4 (28243455 : fenetre `emit` de bench3 = +900 Mo en ~30 s, `encode` seul = plat, donc c'est LOG() d'une ligne d'etat
-- de 7,7 Ko qui coute ~3 Mo/appel, alors que 12 Ko de 'x' (bench1) ne coutait rien) : meme ligne, caracteres changes, pour savoir
-- ce que le LOG du moteur n'aime pas. Fenetres de 60 s alignees sur la sonde, 4 appels/s.
do
local BenchStr = nil
local function BenchLine(variant)
    if BenchStr == nil then
        BenchStr = {}
        local raw = 'WAFLLLM ' .. Json.Encode(BenchPre)
        BenchStr.raw = raw
        BenchStr.pad = string.rep('x', string.len(raw))
        BenchStr.quotes = (string.gsub(raw, '"', "'"))
        BenchStr.braces = (string.gsub(raw, '[{}%[%]]', ' '))
    end
    return BenchStr[variant]
end
BENCH_SETS.bench4 = { window = 60, calls = 2, tests = {
    { 'pad', function(brain, n) local l = BenchLine('pad'); for _ = 1, n do LOG(l) end end },
    { 'uniq', function(brain, n)
        local l = BenchLine('pad')
        for i = 1, n do LOG(i .. ':' .. GetGameTick() .. l) end end },
    { 'quotes', function(brain, n) local l = BenchLine('quotes'); for _ = 1, n do LOG(l) end end },
    { 'braces', function(brain, n) local l = BenchLine('braces'); for _ = 1, n do LOG(l) end end },
    { 'raw', function(brain, n) local l = BenchLine('raw'); for _ = 1, n do LOG(l) end end },
} }
end
-- bench5 (28243492, resultat de bench4) : `pad` (x) +69 Mo/min, `uniq` +79, `quotes` +721, `braces` +704, `raw` non atteint ;
-- ni les guillemets ni les accolades ne sont seuls fautifs. Meme ligne reduite a 2 Ko (4 appels/s), variantes par classe de
-- caracteres + SPEW/WARN a la place de LOG.
do
local Bench5 = nil
local function Bench5Line(v)
    if Bench5 == nil then
        local raw = string.sub('WAFLLLM ' .. Json.Encode(BenchPre), 1, 2000)
        Bench5 = {
            raw = raw,
            prefx = 'WAFLLLM ' .. string.rep('x', 1992),
            alnum = (string.gsub(raw, '[^%w]', 'a')),
            spaces = (string.gsub(raw, '[^%w]', ' ')),
            punct = (string.gsub(raw, '%w', '')),
            digits = (string.gsub(raw, '%D', '')),
            letters = (string.gsub(raw, '[^%a]', '')),
        }
    end
    return Bench5[v]
end
BENCH_SETS.bench5 = { window = 60, calls = 2, tests = {
    { 'prefx', function(brain, n) local l = Bench5Line('prefx'); for _ = 1, n do LOG(l) end end },
    { 'alnum', function(brain, n) local l = Bench5Line('alnum'); for _ = 1, n do LOG(l) end end },
    { 'spaces', function(brain, n) local l = Bench5Line('spaces'); for _ = 1, n do LOG(l) end end },
    { 'punct', function(brain, n) local l = Bench5Line('punct'); for _ = 1, n do LOG(l) end end },
    { 'digits', function(brain, n) local l = Bench5Line('digits'); for _ = 1, n do LOG(l) end end },
    { 'letters', function(brain, n) local l = Bench5Line('letters'); for _ = 1, n do LOG(l) end end },
    { 'spew', function(brain, n) local l = Bench5Line('raw'); for _ = 1, n do SPEW(l) end end },
    { 'warn', function(brain, n) local l = Bench5Line('raw'); for _ = 1, n do WARN(l) end end },
    { 'raw', function(brain, n) local l = Bench5Line('raw'); for _ = 1, n do LOG(l) end end },
} }
end
-- bench6 (28243525, resultat de bench5) : le cout du LOG suit la variete du contenu (chiffres seuls ou 'x' : ~0 ; lettres seules :
-- faible ; ponctuation et melanges : fort). Meme source de 1500 octets (debut de l'etat JSON) encodee dans 8 alphabets,
-- 4 lignes/s ; le brut sert de reference. Cout par octet utile = (pente - base) / (1500 x 240 lignes).
do
local function DigitsFor(base)
    local k, p = 1, base
    while p < 16777216 do k = k + 1; p = p * base end
    return k
end
local function Enc(raw, alphabet)
    local base = string.len(alphabet)
    local k = DigitsFor(base)
    local len = string.len(raw)
    local out, n = {}, 0
    local i = 1
    while i <= len do
        local b1, b2, b3 = string.byte(raw, i), string.byte(raw, i + 1), string.byte(raw, i + 2)
        local v = b1 * 65536 + (b2 or 0) * 256 + (b3 or 0)
        local piece = ''
        for _ = 1, k do
            local q = math.floor(v / base)
            local d = v - q * base
            piece = string.sub(alphabet, d + 1, d + 1) .. piece
            v = q
        end
        n = n + 1
        out[n] = piece
        i = i + 3
    end
    return table.concat(out)
end
local BENCH_ALPHA = {
    hex = '0123456789abcdef', ap = 'abcdefghijklmnop', b26 = 'abcdefghijklmnopqrstuvwxyz',
    b36 = '0123456789abcdefghijklmnopqrstuvwxyz', b52 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz',
    b58 = '123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz',
    b62 = '0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz',
    b64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/',
}
local Bench6Src = nil
local function Bench6Test(name)
    return { name, function(brain, n)
        if Bench6Src == nil then Bench6Src = string.sub(Json.Encode(BenchPre), 1, 1500) end
        local line
        if name == 'json' then line = 'WAFLLLM ' .. Bench6Src
        else line = 'WAFLLLM ' .. Enc(Bench6Src, BENCH_ALPHA[name]) end
        for _ = 1, n do LOG(line) end
    end }
end
BENCH_SETS.bench6 = { window = 60, calls = 2, tests = {
    Bench6Test('ap'), Bench6Test('b26'), Bench6Test('b52'), Bench6Test('b36'), Bench6Test('hex'),
    Bench6Test('b58'), Bench6Test('b62'), Bench6Test('b64'), Bench6Test('json'),
} }
end
BENCH_SETS.bench = BENCH_SETS.bench3
local function BenchThread(set)
    local brain = ArmyBrains[1]
    local tests = set.tests
    while true do
        WaitSeconds(0.5)
        local w = math.floor((GetGameTimeSeconds() - BENCH_START) / set.window) + 1
        BenchIndex = 0
        if w >= 1 and w <= table.getn(tests) then
            BenchIndex = w
            if BenchPre == nil then BenchPre = BuildState() end
            local units = brain:GetListOfUnits(categories.MOBILE, false) or {}
            if table.getn(units) > 0 then
                local ok, err = pcall(tests[w][2], brain, set.calls, units)
                if not ok then Json.Emit('err', { where = 'bench', test = tests[w][1], msg = tostring(err) }) end
            end
        end
    end
end
--#DEBUG-END

local function StateThread()
    WaitSeconds(2)
    SetCadence(ScenarioInfo and ScenarioInfo.Options and ScenarioInfo.Options.WAFL_LLM_StatePeriod)
    local modVersion = import('/mods/WAFL_LLMCommander/lua/Version.lua').VERSION
    LOG('[WAFL] LLM Commander mod ' .. modVersion)
    Json.Emit('sim_hello', { mod = modVersion, proto = PROTOCOL, tick = GetGameTick(), state_period = Cad.secs, trend_secs = Cad.trend })
    --#DEBUG-BEGIN
    -- Bissection de la memoire (mesure) : WAFL_LLM_Bisect = full (tout), state (etat + sonde, sans leviers ni
    -- releves ACU), etapes (comme state, avec le renseignement active par paliers de 4 min) ou probe (sonde seule). Defaut full : comportement inchange.
    local stage = ScenarioInfo and ScenarioInfo.Options and ScenarioInfo.Options.WAFL_LLM_Bisect
    if stage ~= 'state' and stage ~= 'probe' and stage ~= 'etapes' and not BENCH_SETS[stage or ''] then stage = 'full' end
    local benchSet = BENCH_SETS[stage]
    if benchSet then ForkThread(BenchThread, benchSet) end
    --#DEBUG-END
    --#CLASSIC local stage, benchSet = 'full', nil
    local round = 0
    while true do
        round = round + 1
        --#DEBUG-BEGIN
        if round - math.floor(round / (MEM_PERIOD / STATE_PERIOD)) * (MEM_PERIOD / STATE_PERIOD) == 0 then
            local okm, errm = pcall(MemProbe)
            if not okm then Json.Emit('err', { where = 'mem', msg = tostring(errm) }) end
        end
        if stage == 'etapes' then
            -- 0-2 min : etapes 1 a 3 (mesurees saines, 25-30 Mo/min) ; puis un palier de 3 min par etape 4 a 8
            local secs = GetGameTimeSeconds()
            IntelStage = 3
            if secs >= 120 then IntelStage = math.min(8, 4 + math.floor((secs - 120) / 180)) end
        end
        --#DEBUG-END
        local ok, err = true, nil
        if stage ~= 'probe' and not benchSet and math.mod(round - 1, Cad.every) == 0 then ok, err = pcall(EmitState) end
        if not ok then Json.Emit('err', { where = 'state', msg = tostring(err) }) end
        local ok2, err2 = true, nil
        if stage == 'full' then ok2, err2 = pcall(LeverTick) end
        if not ok2 then Json.Emit('err', { where = 'levers', msg = tostring(err2) }) end
        local ok3, err3 = true, nil
        if stage == 'full' then ok3, err3 = pcall(AcuTick) end
        if not ok3 then Json.Emit('err', { where = 'acu', msg = tostring(err3) }) end
        WaitSeconds(STATE_PERIOD)
    end
end

--------------------------------------------------------------------------------
-- Fiches d'unites pour la base de connaissances du pont : une fois par partie, les
-- blueprints d'unites charges (jeu + mods), resumes par paquets de BP_CHUNK.
--------------------------------------------------------------------------------
local BP_CHUNK = 25
local FACTIONS = { UEF = true, Aeon = true, Cybran = true, Seraphim = true, Nomads = true }
local ROLE_CATS = { 'COMMAND', 'SUBCOMMANDER', 'EXPERIMENTAL', 'TECH1', 'TECH2', 'TECH3', 'LAND', 'AIR', 'NAVAL',
    'STRUCTURE', 'ENGINEER', 'FACTORY', 'ANTIAIR', 'ANTINAVY', 'ARTILLERY', 'BOMBER', 'GROUNDATTACK',
    'DIRECTFIRE', 'INDIRECTFIRE', 'SHIELD', 'MASSEXTRACTION', 'ENERGYPRODUCTION', 'RADAR', 'SONAR', 'STEALTH',
    'TRANSPORTATION', 'SCOUT', 'SUBMERSIBLE', 'COUNTERINTELLIGENCE', 'NUKE', 'ANTIMISSILE',
    'TACTICALMISSILEPLATFORM', 'SNIPER', 'DEFENSE', 'STRATEGIC', 'SILO', 'MOBILE' }

local function Text(s)
    if type(s) ~= 'string' or s == '' then return nil end
    local ok, t = pcall(LOC, s)
    if not ok or type(t) ~= 'string' then t = s end
    t = string.gsub(t, '<LOC [^>]*>', '')
    if t == '' then return nil end
    return t
end

local function BpSummary(id, bp)
    local g = bp.General or {}
    if not FACTIONS[g.FactionName or ''] then return nil end
    local hash = bp.CategoriesHash
    if not hash then
        hash = {}
        for _, c in ipairs(bp.Categories or {}) do hash[c] = true end
    end
    if hash.INSIGNIFICANTUNIT or hash.UNSELECTABLE or hash.CIVILIAN or hash.DUMMYUNIT then return nil end
    if not (hash.MOBILE or hash.STRUCTURE) then return nil end
    local roles = {}
    for _, c in ipairs(ROLE_CATS) do if hash[c] then table.insert(roles, c) end end
    local r = 0
    for _, w in ipairs(bp.Weapon or {}) do
        local lbl = string.lower(w.Label or '')
        if string.lower(w.WeaponCategory or '') ~= 'death' and not string.find(lbl, 'death')
            and (w.MaxRadius or 0) > r and (w.MaxRadius or 0) < 2000 then
            r = w.MaxRadius
        end
    end
    local v = (bp.Air and bp.Air.MaxAirspeed) or (bp.Physics and bp.Physics.MaxSpeed) or 0
    if hash.STRUCTURE then v = 0 end
    local e = bp.Economy or {}
    return { id = id, name = Text(g.UnitName), desc = Text(bp.Description), f = g.FactionName,
        roles = table.concat(roles, ' '), m = Round(e.BuildCostMass or 0), e = Round(e.BuildCostEnergy or 0),
        hp = Round((bp.Defense and bp.Defense.MaxHealth) or 0), r = Round(r), v = Round(v or 0) }
end

function EmitBlueprints()
    local seen, chunk, n = {}, {}, 0
    local ids = {}
    for key, bp in pairs(__blueprints or {}) do
        if type(bp) == 'table' and type(bp.BlueprintId) == 'string' and not seen[bp.BlueprintId] then
            seen[bp.BlueprintId] = true
            table.insert(ids, bp.BlueprintId)
        end
    end
    table.sort(ids)
    for _, id in ipairs(ids) do
        local ok, u = pcall(BpSummary, id, __blueprints[id])
        if ok and u then
            table.insert(chunk, u)
            n = n + 1
            if table.getn(chunk) >= BP_CHUNK then
                Json.Emit('bp', { u = chunk })
                chunk = {}
            end
        end
    end
    if table.getn(chunk) > 0 then Json.Emit('bp', { u = chunk }) end
    Json.Emit('bp_done', { n = n })
end

function Start()
    ForkThread(function()
        WaitSeconds(1)
        local ok, err = pcall(EmitBlueprints)
        if not ok then Json.Emit('err', { where = 'blueprints', msg = tostring(err) }) end
    end)
    ForkThread(StateThread)
    ForkThread(AcuCmdThread)
end

--- Retrouve une armee d'IA vivante par index ou par pseudo.
local function FindAIBrain(ref)
    for i, brain in ipairs(ArmyBrains) do
        if (i == ref or brain.Nickname == ref) and brain.BrainType ~= 'Human'
            and not ArmyIsCivilian(i) and not brain:IsDefeated() then
            return brain
        end
    end
    return nil
end

local Actions = {}

-- L'IA parle dans le chat. Affiche chez chaque joueur concerne via Sync.AIChat.
Actions.say = function(a)
    local brain = FindAIBrain(a.army)
    if not brain then return 'armee inconnue' end
    if type(a.text) ~= 'string' or a.text == '' then return 'texte vide' end
    local text = a.text
    if string.len(text) > MAX_TEXT then text = string.sub(text, 1, MAX_TEXT) end
    local group = 'allies'
    if a.group == 'all' then group = 'all' end
    -- equipe 100 % IA : personne a qui parler, sauf en mode debug (chat « tous »)
    local i = brain:GetArmyIndex()
    if not TeamHasHuman(i) then
        if not DebugChat() then return nil end
        group = 'all'
    end
    import('/lua/SimSyncUtils.lua').SyncAIChat({ group = group, text = text, sender = brain.Nickname })
    return nil
end

-- Marqueurs des cibles virtuelles (issues #114, #147) : le pont envoie la liste COMPLETE a afficher pour une
-- armee (liste vide = tout retirer). Le sim ne pose plus de ping (SimPing : 1 ping/s/armee, 15 marqueurs/armee,
-- le surplus est jete en silence) : il publie la liste dans Sync.WAFL_POIMarks et l'UI de chaque client la dessine
-- (lua/ui/POIMarks.lua) pour les allies de l'armee et les observateurs.
WAFL_LLMVMarks = { MAX = 8, own = {} }
Actions.vmarks = function(a)
    if not FindAIBrain(a.army) then return 'armee inconnue' end
    local want = {}
    for n, it in ipairs(type(a.items) == 'table' and a.items or {}) do
        if n > WAFL_LLMVMarks.MAX then break end
        local x, z = tonumber(it.x), tonumber(it.z)
        if x and z and type(it.text) == 'string' then table.insert(want, { x = x, y = GetSurfaceHeight(x, z), z = z, text = string.sub(it.text, 1, 40) }) end
    end
    if type(a.items) ~= 'table' then LOG('[WAFL LLM] marqueurs POI : armee ' .. tostring(a.army) .. ' champ items de type ' .. type(a.items)) end
    local old = WAFL_LLMVMarks.own[a.army] or {}
    WAFL_LLMVMarks.own[a.army] = want
    Sync.WAFL_POIMarks = Sync.WAFL_POIMarks or {}
    table.insert(Sync.WAFL_POIMarks, { army = a.army, items = want })
    LOG('[WAFL LLM] marqueurs POI : armee ' .. tostring(a.army) .. ' ' .. table.getn(old) .. ' -> ' .. table.getn(want)
        .. ' a ' .. string.format('%.0f', GetGameTimeSeconds()) .. ' s')
    return nil
end

-- Suivi des ACU etiquetes pour l'UI : GetUnitById ne rend l'ACU que s'il est « connu » du client (rien tant
-- que le brouillard le cache, 28265575 et 28266701). Le sim sait, pour chaque joueur humain, si l'ACU est vu
-- MAINTENANT (blip:IsSeenNow / IsOnOmni), ou allie de l'IA : il n'envoie la position qu'a ce moment-la, avec l'armee destinataire ; chaque
-- client ne lit que l'entree de son armee. Rien n'est envoye pour un ACU non vu : pas de fuite de renseignement.
-- Etat par (ACU, joueur) : « vu » / « non vu » ; message a chaque changement d'etat et, tant que vu, quand
-- l'ACU a bouge de plus de 2 unites. La boucle echantillonne l'etat a 1 s (le sim n'a pas d'evenement de vision).
-- (pas de local : le chunk du fichier est a la limite des 200 locales de Lua 5.0)
TagPos = { units = {}, running = false }   -- global du module
function TagPos.Thread()
    while true do
        WaitSeconds(1)
        for id, rec in pairs(TagPos.units) do
            local unit = rec.unit
            if not unit or IsDestroyed(unit) or unit.Dead then
                TagPos.units[id] = nil
            else
                local pos = unit:GetPosition()
                for i, brain in ipairs(ArmyBrains) do
                    if brain.BrainType == 'Human' and pos then
                        -- allie de l'IA : il la voit toujours ; sinon il faut une vue directe ou omni (pas le radar : position floue)
                        local seen = (i == rec.army) or IsAlly(i, rec.army)
                        if not seen then
                            local blip = unit:GetBlip(i)
                            seen = blip and (blip:IsSeenNow(i) or blip:IsOnOmni(i)) and true or false
                        end
                        local st = rec.view[i]
                        if seen then
                            if st then st.miss = 0 end
                            local moved = (not st) or (not st.seen)
                                or math.abs(pos[1] - st.x) + math.abs(pos[3] - st.z) > 2
                            if moved then
                                rec.view[i] = { seen = true, x = pos[1], z = pos[3] }
                                Sync.WAFL_ModelPos = Sync.WAFL_ModelPos or {}
                                table.insert(Sync.WAFL_ModelPos, { id = id, a = i, seen = true, x = pos[1], y = pos[2], z = pos[3] })
                            end
                        elseif st and st.seen then
                            -- hysteresis : un ACU a la limite de la vue clignote ; il faut 3 releves de suite sans le voir
                            -- (compteur, pas un delai) pour le declarer perdu
                            st.miss = (st.miss or 0) + 1
                            if st.miss >= 3 then
                                rec.view[i] = { seen = false, x = st.x, z = st.z }
                                Sync.WAFL_ModelPos = Sync.WAFL_ModelPos or {}
                                table.insert(Sync.WAFL_ModelPos, { id = id, a = i, seen = false })
                            end
                        end
                    end
                end
            end
        end
    end
end

function TagPos.Track(acu, army)
    TagPos.units[acu.EntityId] = { unit = acu, army = army, view = {} }
    if not TagPos.running then
        TagPos.running = true
        ForkThread(TagPos.Thread)
    end
end

-- Annonce du modele qui pilote une IA : chat « tous » visible de chaque joueur (0.3).
-- Les noms d'IA ne sont jamais modifies ; l'etiquette sur l'ACU est une etape a part.
Actions.announce = function(a)
    local brain = FindAIBrain(a.army)
    if not brain then return 'armee inconnue' end
    if type(a.label) ~= 'string' or a.label == '' then return 'modele vide' end
    local text = type(a.text) == 'string' and a.text or a.label
    if string.len(text) > MAX_TEXT then text = string.sub(text, 1, MAX_TEXT) end
    import('/lua/SimSyncUtils.lua').SyncAIChat({ group = 'all', text = text, sender = brain.Nickname })
    -- etiquette flottante sur l'ACU (dessinee par l'UI de chaque client, lue dans Sync.WAFL_ModelTags) ;
    -- l'ACU peut ne pas exister encore a l'annonce : on le cherche pendant 30 s
    local army, label, icon = a.army, a.label, a.icon
    ForkThread(function()
        for _ = 1, 60 do
            local acus = brain:GetListOfUnits(categories.COMMAND, false)
            local acu = acus and acus[1]
            if acu and acu.EntityId then
                Sync.WAFL_ModelTags = Sync.WAFL_ModelTags or {}
                local pos = acu:GetPosition()
                table.insert(Sync.WAFL_ModelTags, { army = army, id = acu.EntityId, label = label, icon = icon,
                    x = pos and pos[1], y = pos and pos[2], z = pos and pos[3] })
                LOG('[WAFL LLM] etiquette ACU : armee ' .. tostring(army) .. ' ACU ' .. tostring(acu.EntityId))
                TagPos.Track(acu, army)
                return
            end
            WaitSeconds(0.5)
        end
        LOG('[WAFL LLM] etiquette ACU : pas d\'ACU trouve pour l\'armee ' .. tostring(army))
    end)
    return nil
end

-- Mesure du temps aller-retour : le pont compare le tick de reception au sien.
Actions.ping = function(a)
    Json.Emit('pong', { tick = GetGameTick(), id = a.id })
    -- reponse visible meme si l'equipe de l'IA n'a aucun humain (observateur, hote sans armee) :
    -- le joueur a demande le ping, le chat « tous » est le seul canal qui l'atteint
    local brain = FindAIBrain(a.army)
    if brain then
        import('/lua/SimSyncUtils.lua').SyncAIChat({ group = 'all', text = 'pong', sender = brain.Nickname })
    end
    return nil
end

-- Demande un resume d'etat immediat.
Actions.state = function(a)
    EmitState(true)
    return nil
end


--------------------------------------------------------------------------------
-- Leviers (etape 3) : l'IA agit sur elle-meme, via ce que DarkLegacyAI sait deja
-- faire pour obeir a ses allies humains. Chaque action arrive par SimCallback :
-- identique chez tous les joueurs et dans le replay.
--------------------------------------------------------------------------------
local DLAI = '/mods/DarkLegacyAI/lua/AI/'
-- Ordres de combat : reserve de ORDER_BURST ordres, un ordre rendu toutes les ORDER_REFILL s.
-- Plusieurs ordres d'affilee restent possibles (ordres multiples, correction d'une erreur),
-- mais pas un flot continu.
local ORDER_BURST = 3
local ORDER_REFILL = 20
local ORDER_HOLD = 40         -- s de garde sur place apres defendre/tenir (DLAI : 150 s par defaut, via le Coop Patch)
local GIVE_COOLDOWN = 45      -- s entre deux dons d'une IA au meme joueur (par ressource)
local MAX_MINUTES = 10        -- duree max d'une orientation de production ou d'une posture

local HoldUntil = {}          -- army -> secondes de jeu jusqu'auxquelles son groupe d'attaque est en garde
local Orders = {}             -- army -> { n = ordres disponibles, t = secondes de jeu du dernier calcul }

--- Ordres disponibles maintenant (reserve rechargee) et secondes avant le prochain.
local function OrderTokens(i)
    local now = GetGameTimeSeconds()
    local o = Orders[i]
    if not o then o = { n = ORDER_BURST, t = now }; Orders[i] = o end
    local gained = math.floor((now - o.t) / ORDER_REFILL)
    if gained > 0 then
        o.n = math.min(ORDER_BURST, o.n + gained)
        o.t = o.n >= ORDER_BURST and now or o.t + gained * ORDER_REFILL
    end
    if o.n >= ORDER_BURST then o.t = now end
    return o.n, o.n > 0 and 0 or math.ceil(ORDER_REFILL - (now - o.t))
end
local LastGift = {}           -- 'ia:joueur:res' -> secondes de jeu
local Focus = {}              -- army -> { orig = {flag -> valeur}, untilTick, name }
local Posture = {}            -- army -> { phase, untilTick }
local AcuPush = {}            -- army -> { untilTick } : l'ACU a le droit d'avancer
local Eco = {}                -- army -> { untilTick } : priorite economie

local FOCUS_FLAGS = {
    land = 'M28PersLand', air = 'M28PersAir', navy = 'M28PersNavy',
    tech = 'M28PersHighTech', rush = 'M28PesLowTech', defence = 'M28PersDef',
}
local ALL_FLAGS = { 'M28PersLand', 'M28PersAir', 'M28PersNavy', 'M28PersHighTech', 'M28PesLowTech', 'M28PersDef' }

local function TryImport(path)
    local ok, m = pcall(import, path)
    if ok then return m end
    return nil
end

local function Lever(a, ok, why, quiet)
    Json.Emit('lever', { army = a.army, type = a.type, arg = a.kind or a.focus or a.phase or a.res or a.mode,
        target = a.zone or a.to or (a.base and ('b' .. a.base)), group = a.group, ok = ok and true or false, why = why or '',
        quiet = quiet or nil, tick = GetGameTick() })
    if ok then return nil end
    return why
end

local function ZoneCenter(zn)
    local w, h = MapSize()
    for r = 1, 3 do
        for c = 1, 3 do
            if ZONE_NAMES[r][c] == zn then
                return (c - 0.5) * w / 3, (r - 0.5) * h / 3
            end
        end
    end
    return nil, nil
end

local function ArmyIndexOf(brain)
    for i, b in ipairs(ArmyBrains) do
        if b == brain then return i end
    end
    return nil
end

--------------------------------------------------------------------------------
-- Signaux et marqueurs sur la carte, au nom de l'IA : visibles par ses allies
-- seulement, comme les signaux d'un joueur. Les humains voient ou l'IA agit et de
-- quelle zone elle parle sans lire le chat.
--------------------------------------------------------------------------------
local PING_GAP = 4            -- s mini entre deux signaux d'une meme IA (M28 se plaint des rafales)
local MARK_SECONDS = 30       -- duree d'un marqueur texte
local MARK_MAX = 40           -- caracteres d'un marqueur
local LastPing = {}           -- army -> secondes de jeu du dernier signal
local LastMark = {}           -- 'army:zone' -> secondes de jeu

-- Donnees d'un marqueur texte, comme M28Chat.SendMessagePing (DLAI v29).
local MARKER = { Type = 'Marker', Lifetime = 5, Ring = '/game/marker/ring_yellow02-blur.dds',
    ArrowColor = 'yellow', Sound = 'UI_Main_IG_Click', Marker = true, Color = 'fffafa00' }

local function SpawnPing(i, kind, x, z, name, seconds)
    local pos = { x, GetSurfaceHeight(x, z), z }
    local now = GetGameTimeSeconds()
    if kind ~= 'marker' then
        -- signal Alerte / Deplacement / Attaque : fonction d'IA standard de FAF
        if now - (LastPing[i] or -1000) < PING_GAP then return false end
        local Sorian = TryImport('/lua/AI/sorianutilities.lua')
        if not Sorian or not Sorian.AISendPing then return false end
        local ok = pcall(Sorian.AISendPing, pos, kind, i)
        if ok then LastPing[i] = now end
        return ok
    end
    local SimPing = TryImport('/lua/SimPing.lua')
    if not SimPing or not SimPing.SpawnPing then return false end
    -- jamais « engi » ni « smd » dans un marqueur : M28 les lit comme des demandes
    local text = string.gsub(name or '', '[Ee][Nn][Gg][Ii]', 'ing')
    text = string.gsub(text, '[Ss][Mm][Dd]', 'anti-nuke')
    local data = { Owner = i - 1, Location = pos, Name = string.sub(text, 1, MARK_MAX) }
    for k, v in pairs(MARKER) do data[k] = v end
    if not pcall(SimPing.SpawnPing, data) then return false end
    if SimPing.GetPingID and SimPing.UpdateMarker then
        local okId, id = pcall(SimPing.GetPingID, data.Owner)
        if okId and id then
            ForkThread(function()
                WaitSeconds(seconds or MARK_SECONDS)
                pcall(SimPing.UpdateMarker, { Action = 'delete', Owner = data.Owner, ID = id - 1 })
            end)
        end
    end
    return true
end

--- Retire un marqueur pose par MarkQuiet.
function DeleteMark(i, id)
    local SimPing = TryImport('/lua/SimPing.lua')
    if SimPing and SimPing.UpdateMarker and id then
        pcall(SimPing.UpdateMarker, { Action = 'delete', Owner = i - 1, ID = id })
    end
end

--- Marqueur texte durable et silencieux (sans son ni anneau) ; rend son numero, ou nil.
function MarkQuiet(i, x, z, name)
    local SimPing = TryImport('/lua/SimPing.lua')
    if not SimPing or not SimPing.SpawnPing or not SimPing.GetPingID then return nil end
    local data = { Owner = i - 1, Location = { x, GetSurfaceHeight(x, z), z },
        Name = string.sub(name or '', 1, MARK_MAX), Type = 'Marker', Lifetime = 5, Marker = true,
        Ring = MARKER.Ring, ArrowColor = 'red', Color = 'ffff4040' }
    if not pcall(SimPing.SpawnPing, data) then
        -- version du jeu qui exige un son : marqueur standard
        for k, v in pairs(MARKER) do if data[k] == nil then data[k] = v end end
        if not pcall(SimPing.SpawnPing, data) then return nil end
    end
    local ok, id = pcall(SimPing.GetPingID, data.Owner)
    return ok and id and id - 1 or nil
end

--- Blob de numero `id` au dernier releve : celui de l'armee `i`, sinon d'un allie (l'etat montre
--- les blobs de l'equipe, releves par une seule IA).
function FindBlob(i, id)
    local function look(j)
        for _, b in ipairs(BlobTrack[j] or {}) do
            if b.id == id then return b end
        end
    end
    local b = look(i)
    if b then return b end
    for j, br in ipairs(ArmyBrains) do
        if j ~= i and IsAlly(i, j) then
            b = look(j)
            if b then return b end
        end
    end
end

local function ZonePoint(i, zn)
    local c = Centroid[i] and Centroid[i][zn]
    if c then return c[1], c[2] end
    return ZoneCenter(zn)
end

--- Unites mobiles ennemies vues depuis moins de `recent` ticks a moins de `r` de (x, z),
--- pour l'equipe de l'IA `i` ; kind = 'air' pour ne compter que l'air (nil = toutes).
local function EnemiesNear(i, x, z, r, recent, kind)
    local now = GetGameTick()
    local n = 0
    for _, f in pairs(Known[i] or {}) do
        if f.kind and f.kind ~= 'struct' and f.pos and now - f.seen <= recent and (not kind or f.kind == kind) then
            local dx, dz = f.pos[1] - x, f.pos[3] - z
            if dx * dx + dz * dz <= r * r then n = n + 1 end
        end
    end
    return n
end

-- Force libre pour un ordre (strike/hold/defend) : meme definition que DLAIAttack.LaunchFist
-- (unites terrestres de combat terminees, hors ACU, sans ennemi vu a moins de 90) ; DLAI refuse
-- sous 6 unites (4 pour defendre). Mis en cache 5 s par IA : le releve de l'etat est frequent.
local FREE_FORCE_RADIUS = 90
local FreeForceCache = {}
local function FreeForce(i)
    local now = GetGameTick()
    local c = FreeForceCache[i]
    if c and now - c.tick < 50 then return c.n end
    local brain = ArmyBrains[i]
    local n = 0
    if brain then
        pcall(function()
            local M = import(DLAI .. 'M28UnitInfo.lua')
            local cat = Memo('landcombat_m28', function()
                local c = (M and M.refCategoryLandCombat) or (categories.LAND * categories.MOBILE * (categories.DIRECTFIRE + categories.INDIRECTFIRE))
                c = c + categories.EXPERIMENTAL * categories.LAND * categories.MOBILE
                return c - categories.COMMAND - categories.ENGINEER
            end)
            local seen = {}
            for _, u in ipairs(brain:GetListOfUnits(cat, false) or {}) do
                if u and not u.Dead and u:GetFractionComplete() >= 1 and not seen[u] then
                    seen[u] = true
                    local pos = u:GetPosition()
                    if EnemiesNear(i, pos[1], pos[3], FREE_FORCE_RADIUS, RECENT) == 0 then n = n + 1 end
                end
            end
        end)
    end
    FreeForceCache[i] = { tick = now, n = n }
    return n
end

-- Poussee geographique d'une frappe : barycentre des unites terrestres de combat terminees de l'IA
-- (hors ACU et ingenieurs), et progression vers la cible depuis l'ordre. Le pont s'en sert pour juger
-- si une frappe avance avant d'y envoyer un renfort. Mis en cache 5 s par IA.
local ForceCentroidCache = {}
local function ForceCentroid(i)
    local now = GetGameTick()
    local c = ForceCentroidCache[i]
    if c and now - c.tick < 50 then return c.x, c.z end
    local brain = ArmyBrains[i]
    local sx, sz, n = 0, 0, 0
    if brain then
        pcall(function()
            local cat = Memo('landcombat', function()
                local c = categories.LAND * categories.MOBILE * (categories.DIRECTFIRE + categories.INDIRECTFIRE)
                c = c + categories.EXPERIMENTAL * categories.LAND * categories.MOBILE
                return c - categories.COMMAND - categories.ENGINEER
            end)
            for _, u in ipairs(brain:GetListOfUnits(cat, false) or {}) do
                if u and not u.Dead and u:GetFractionComplete() >= 1 then
                    local p = u:GetPosition()
                    sx, sz, n = sx + p[1], sz + p[3], n + 1
                end
            end
        end)
    end
    local x, z
    if n > 0 then x, z = sx / n, sz / n end
    ForceCentroidCache[i] = { tick = now, x = x, z = z }
    return x, z
end

local StrikeProg = {}  -- army -> { x, z (cible), d0 (distance du barycentre au depart) }
local function StrikePush(i)
    local sp = StrikeProg[i]
    if not sp then return nil end
    local x, z = ForceCentroid(i)
    if not x then return nil end
    local d = math.sqrt((x - sp.x) * (x - sp.x) + (z - sp.z) * (z - sp.z))
    if sp.d0 < 60 then return 100 end  -- deja sur place au depart
    return math.max(-100, math.min(100, math.floor(100 * (sp.d0 - d) / sp.d0 + 0.5)))
end

local ORDER_ENEMY_RADIUS = 100  -- defendre/tenir exige au moins un ennemi mobile vu a moins de 100 de la cible
local AIR_THREAT_RADIUS = 150   -- orientation air : ennemis aeriens vus pres d'une base de l'equipe...
local AIR_LOST_MIN = 4          -- ...ou au moins 4 avions de l'equipe perdus en 5 min (letalite averee)
local AIR_THREAT_MIN = 6        -- ...au nombre de 6 au moins

-- Garde-fou offensif (game_28237596, t=6657 : RUSH avec 16 unites terre contre 53-117 reelles).
-- Refuse RUSH et frapper si nos forces mobiles sont sous la moitie des ennemis estimes. Le renseignement
-- est partiel (terre ~20 % vu) : les ennemis comptes sont un minimum, on les majore de INTEL_MARGIN.
local RUSH_MIN_RATIO = 0.5  -- nos forces / ennemis estimes en dessous : offensive refusee
local INTEL_MARGIN = 2.0    -- majoration de repli quand la part vue n'est pas encore mesuree

--- Forces mobiles ennemies estimees : vu par categorie / part vue de cette categorie (plancher
--- SHARE_FLOOR). Categorie sans part mesuree : vu x INTEL_MARGIN. Renvoie estime, vu, details.
local function EstimateEnemies(i)
    local now = GetGameTick()
    local seen = { land = 0, air = 0, naval = 0, exp = 0 }
    for _, f in pairs(Known[i] or {}) do
        if seen[f.kind] and f.seen and now - f.seen <= RECENT then seen[f.kind] = seen[f.kind] + 1 end
    end
    local vs = VisShare[i] or {}
    local est, tot, parts = 0, 0, {}
    for k, n in pairs(seen) do
        tot = tot + n
        local share = vs[k]
        local e
        if k == 'exp' then e = n  -- peu nombreux, voyants : comptes tels quels
        elseif share then e = n / math.max(share, SHARE_FLOOR)
        else e = n * INTEL_MARGIN end
        est = est + e
        if n > 0 then parts[k] = { seen = n, share = share, est = math.floor(e + 0.5) } end
    end
    return est, tot, parts
end
local function OffenseGuard(i, brain)
    local est, seen = EstimateEnemies(i)
    if seen == 0 then return true end
    local cat = Memo('combat_nosacu', function()
        return categories.MOBILE * (categories.LAND + categories.NAVAL + categories.AIR)
            - categories.ENGINEER - categories.COMMAND - Cat('SUBCOMMANDER')
    end)
    local ok, units = pcall(brain.GetListOfUnits, brain, cat, false)
    local own = ok and units and table.getn(units) or 0
    if own < est * RUSH_MIN_RATIO then
        return false, 'forces trop faibles : ' .. own .. ' unités contre ' .. seen .. ' ennemis vus (≈ ' .. math.floor(est)
            .. ' estimés d\'après la part de renseignement, sous la moitié : pas d\'offensive'
    end
    return true
end

-- Frapper / tenir / defendre une zone (ou la base d'un allie) : DLAIAttack.PingOrder,
-- la fonction qui execute les signaux Attaque / Deplacement / Alerte des joueurs.
Actions.order = function(a)
    local brain = FindAIBrain(a.army)
    if not brain then return Lever(a, false, 'armee inconnue') end
    local kind = a.kind
    if kind ~= 'strike' and kind ~= 'hold' and kind ~= 'defend' then return Lever(a, false, 'ordre inconnu') end
    local i = ArmyIndexOf(brain)
    local n, wait = OrderTokens(i)
    if n <= 0 then
        return Lever(a, false, 'plus d\'ordre disponible avant ' .. wait .. ' s')
    end
    local x, z
    local base = tonumber(a.base)
    local blobId = tonumber(a.blob)
    if blobId then
        -- frapper un groupe ennemi vu : le blob (numero de l'etat) du releve le plus recent de l'equipe
        if kind ~= 'strike' then return Lever(a, false, 'seul frapper vise un blob') end
        local b = FindBlob(i, blobId)
        if not b then return Lever(a, false, 'blob ' .. blobId .. ' introuvable (disparu ou plus vu)') end
        x, z = b.x, b.z
    elseif base and ArmyBrains[base] and (base == i or IsAlly(i, base)) then
        x, z = StartPos(ArmyBrains[base])
    elseif type(a.zone) == 'string' then
        local c = kind == 'strike' and Centroid[i] and Centroid[i][a.zone]
        if c then x, z = c[1], c[2]
        elseif kind == 'strike' and a.seen == '1' then
            -- frappe decidee seule par l'IA : pas d'attaque sur une zone ou rien n'est vu
            return Lever(a, false, 'aucun ennemi mobile vu dans la zone ' .. a.zone .. ' : cite un blob ou une zone avec des ennemis')
        else x, z = ZoneCenter(a.zone) end
    end
    if not x then return Lever(a, false, 'cible inconnue') end
    -- game_28232936 : 2 ordres defendre sur une zone sans aucun ennemi (ACU « critique » sans menace)
    -- ont immobilise le groupe 40 s pour rien. Defendre/tenir suppose un ennemi vu a proximite.
    if kind ~= 'strike' and EnemiesNear(i, x, z, ORDER_ENEMY_RADIUS, RECENT) == 0 then
        return Lever(a, false, 'aucun ennemi vu près de la cible : ton pilote DLAI défend seul')
    end
    if kind == 'strike' then
        local okg, why = OffenseGuard(i, brain)
        if not okg then return Lever(a, false, why) end
    end
    local Attack = TryImport(DLAI .. 'DLAIAttack.lua')
    if not Attack or not Attack.PingOrder then return Lever(a, false, 'DarkLegacyAI absent') end
    local pos = { x, GetSurfaceHeight(x, z), z }
    local ok, sent = pcall(Attack.PingOrder, brain, pos, kind, ORDER_HOLD)
    if not ok then return Lever(a, false, tostring(sent)) end
    if not sent then return Lever(a, false, 'aucune force disponible') end
    Orders[i].n = Orders[i].n - 1
    if kind == 'strike' then
        local cx, cz = ForceCentroid(i)
        if cx then
            StrikeProg[i] = { x = x, z = z, d0 = math.sqrt((cx - x) * (cx - x) + (cz - z) * (cz - z)) }
        end
    end
    -- defendre / tenir : le groupe d'attaque reste ORDER_HOLD s sur place une fois arrive
    -- (4e argument de PingOrder, fourni par le Coop Patch ; sans lui DLAI garde 150 s)
    if kind ~= 'strike' then HoldUntil[i] = GetGameTimeSeconds() + ORDER_HOLD end
    local signal = { strike = 'attack', hold = 'move', defend = 'alert' }
    SpawnPing(i, signal[kind], x, z)
    return Lever(a, true)
end

-- Eclaireur : envoie une unite d'eclairage (categorie SCOUT) de l'IA vers le centre d'une zone, pour
-- percer le brouillard (game_28237069 : renseignement terre 18 %, « ia fouille cote NE » sans effet).
-- Ne passe pas par DLAI/M28 : un simple IssueMove sur l'unite. M28 peut la reprendre ensuite pour son
-- propre usage ; l'ordre est ponctuel. Air d'abord (franchit tout), sinon terre/mer.
local SCOUT_ZONE_GAP = 90     -- s avant de renvoyer un eclaireur vers la meme zone
local SCOUT_GAP = 8           -- s entre deux ordres d'eclaireur d'une meme IA
local ScoutBusy = {}          -- EntityId -> secondes de jeu jusqu'auxquelles l'eclaireur est en route
local ScoutZone = {}          -- 'ia:zone' -> secondes de jeu du dernier envoi
local ScoutLast = {}          -- army -> secondes de jeu du dernier ordre

--- Eclaireurs libres de l'armee `i` (vivants, pas deja envoyes quelque part), air en premier.
local function FreeScouts(i)
    local brain = ArmyBrains[i]
    local now = GetGameTimeSeconds()
    local air, other = {}, {}
    if not brain then return air, other end
    local ok, units = pcall(function() return brain:GetListOfUnits(Memo('scout_mobile', function() return categories.SCOUT * categories.MOBILE end), false) end)
    if not ok or not units then return air, other end
    for _, u in ipairs(units) do
        if u and not u.Dead and u:GetFractionComplete() >= 1 and (ScoutBusy[u:GetEntityId()] or 0) <= now then
            if EntityCategoryContains(categories.AIR, u) then table.insert(air, u) else table.insert(other, u) end
        end
    end
    return air, other
end

Actions.scout = function(a)
    local brain = FindAIBrain(a.army)
    if not brain then return Lever(a, false, 'armee inconnue') end
    local i = ArmyIndexOf(brain)
    if type(a.zone) ~= 'string' then return Lever(a, false, 'zone manquante') end
    local x, z = ZoneCenter(a.zone)
    if not x then return Lever(a, false, 'zone inconnue') end
    local now = GetGameTimeSeconds()
    if now - (ScoutLast[i] or -1000) < SCOUT_GAP then
        return Lever(a, false, 'délai : un éclaireur toutes les ' .. SCOUT_GAP .. ' s')
    end
    local zkey = i .. ':' .. a.zone
    if now - (ScoutZone[zkey] or -1000) < SCOUT_ZONE_GAP then
        return Lever(a, false, 'un éclaireur est déjà parti vers ' .. a.zone .. ' il y a moins de ' .. SCOUT_ZONE_GAP .. ' s')
    end
    local air, other = FreeScouts(i)
    local pool = table.getn(air) > 0 and air or other
    if table.getn(pool) == 0 then return Lever(a, false, 'aucun éclaireur libre') end
    -- le plus proche de la cible
    local best, bestD
    for _, u in ipairs(pool) do
        local p = u:GetPosition()
        local d = (p[1] - x) * (p[1] - x) + (p[3] - z) * (p[3] - z)
        if not bestD or d < bestD then best, bestD = u, d end
    end
    local pos = { x, GetSurfaceHeight(x, z), z }
    local ok, err = pcall(function()
        IssueClearCommands({ best })
        IssueMove({ best }, pos)
    end)
    if not ok then return Lever(a, false, tostring(err)) end
    local speed = 5
    pcall(function() speed = math.max(best:GetBlueprint().Physics.MaxSpeed or 5, 1) end)
    ScoutBusy[best:GetEntityId()] = now + math.min(math.sqrt(bestD) / speed + 20, 240)
    ScoutLast[i] = now
    ScoutZone[zkey] = now
    SpawnPing(i, 'move', x, z)
    return Lever(a, true)
end

-- Don de masse ou d'energie a un joueur humain allie (meme transfert que DarkLegacyAI).
Actions.give = function(a)
    local brain = FindAIBrain(a.army)
    if not brain then return Lever(a, false, 'armee inconnue') end
    local i = ArmyIndexOf(brain)
    local to = tonumber(a.to)
    local player = to and ArmyBrains[to]
    if not player or player.BrainType ~= 'Human' or not IsAlly(i, to) or player:IsDefeated() then
        return Lever(a, false, 'joueur inconnu ou non allié')
    end
    if a.res == 'rp' then
        local giveRP = rawget(_G, 'WAFL_LLM_GiveRP')
        if not giveRP then return Lever(a, false, 'Research Mode absent') end
        local now = GetGameTimeSeconds()
        local k = i .. ':' .. to .. ':RP'
        if now - (LastGift[k] or -1000) < GIVE_COOLDOWN then
            return Lever(a, false, 'délai : un don toutes les ' .. GIVE_COOLDOWN .. ' s')
        end
        local n, why = giveRP(i, to, a.amount)
        if not n then return Lever(a, false, why or 'refusé') end
        LastGift[k] = now
        pcall(function()
            import('/lua/SimSyncUtils.lua').SyncAIChat({ group = 'allies', sender = brain.Nickname,
                text = string.format('(%d points de recherche envoyés à %s)', n, player.Nickname or '?') })
        end)
        return Lever(a, true, tostring(n))
    end
    local key, stat = 'MASS', 'Economy_MaxStorage_Mass'
    if a.res == 'energy' then key, stat = 'ENERGY', 'Economy_MaxStorage_Energy'
    elseif a.res ~= 'mass' then return Lever(a, false, 'ressource inconnue') end
    local now = GetGameTimeSeconds()
    local k = i .. ':' .. to .. ':' .. key
    if now - (LastGift[k] or -1000) < GIVE_COOLDOWN then
        return Lever(a, false, 'délai : un don toutes les ' .. GIVE_COOLDOWN .. ' s')
    end
    local stored = brain:GetEconomyStored(key) or 0
    local free = 0
    pcall(function() free = (player:GetArmyStat(stat, 0).Value or 0) - (player:GetEconomyStored(key) or 0) end)
    local asked = tonumber(a.amount)
    local amount = math.floor(math.min(asked or stored * 0.3, stored * 0.5, math.max(free, 0)))
    -- ce qui limite le don, dit au joueur et a l'IA
    local reason = ''
    if asked and amount < asked then
        if math.max(free, 0) <= stored * 0.5 then
            reason = string.format(' sur %d demandés : ton stock est presque plein', asked)
        else
            reason = string.format(' sur %d demandés : je garde la moitié de mon stock', asked)
        end
    end
    if amount < 1 then
        if free <= 0 then return Lever(a, false, 'stock du joueur plein') end
        return Lever(a, false, 'rien à donner')
    end
    local taken = brain:TakeResource(key, amount) or 0
    if taken < 1 then return Lever(a, false, 'rien à donner') end
    player:GiveResource(key, taken)
    LastGift[k] = now
    -- montant reel dans le chat (le modele annoncait parfois plus que ce qui part)
    pcall(function()
        import('/lua/SimSyncUtils.lua').SyncAIChat({ group = 'allies', sender = brain.Nickname,
            text = string.format('(%d %s envoyés à %s%s)', math.floor(taken), (key == 'MASS') and 'de masse' or "d'énergie", player.Nickname or '?', reason) })
    end)
    return Lever(a, true, tostring(math.floor(taken)) .. reason)
end

-- Marqueur texte sur une zone dont l'IA parle (ou sur sa base pour un changement
-- de production / posture). Un marqueur par zone et par IA toutes les 30 s.
Actions.mark = function(a)
    local brain = FindAIBrain(a.army)
    if not brain then return Lever(a, false, 'armee inconnue') end
    local i = ArmyIndexOf(brain)
    local x, z
    local key
    local base = tonumber(a.base)
    local px, pz = tonumber(a.x), tonumber(a.z)
    if px and pz then
        -- point clé precis (veille des menaces du pont)
        x, z = px, pz
        key = i .. ':p' .. ZoneOf(px, pz)
    elseif base and ArmyBrains[base] then
        x, z = StartPos(ArmyBrains[base])
        key = i .. ':b' .. base
    elseif type(a.zone) == 'string' then
        x, z = ZonePoint(i, a.zone)
        key = i .. ':' .. a.zone
    end
    if not x then return Lever(a, false, 'cible inconnue', true) end
    local now = GetGameTimeSeconds()
    if now - (LastMark[key] or -1000) < MARK_SECONDS then return nil end
    if a.signal == 'alert' or a.signal == 'attack' or a.signal == 'move' then
        SpawnPing(i, a.signal, x, z)
    end
    -- trace dans le log (sans bruit cote IA) : distingue nos marqueurs de ceux de M28
    if SpawnPing(i, 'marker', x, z, a.text, MARK_SECONDS) then
        LastMark[key] = now
        Lever(a, true, a.text or '', true)
    else
        Lever(a, false, 'marqueur refusé', true)
    end
    return nil
end

local function RestoreFocus(i)
    local f = Focus[i]
    local brain = ArmyBrains[i]
    if not f then return end
    if brain then
        for _, flag in ipairs(ALL_FLAGS) do brain[flag] = f.orig[flag] end
    end
    Focus[i] = nil
    Json.Emit('lever', { army = i, type = 'focus', arg = 'normal', ok = true, why = 'fin', tick = GetGameTick() })
end

-- Orientation de la production : drapeaux de personnalite de M28, relus en continu
-- par ses usines et ingenieurs. Valeurs d'origine retablies a l'expiration.
-- Parametres de `a` : army (indice de l'armee de l'IA), focus ('land'|'air'|'navy'|'tech'|'rush'|'defence'|'none'),
-- minutes (duree, 1..MAX_MINUTES, defaut 5). 'air' exige une menace aerienne avérée : au moins AIR_THREAT_MIN
-- avions vus pres d'une base de l'equipe, ou au moins AIR_LOST_MIN avions de l'equipe perdus en 5 min.
Actions.focus = function(a)
    local brain = FindAIBrain(a.army)
    if not brain or not brain.M28AI then return Lever(a, false, 'pas une IA M28') end
    local i = ArmyIndexOf(brain)
    if a.focus == 'none' then
        RestoreFocus(i)
        return Lever(a, true)
    end
    local flag = FOCUS_FLAGS[a.focus or '']
    if not flag then return Lever(a, false, 'orientation inconnue') end
    if a.focus == 'air' then
        -- game_28232936 : « focus air » ~15 min face a 16-64 avions vus, 8 avions construits (masse a 0 %),
        -- alors que l'air ennemi tuait peu. Exige une menace aerienne reelle pres d'une base de l'equipe.
        local threat = 0
        for j, other in ipairs(ArmyBrains) do
            if (j == i or IsAlly(i, j)) and not ArmyIsCivilian(j) and not other:IsDefeated() then
                local bx, bz = StartPos(other)
                if bx then threat = math.max(threat, EnemiesNear(i, bx, bz, AIR_THREAT_RADIUS, RECENT, 'air')) end
            end
        end
        -- Letalite averee : l'equipe a perdu des avions recemment (l'air vu pres des bases sous-estime
        -- l'air ennemi, game_28239085 : 2-10 avions contre 16-30, aucun « focus air » pose).
        local lost = 0
        for j in ipairs(ArmyBrains) do
            if (j == i or IsAlly(i, j)) and not ArmyIsCivilian(j) then
                lost = lost + table.getn(AirLost[j] or {})
            end
        end
        if threat < AIR_THREAT_MIN and lost < AIR_LOST_MIN then
            return Lever(a, false, 'pas de menace aérienne avérée (' .. threat .. ' avion(s) vus près de nos bases, '
                .. lost .. ' avion(s) perdu(s) en 5 min)')
        end
    end
    local minutes = math.max(1, math.min(MAX_MINUTES, tonumber(a.minutes) or 5))
    if not Focus[i] then
        local orig = {}
        for _, f in ipairs(ALL_FLAGS) do orig[f] = brain[f] end
        Focus[i] = { orig = orig }
    end
    for _, f in ipairs(ALL_FLAGS) do brain[f] = nil end
    brain[flag] = true
    Focus[i].untilTick = GetGameTick() + minutes * 600
    Focus[i].name = a.focus
    local bx, bz = StartPos(brain)
    if bx then SpawnPing(i, 'marker', bx, bz, 'Prod ' .. a.focus .. ' ' .. minutes .. ' min', 20) end
    return Lever(a, true, minutes .. ' min')
end

-- Posture : phase adaptative de DarkLegacyAI (RUSH, TECH, TURTLE, COUNTER), tenue
-- pendant la duree demandee (hook WAFL_SetPhase sur DLAIBrain.lua).
Actions.posture = function(a)
    local brain = FindAIBrain(a.army)
    if not brain then return Lever(a, false, 'armee inconnue') end
    local B = TryImport(DLAI .. 'DLAIBrain.lua')
    if not B or not B.WAFL_SetPhase then return Lever(a, false, 'DarkLegacyAI absent') end
    if a.phase == 'NORMAL' then
        -- fin d'une posture imposee (repli general) : DLAI reprend la main
        if B.WAFL_ReleasePhase then pcall(B.WAFL_ReleasePhase, brain) end
        Posture[ArmyIndexOf(brain)] = nil
        return Lever(a, true, 'normal')
    end
    if a.phase == 'RUSH' then
        local okg, whyg = OffenseGuard(ArmyIndexOf(brain), brain)
        if not okg then return Lever(a, false, whyg) end
    end
    local minutes = math.max(1, math.min(MAX_MINUTES, tonumber(a.minutes) or 5))
    local ok, done, why = pcall(B.WAFL_SetPhase, brain, a.phase, minutes * 60)
    if not ok then return Lever(a, false, tostring(done)) end
    if not done then return Lever(a, false, why or 'refusé') end
    Posture[ArmyIndexOf(brain)] = { phase = a.phase, untilTick = GetGameTick() + minutes * 600 }
    local bx, bz = StartPos(brain)
    if bx then SpawnPing(ArmyIndexOf(brain), 'marker', bx, bz, 'Posture ' .. a.phase .. ' ' .. minutes .. ' min', 20) end
    return Lever(a, true, minutes .. ' min')
end

local ACU_EARLY_S = 900        -- s : avant, l'ACU est fragile (PV de depart faibles, avant les ameliorations de PV)
local ACU_PUSH_RATIO_MAX = 3.0 -- marge de fuite de l'ACU sans aucun risque (x la menace alliee)

-- ACU : autorise (ou non) l'ACU de l'IA a avancer sur le front pendant quelques minutes.
-- Le drapeau est lu par le Coop Patch (M28ACU.lua : fuite sur menace elargie, seuil d'upgrades baisse).
-- game_28232936 : l'ACU de Damian n'est jamais alle a plus de 107 de sa base (immobile 9 min, PV 100 %).
Actions.acu = function(a)
    local brain = FindAIBrain(a.army)
    if not brain or not brain.M28AI then return Lever(a, false, 'pas une IA M28') end
    local i = ArmyIndexOf(brain)
    if a.mode == 'normal' then
        brain.WAFL_ACUPushUntil = nil
        brain.WAFL_ACUPushRatio = nil
        AcuPush[i] = nil
        return Lever(a, true, 'normal')
    end
    if a.mode ~= 'push' then return Lever(a, false, 'mode inconnu') end
    -- Engagement gradue (revue de Wafelmolt : un indicateur binaire n'est pas assez subtil). Risque 0..1 :
    --   danger courant de l'ACU (niveau 0..4), blob ou ACU qui approche / risque signale, PV de l'ACU,
    --   fragilite de debut de partie (PV de depart faibles, avant les ameliorations de PV ; l'explosion
    --   d'un ACU kamikaze depasse ses PV max). Le risque fixe la marge de fuite de l'ACU : 3,0 x la menace
    --   alliee sans risque, jusqu'a 1,0 (comportement normal) au risque maximal. Jamais de refus sec.
    local risk, parts = 0, {}
    local okp, poi = pcall(Poi, i)
    if okp and poi then
        for _, e in ipairs(poi.team or {}) do
            if e.k == 'acu' and e.o == i and e.danger then
                local d = e.danger
                local lvl = d.lvl or 0
                if lvl > 0 then risk = risk + 0.25 * lvl; table.insert(parts, 'danger ' .. lvl) end
                if (d.rn or 0) + (d.an or 0) > 0 then risk = risk + 0.15; table.insert(parts, 'risque signalé') end
            end
        end
    end
    local early = math.max(0, math.min(1, 1 - GetGameTimeSeconds() / ACU_EARLY_S))
    if early > 0 then risk = risk + 0.3 * early; table.insert(parts, 'début de partie') end
    local acus = brain:GetListOfUnits(categories.COMMAND, false) or {}
    for _, u in ipairs(acus) do
        if not u.Dead then
            local mh = u:GetMaxHealth()
            if mh and mh > 0 then
                local lack = 1 - u:GetHealth() / mh
                if lack > 0.1 then risk = risk + 0.5 * lack; table.insert(parts, 'PV ' .. math.floor((1 - lack) * 100) .. ' %') end
            end
            break
        end
    end
    risk = math.max(0, math.min(1, risk))
    local ratio = ACU_PUSH_RATIO_MAX - (ACU_PUSH_RATIO_MAX - 1) * risk
    local minutes = math.max(1, math.min(MAX_MINUTES, tonumber(a.minutes) or 5))
    local untilS = GetGameTimeSeconds() + minutes * 60
    brain.WAFL_ACUPushUntil = untilS
    brain.WAFL_ACUPushRatio = ratio
    AcuPush[i] = { untilTick = GetGameTick() + minutes * 600, ratio = ratio }
    return Lever(a, true, minutes .. ' min, marge de fuite x' .. string.format('%.1f', ratio)
        .. (table.getn(parts) > 0 and (' (' .. table.concat(parts, ', ') .. ')') or ''))
end

-- Refuge de l'ACU (issue #114, bridge/src/safety.rs) : le pont choisit le lieu le plus sur, le sim ne fait que
-- le poser sur l'IA. Le Coop Patch (M28ACU) le lit et retombe sur la base la plus proche s'il est absent ou perime.
Actions.refuge = function(a)
    local brain = FindAIBrain(a.army)
    if not brain or not brain.M28AI then return Lever(a, false, 'pas une IA M28', true) end
    if a.clear then
        brain.WAFL_Refuge = nil
        return Lever(a, true, 'retire', true)
    end
    local x, z = tonumber(a.x), tonumber(a.z)
    if not x or not z then return Lever(a, false, 'position manquante', true) end
    local minutes = math.max(1, math.min(MAX_MINUTES, tonumber(a.minutes) or 3))
    brain.WAFL_Refuge = { x, z, tonumber(a.safety) or 0, GetGameTimeSeconds() + minutes * 60 }
    return Lever(a, true, string.format('(%d, %d) sécurité %s', x, z, tostring(a.safety)), true)
end

-- Eco : priorite a l'economie pendant quelques minutes. Regroupe des reglages deja verifies :
-- phase DLAI TECH + orientation de production « tech » (M28PersHighTech), et le Coop Patch
-- (drapeau WAFL_EcoUntil) refuse alors les poings sur signal d'allie (petits groupes sacrifies).
Actions.eco = function(a)
    local brain = FindAIBrain(a.army)
    if not brain or not brain.M28AI then return Lever(a, false, 'pas une IA M28') end
    local i = ArmyIndexOf(brain)
    if a.mode == 'normal' then
        brain.WAFL_EcoUntil = nil
        local guard = Eco[i] and Eco[i].guard
        Eco[i] = nil
        if not guard then RestoreFocus(i) end   -- la garde ne touche pas l'orientation
        return Lever(a, true, 'normal')
    end
    local minutes = math.max(1, math.min(MAX_MINUTES, tonumber(a.minutes) or 5))
    if a.mode == 'guard' then
        -- repli general (issue #115) : seulement le drapeau, sans posture TECH ni orientation tech
        -- (ils contrediraient tortue + production defense). Pose/renouvele par le pont, retire a la sortie.
        brain.WAFL_EcoUntil = GetGameTimeSeconds() + minutes * 60
        Eco[i] = { untilTick = GetGameTick() + minutes * 600, guard = true }
        return Lever(a, true, 'garde ' .. minutes .. ' min', true)
    end
    local err = Actions.posture({ army = a.army, type = 'posture', phase = 'TECH', minutes = minutes, quiet = true })
    -- Actions.posture a deja emis son propre evenement ; on emet celui d'eco ensuite
    local f = Actions.focus({ army = a.army, type = 'focus', focus = 'tech', minutes = minutes })
    brain.WAFL_EcoUntil = GetGameTimeSeconds() + minutes * 60
    Eco[i] = { untilTick = GetGameTick() + minutes * 600 }
    return Lever(a, true, minutes .. ' min')
end

-- Repli d'un groupe terrestre (issue #106). Le pont calcule le groupe (centre, rayon) et decide de la fin :
-- le sim ne fait qu'une recherche ponctuelle des unites a l'ordre, puis DLAIPlatoons.MarchAsPlatoon (DLAI
-- n'est pas modifie) vers la base. Aucune liste n'est gardee hors de l'enregistrement du repli en cours.
-- Parametres : army, mode ('start'|'end'), group (nom), x, z, r (groupe), cap (s, plafond de securite du pont).
-- Les unites deja en mission (drapeau de micro de M28 actif, comme le poing) ne sont pas prises.
-- shortcut: « fin » avant l'arrivee laisse la marche finir ; la retenue apres arrivee est levee au releve suivant.
-- Table globale (limite de 200 locales par fonction en Lua 5.0, atteinte dans ce fichier) : constantes et fonctions dedans.
LLMRetreat = {
    by = {},                       -- army -> { [groupe] = { units, start (tick), timeout (s), cap (s), release } }
    KEY = 'M28UnitSpecialMicroActive', RESET = 'M28UnitTimeToResetMicro',
    MIN_UNITS = 6,                 -- DLAIPlatoons.MarchAsPlatoon refuse moins de 6 unites vivantes
    SPEED = 1.5,                   -- u/s : borne basse de la vitesse, pour le delai de marche
    -- Mission longue = drapeau de micro encore actif pour plus de LONG_S secondes. Le poing et les marches de DLAI
    -- (MarchWatch) le reposent toutes les 5 s sur 15 s (reste 10 a 15 s) ; la micro de combat de M28 (esquive) le
    -- pose pour 1 a 5 s. Seule une mission longue exclut une unite du repli (partie 28254878 : un groupe qui perd est
    -- au combat, donc souvent en micro courte ; l'exclure vidait le repli).
    LONG_S = 8,
}

function LLMRetreat.Busy(u, now)
    return u[LLMRetreat.KEY] and (u[LLMRetreat.RESET] or 0) - now > LLMRetreat.LONG_S
end

-- Unites terrestres de combat que le repli peut prendre (meme categorie pour le compte du releve et pour l'ordre).
function LLMRetreat.LandCat()
    return Memo('retreat_land', function()
        return categories.LAND * categories.MOBILE * (categories.DIRECTFIRE + categories.INDIRECTFIRE) - categories.COMMAND - categories.ENGINEER
    end)
end

function LLMRetreat.Unflag(units)
    local now = GetGameTimeSeconds()
    for _, u in ipairs(units) do
        if u and not u.Dead then
            u[LLMRetreat.KEY] = false
            u[LLMRetreat.RESET] = now
        end
    end
end

function LLMRetreat.Flag(units, now)
    for _, u in ipairs(units) do
        if u and not u.Dead then
            u[LLMRetreat.KEY] = true
            u[LLMRetreat.RESET] = now + 15
        end
    end
end

Actions.retreat = function(a)
    local brain = FindAIBrain(a.army)
    if not brain then return Lever(a, false, 'armee inconnue') end
    local i = ArmyIndexOf(brain)
    LLMRetreat.by[i] = LLMRetreat.by[i] or {}
    if a.mode == 'end' then
        local rec = LLMRetreat.by[i][a.group or '']
        if rec then rec.release = true; LLMRetreat.Unflag(rec.units) end
        return Lever(a, true, 'fin')
    end
    local air = a.kind == 'air'
    local P = TryImport(DLAI .. 'DLAIPlatoons.lua')
    if not air and (not P or not P.MarchAsPlatoon) then return Lever(a, false, 'DarkLegacyAI absent') end
    local x, z = tonumber(a.x), tonumber(a.z)
    local bx, bz = StartPos(brain)
    if not x or not z or not bx then return Lever(a, false, 'centre ou base inconnus') end
    local r = math.max(30, math.min(air and 200 or 100, tonumber(a.r) or 60))
    local cap = math.max(60, math.min(900, tonumber(a.cap) or 900))
    local now = GetGameTimeSeconds()
    local cat = LLMRetreat.LandCat()
    if air then cat = AirCat(a.role == 'chasse' and 'chasse' or 'frappe') end
    local units = {}
    local ok, near = pcall(brain.GetUnitsAroundPoint, brain, cat, { x, GetSurfaceHeight(x, z), z }, r, 'Ally')
    for _, u in ipairs(ok and near or {}) do
        local busy = LLMRetreat.Busy(u, now)
        if not u.Dead and u:GetAIBrain() == brain and u:GetFractionComplete() >= 1 and not busy then
            table.insert(units, u)
        end
    end
    local n = table.getn(units)
    if air then
        -- ordres directs par unite (pas de peloton : une formation ralentit les bombardiers) ; le drapeau de micro de M28
        -- est repose a chaque releve (LLMRetreat.Tick) tant que le pont ne termine pas le repli
        if n < 1 then return Lever(a, false, 'aucune unité aérienne libre dans le groupe') end
        IssueClearCommands(units)
        IssueMove(units, { bx, GetSurfaceHeight(bx, bz), bz })
        LLMRetreat.Flag(units, now)
        LLMRetreat.by[i][a.group or ''] = { units = units, start = GetGameTick(), timeout = 0, cap = cap, air = true }
        return Lever(a, true, n .. ' unités aériennes vers la base, plafond ' .. cap .. ' s')
    end
    if n < LLMRetreat.MIN_UNITS then
        return Lever(a, false, 'moins de ' .. LLMRetreat.MIN_UNITS .. ' unités libres dans le groupe (' .. n .. ', les autres sont en mission longue)')
    end
    local dist = math.sqrt((bx - x) * (bx - x) + (bz - z) * (bz - z))
    local timeout = math.max(60, math.min(300, math.ceil(dist / LLMRetreat.SPEED)))
    local okm, marched = pcall(P.MarchAsPlatoon, brain, units, { bx, GetSurfaceHeight(bx, bz), bz }, false, timeout, cap)
    if not okm or not marched then return Lever(a, false, 'DLAI a refusé la marche : ' .. tostring(marched)) end
    LLMRetreat.by[i][a.group or ''] = { units = units, start = GetGameTick(), timeout = timeout, cap = cap }
    return Lever(a, true, n .. ' unités vers la base, plafond ' .. cap .. ' s')
end

-- Attaque d'un groupe terrestre (issue #149). Meme voie d'execution que le repli : recherche ponctuelle des unites
-- a l'ordre, puis DLAIPlatoons.MarchAsPlatoon en marche AGRESSIVE vers le barycentre ennemi de la zone cible.
-- Le pont decide du depart et de la fin (etat Engage / Au contact / Libere) ; le sim n'attend aucun delai.
-- Parametres : army, mode ('start'|'end'), group, x, z, r (groupe), zone (cible), cap (s, plafond de securite).
-- Les unites en mission longue (meme regle que le repli) ne sont pas prises. Fin : retenue levee, DLAI reprend la main.
LLMRetreat.atk = {}            -- army -> { [groupe] = { units, start (tick), cap (s), release } }
Actions.attack = function(a)
    local brain = FindAIBrain(a.army)
    if not brain then return Lever(a, false, 'armee inconnue') end
    local i = ArmyIndexOf(brain)
    LLMRetreat.atk[i] = LLMRetreat.atk[i] or {}
    if a.mode == 'end' then
        local rec = LLMRetreat.atk[i][a.group or '']
        if rec then rec.release = true; LLMRetreat.Unflag(rec.units) end
        return Lever(a, true, 'fin')
    end
    local P = TryImport(DLAI .. 'DLAIPlatoons.lua')
    if not P or not P.MarchAsPlatoon then return Lever(a, false, 'DarkLegacyAI absent') end
    local x, z = tonumber(a.x), tonumber(a.z)
    if not x or not z then return Lever(a, false, 'centre du groupe inconnu') end
    local tx, tz
    local c = Centroid[i] and Centroid[i][a.zone]
    if c then tx, tz = c[1], c[2] else tx, tz = ZoneCenter(a.zone) end
    if not tx then return Lever(a, false, 'cible inconnue') end
    local r = math.max(30, math.min(100, tonumber(a.r) or 60))
    local cap = math.max(60, math.min(900, tonumber(a.cap) or 900))
    local now = GetGameTimeSeconds()
    local units = {}
    local ok, near = pcall(brain.GetUnitsAroundPoint, brain, LLMRetreat.LandCat(), { x, GetSurfaceHeight(x, z), z }, r, 'Ally')
    for _, u in ipairs(ok and near or {}) do
        if not u.Dead and u:GetAIBrain() == brain and u:GetFractionComplete() >= 1 and not LLMRetreat.Busy(u, now) then
            table.insert(units, u)
        end
    end
    local n = table.getn(units)
    if n < LLMRetreat.MIN_UNITS then
        return Lever(a, false, 'moins de ' .. LLMRetreat.MIN_UNITS .. ' unités libres dans le groupe (' .. n .. ', les autres sont en mission longue)')
    end
    local dist = math.sqrt((tx - x) * (tx - x) + (tz - z) * (tz - z))
    local timeout = math.max(60, math.min(300, math.ceil(dist / LLMRetreat.SPEED)))
    local okm, marched = pcall(P.MarchAsPlatoon, brain, units, { tx, GetSurfaceHeight(tx, tz), tz }, true, timeout, cap)
    if not okm or not marched then return Lever(a, false, 'DLAI a refusé la marche : ' .. tostring(marched)) end
    LLMRetreat.atk[i][a.group or ''] = { units = units, start = GetGameTick(), timeout = timeout, cap = cap }
    return Lever(a, true, n .. ' unités à l\'attaque vers ' .. tostring(a.zone) .. ', plafond ' .. cap .. ' s')
end

-- Releve : retire la retenue des replis termines (jusqu'a la fin de la marche, qui la repose a l'arrivee)
-- et oublie les enregistrements echus.
function LLMRetreat.Tick()
    local now = GetGameTick()
    -- attaques : enregistrement oublie une fois la fin donnee (marche DLAI) ou le plafond depasse
    for _, groups in pairs(LLMRetreat.atk) do
        for id, rec in pairs(groups) do
            if now >= rec.start + (rec.timeout + 15 + rec.cap) * 10 then groups[id] = nil end
        end
    end
    for _, groups in pairs(LLMRetreat.by) do
        for id, rec in pairs(groups) do
            if rec.air then
                -- air : drapeau repose tant que le repli dure ; fin = ordre du pont ou plafond de securite
                if rec.release or now >= rec.start + rec.cap * 10 then
                    LLMRetreat.Unflag(rec.units)
                    groups[id] = nil
                else
                    LLMRetreat.Flag(rec.units, GetGameTimeSeconds())
                end
            else
            if rec.release then LLMRetreat.Unflag(rec.units) end
            local span = rec.timeout + 15 + (rec.release and 0 or rec.cap)
            if now >= rec.start + span * 10 then groups[id] = nil end
            end
        end
    end
end

-- Recherche Research Mode (RM) : met en file UN niveau d'une recherche de points de vie pour l'IA.
-- RM a son propre planificateur d'IA (doctrine) qui n'achetait les PV qu'a son tour ; ce levier en avance
-- une. On passe par OnBuy de RM (fonction globale de modules/sim/control.lua), qui garde toutes les
-- regles de RM (recherche coupee au lobby, paliers, plafond de file, faction). Les RP se paient au fil
-- de l'eau comme pour toute recherche (la file puise dans le meme pot que les paliers).
local RESEARCH_IDS = { pv_acu = 'acu_hp', pv_terre = 'land_hp', pv_air = 'air_hp', pv_marine = 'navy_hp', pv_base = 'base_hp' }
local RESEARCH_COOLDOWN = 90     -- s entre deux demandes de recherche d'une IA
local LastResearch = {}          -- army -> secondes de jeu

Actions.research = function(a)
    local brain = FindAIBrain(a.army)
    if not brain then return Lever(a, false, 'armee inconnue') end
    if brain.BrainType == 'Human' then return Lever(a, false, 'recherche réservée aux IA') end
    local id = RESEARCH_IDS[a.kind or '']
    if not id then return Lever(a, false, 'recherche inconnue') end
    local i = ArmyIndexOf(brain)
    local now = GetGameTimeSeconds()
    local left = RESEARCH_COOLDOWN - (now - (LastResearch[i] or -1000))
    if left > 0 then return Lever(a, false, 'une recherche a déjà été demandée, encore ' .. math.ceil(left) .. ' s') end
    local RM = TryImport('/mods/researchmode/modules/sim/control.lua')
    if not RM or type(RM.OnBuy) ~= 'function' then return Lever(a, false, 'Research Mode absent') end
    local ok, err = pcall(RM.OnBuy, { army = i, id = id, count = 1 })
    if not ok then return Lever(a, false, tostring(err)) end
    LastResearch[i] = now
    return Lever(a, true, id)
end

-- Type du pilote d'une IA : 'm28' (brain.M28AI), 'dlai' (DLAIBrain.WAFL_SetPhase et DLAIAttack.PingOrder
-- presents, sans M28) ou 'vanilla'. Calcule une fois par IA (le type ne change pas en partie).
local AiKind = {}
local function DetectAiKind(i)
    if AiKind[i] then return AiKind[i] end
    local brain = ArmyBrains[i]
    if not brain then return 'vanilla' end
    local kind = 'vanilla'
    if brain.M28AI then
        kind = 'm28'
    else
        local B = TryImport(DLAI .. 'DLAIBrain.lua')
        local Attack = TryImport(DLAI .. 'DLAIAttack.lua')
        if B and B.WAFL_SetPhase and Attack and Attack.PingOrder then kind = 'dlai' end
    end
    AiKind[i] = kind
    LOG('LLMCommander: type de pilote de l\'armee ' .. tostring(i) .. ' = ' .. kind)
    return kind
end

--- Etat des leviers d'une IA, pour que le modele sache ce qui est possible et en cours.
function LeverState(i)
    local now = GetGameTick()
    local st = { ai_kind = DetectAiKind(i) }
    local n, wait = OrderTokens(i)
    st.orders = n
    local hold = (HoldUntil[i] or 0) - GetGameTimeSeconds()
    if hold > 0 then st.hold_s = math.ceil(hold) end
    if n <= 0 then st.order_cd = wait end
    st.free_force = FreeForce(i)
    local push = StrikePush(i)
    if push then st.strike_push = push end
    local f = Focus[i]
    if f and f.untilTick > now then st.focus = f.name; st.focus_s = math.ceil((f.untilTick - now) / 10) end
    local rcd = RESEARCH_COOLDOWN - (GetGameTimeSeconds() - (LastResearch[i] or -1000))
    if rcd > 0 then st.research_cd = math.ceil(rcd) end
    local p = Posture[i]
    if p and p.untilTick > now then st.phase = p.phase; st.phase_s = math.ceil((p.untilTick - now) / 10) end
    local ap = AcuPush[i]
    if ap and ap.untilTick > now then st.acu_push_s = math.ceil((ap.untilTick - now) / 10); st.acu_push_ratio = math.floor((ap.ratio or 0) * 10 + 0.5) / 10 end
    local ec = Eco[i]
    if ec and ec.untilTick > now then st.eco_s = math.ceil((ec.untilTick - now) / 10) end
    -- phase adaptative de DLAI elle-meme (choisie par son diagnostic, ou imposee) et depuis quand
    local B = TryImport(DLAI .. 'DLAIBrain.lua')
    if B and B.WAFL_GetPhase and ArmyBrains[i] then
        local okp, ph, since = pcall(B.WAFL_GetPhase, ArmyBrains[i])
        if okp and ph then st.dlai_phase = ph; st.dlai_phase_age_s = since and math.floor(since) or nil end
    end
    -- eclaireurs libres (levier eclaireur)
    do
        local air, other = FreeScouts(i)
        st.scouts = table.getn(air) + table.getn(other)
    end
    -- plafond d'un don maintenant (la moitie du stock)
    local brain = ArmyBrains[i]
    if brain then
        st.give_max = {
            mass = math.floor((brain:GetEconomyStored('MASS') or 0) * 0.5),
            energy = math.floor((brain:GetEconomyStored('ENERGY') or 0) * 0.5),
        }
        local rpOf = rawget(_G, 'WAFL_LLM_RP')
        if rpOf then
            local ok, rp = pcall(rpOf, i)
            if ok and rp then st.give_max.rp = math.floor(rp * 0.5) end
        end
    end
    -- dons en attente de delai, par joueur et ressource
    local t = GetGameTimeSeconds()
    for to = 1, table.getn(ArmyBrains) do
        for _, key in ipairs({ 'MASS', 'ENERGY', 'RP' }) do
            local left = GIVE_COOLDOWN - (t - (LastGift[i .. ':' .. to .. ':' .. key] or -1000))
            if left > 0 then
                st.gift_cd = st.gift_cd or {}
                table.insert(st.gift_cd, { to = to, res = string.lower(key), s = math.ceil(left) })
            end
        end
    end
    return st
end

--#DEBUG-BEGIN
MemProbe = function()
    local units = 0
    for _, brain in ipairs(ArmyBrains) do
        local ok, n = pcall(brain.GetCurrentUnits, brain, categories.ALLUNITS)
        if ok and n then units = units + n end
    end
    local out = { heap = gcinfo(), units = units, stage = IntelStage, t = Round(GetGameTimeSeconds()), bench = BenchIndex,
        known = SizeNested(Known), own = SizeNested(OwnSeen), built = SizeNested(Built),
        acu = Size(AcuWatch), khist = SizeNested(KHist), blobs = SizeNested(BlobTrack),
        intel = SizeNested(LastIntel), profiles = Size(Profiles), gift = Size(LastGift),
        mark = Size(LastMark), scout = Size(ScoutZone) + Size(ScoutBusy) }
    if DebugChat() then
        collectgarbage()
        out.ret = gcinfo()
    end
    Json.Emit('mem', out)
end

-- point d'entree du banc de test hors jeu (tools/fake_game.py) : la boucle d'etat n'y tourne pas
function EmitMem() MemProbe() end
--#DEBUG-END

LeverTick = function()
    local now = GetGameTick()
    LLMRetreat.Tick()
    for i = 1, table.getn(ArmyBrains) do
        local f = Focus[i]
        if f and (now >= f.untilTick or ArmyBrains[i]:IsDefeated()) then RestoreFocus(i) end
    end
end

--- Point d'entree du SimCallback 'WAFL_LLM'. data = { seq = n, actions = {...} }
--- Signal d'un joueur humain (hook de SimPing.SpawnPing) : remonte au pont, qui le fait
--- commenter par l'IA alliee. Le log n'a aucun effet sur la partie (pas de desync).
--- Evenements des autres mods WAFL (sim), annonces par le pont. Appel :
--- local f = rawget(_G, 'WAFL_LLM_Event'); if f then f('mex_gift', { army, to, x, z, kind, bp, tech, storages }) end
--- mex_gift (Coop Patch) : l'extracteur de l'IA est converti, deja construit, au joueur.
--- mex_release (ancien format) : l'emplacement est libere et reserve au joueur.
local function OnEvent(kind, data)
    -- supply_energy (SupplyNetwork DLAI Compat) : le reseau de ravitaillement de l'IA manque d'energie
    if kind == 'supply_energy' and type(data) == 'table' and data.army then
        Json.Emit('event', { kind = kind, army = data.army, surplus = tonumber(data.surplus), stored = tonumber(data.stored),
            relays = tonumber(data.relays) })
        return
    end
    if (kind ~= 'mex_release' and kind ~= 'mex_gift') or type(data) ~= 'table' or not data.x or not data.z then return end
    local i, to = data.army, data.to
    local who = ArmyBrains[to] and ArmyBrains[to].Nickname or '?'
    local what = data.kind == 'hydro' and 'Hydro' or 'Extracteur'
    if kind == 'mex_gift' then
        -- le batiment est deja au joueur : un marqueur bref suffit
        local tech = tonumber(data.tech)
        SpawnPing(i, 'marker', data.x, data.z, what .. (tech and (' T' .. tech) or '') .. ' donne a ' .. who, 30)
    else
        SpawnPing(i, 'marker', data.x, data.z, what .. ' pour ' .. who, data.reserved or 180)
        SpawnPing(i, 'move', data.x, data.z)
    end
    Json.Emit('event', { kind = kind, army = i, to = to, what = data.kind or 'mex', x = Round(data.x), z = Round(data.z),
        zone = ZoneOf(data.x, data.z), reserved = kind == 'mex_release' and (data.reserved or 180) or nil,
        tech = tonumber(data.tech), storages = tonumber(data.storages) })
end

rawset(_G, 'WAFL_LLM_Event', function(kind, data)
    local ok, err = pcall(OnEvent, kind, data)
    if not ok then Json.Emit('err', { where = 'event', msg = tostring(err) }) end
end)

function OnPing(data)
    if type(data) ~= 'table' or data.Marker or type(data.Location) ~= 'table' then return end
    local t = string.lower(tostring(data.Type or ''))
    if t ~= 'alert' and t ~= 'attack' and t ~= 'move' then return end
    local army = (tonumber(data.Owner) or -2) + 1
    local brain = ArmyBrains[army]
    if not brain or brain.BrainType ~= 'Human' then return end
    local x, z = data.Location[1], data.Location[3]
    if not x or not z then return end
    Json.Emit('signal', { army = army, type = t, zone = ZoneOf(x, z), tick = GetGameTick() })
end

--- Choix d'un joueur sur la collecte des donnees. Le sim ne fait que le journaliser
--- (le pont de l'hote filtre) ; un joueur ne peut repondre que pour sa propre armee.
function OnConsent(data)
    if type(data) ~= 'table' then return end
    local army = tonumber(data.army)
    local brain = army and ArmyBrains[army]
    if not brain or not OkayToMessWithArmy(army) then
        Json.Emit('err', { where = 'consent', msg = 'armee refusee : ' .. tostring(data.army) })
        return
    end
    Json.Emit('consent', { army = army, nick = brain.Nickname, ok = data.ok == true,
        v = tonumber(data.v) or 0, tick = GetGameTick() })
end

function OnCallback(data)
    if type(data) ~= 'table' then return end
    local source = GetCurrentCommandSource()
    if MasterSource == nil then
        MasterSource = source
        Json.Emit('master', { source = source, tick = GetGameTick() })
    elseif source ~= MasterSource then
        -- un second pont tourne chez un autre joueur : on l'ignore
        Json.Emit('ignored', { source = source, seq = data.seq })
        return
    end
    local seq = tonumber(data.seq) or 0
    if seq <= LastSeq then
        Json.Emit('dup', { seq = seq })
        return
    end
    LastSeq = seq
    local errors = {}
    if type(data.actions) == 'table' then
        for n, a in ipairs(data.actions) do
            local fn = type(a) == 'table' and Actions[a.type]
            if fn then
                local ok, res = pcall(fn, a)
                if not ok then res = tostring(res) end
                if res then table.insert(errors, { n = n, err = res }) end
            else
                table.insert(errors, { n = n, err = 'action inconnue' })
            end
        end
    end
    Json.Emit('ack', { seq = seq, tick = GetGameTick(), errors = errors })
end
