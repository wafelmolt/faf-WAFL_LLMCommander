--------------------------------------------------------------------------------
-- [WAFL] LLM Bridge - partie simulation.
-- 1) Toutes les STATE_PERIOD secondes, loggue un resume compact de chaque armee.
-- 2) Recoit les lots d'ordres du pont (SimCallback 'WAFL_LLM') et les applique.
--    Ces lots arrivent chez tous les joueurs au meme tick : on peut agir sur le
--    sim sans desync. Le log, lui, n'a aucun effet sur la partie.
--------------------------------------------------------------------------------

local Json = import('/mods/WAFL_LLMBridge/lua/Json.lua')

local STATE_PERIOD = 5       -- secondes de jeu entre deux resumes
local NEAR_BASE = 0.2        -- rayon "pres de la base", en part de la taille de carte
local MAX_SCAN = 1500        -- unites ennemies examinees au plus par resume
local MAX_TEXT = 300         -- caracteres max par message de chat d'IA
local PROTOCOL = 1

local MasterSource = nil     -- source de commande du premier pont qui parle
local LastSeq = 0

local function Round(x) return math.floor(x + 0.5) end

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

local function Kind(unit)
    if EntityCategoryContains(categories.EXPERIMENTAL, unit) then return 'exp' end
    if EntityCategoryContains(categories.STRUCTURE, unit) then return 'struct' end
    if EntityCategoryContains(categories.AIR, unit) then return 'air' end
    if EntityCategoryContains(categories.NAVAL, unit) then return 'naval' end
    if EntityCategoryContains(categories.ENGINEER, unit) then return 'eng' end
    if EntityCategoryContains(categories.LAND, unit) then return 'land' end
    return nil
end

local LastIntel = {}   -- army -> { zone -> unites mobiles vues }, pour la tendance
local Known = {}       -- army -> { entityId -> fiche d'une unite ennemie deja reperee }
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
local function UpdateKnown(i, brain, visibleUnits, now, prevTick)
    local book = Known[i]
    if not book then book = {}; Known[i] = book end
    for _, u in ipairs(visibleUnits) do
        local id = u:GetEntityId()
        local f = book[id]
        if not f then
            local m, e = Production(u)
            f = { unit = u, army = u:GetArmy(), kind = Kind(u), m = m, e = e }
            book[id] = f
        end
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
local LastNear = {}    -- army -> { base -> unites mobiles ennemies pres de la base }

--- Ce que l'equipe de l'IA `i` voit de l'ennemi, par zone, et pres de chaque base alliee.
local function TeamIntel(i, brain)
    local w, h = MapSize()
    local center = { w / 2, 0, h / 2 }
    local radius = math.sqrt(w * w + h * h) / 2 + 10
    local units = brain:GetUnitsAroundPoint(categories.ALLUNITS - categories.WALL, center, radius, 'Enemy') or {}
    local zones, order = {}, {}
    local bases = {}
    for j, other in ipairs(ArmyBrains) do
        if (j == i or IsAlly(i, j)) and not ArmyIsCivilian(j) and not other:IsDefeated() then
            local x, z = StartPos(other)
            if x then table.insert(bases, { army = j, x = x, z = z, n = 0 }) end
        end
    end
    local near2 = (math.max(w, h) * NEAR_BASE) ^ 2
    local scanned = 0
    local visible = {}
    for _, u in ipairs(units) do
        if scanned >= MAX_SCAN then break end
        scanned = scanned + 1
        if not u.Dead and Visible(u, i) then
            table.insert(visible, u)
            local kind = Kind(u)
            if kind then
                local pos = u:GetPosition()
                local zn = ZoneOf(pos[1], pos[3])
                local zt = zones[zn]
                if not zt then
                    zt = { z = zn, land = 0, air = 0, naval = 0, eng = 0, struct = 0, exp = 0, mob = 0 }
                    zones[zn] = zt
                    table.insert(order, zn)
                end
                zt[kind] = zt[kind] + 1
                if kind ~= 'struct' then
                    zt.mob = zt.mob + 1
                    for _, b in ipairs(bases) do
                        local dx, dz = pos[1] - b.x, pos[3] - b.z
                        if dx * dx + dz * dz <= near2 then b.n = b.n + 1 end
                    end
                end
            end
        end
    end
    table.sort(order)
    local prev = LastIntel[i] or {}
    local cur = {}
    local out = {}
    for _, zn in ipairs(order) do
        local zt = zones[zn]
        cur[zn] = zt.mob
        zt.d = zt.mob - (prev[zn] or 0)
        table.insert(out, zt)
    end
    -- zones videes depuis le dernier resume : l'ennemi en est parti (ou n'y est plus vu)
    for zn, n in pairs(prev) do
        if not cur[zn] and n > 0 then
            table.insert(out, { z = zn, land = 0, air = 0, naval = 0, eng = 0, struct = 0, exp = 0, mob = 0, d = -n })
        end
    end
    LastIntel[i] = cur
    local prevNear = LastNear[i] or {}
    local near = {}
    LastNear[i] = {}
    for _, b in ipairs(bases) do
        LastNear[i][b.army] = b.n
        table.insert(near, { army = b.army, zone = ZoneOf(b.x, b.z), n = b.n, d = b.n - (prevNear[b.army] or 0) })
    end
    local now = GetGameTick()
    local seen = UpdateKnown(i, brain, visible, now, LastScanTick[i] or 0)
    LastScanTick[i] = now
    return { army = i, zones = out, near = near, enemies = seen }
end

local function CountUnits(brain, cat)
    local units = brain:GetListOfUnits(cat, false)
    return units and table.getn(units) or 0
end

local function ArmySummary(i, brain)
    local s = {
        i = i,
        nick = brain.Nickname,
        human = (brain.BrainType == 'Human'),
        dead = brain:IsDefeated() and true or false,
    }
    if s.dead then return s end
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
    s.land = CountUnits(brain, categories.LAND * categories.MOBILE - categories.ENGINEER)
    s.air = CountUnits(brain, categories.AIR * categories.MOBILE)
    s.naval = CountUnits(brain, categories.NAVAL * categories.MOBILE)
    s.eng = CountUnits(brain, categories.ENGINEER)
    s.struct = CountUnits(brain, categories.STRUCTURE)
    s.exp = CountUnits(brain, categories.EXPERIMENTAL)
    return s
end

--- L'IA i est-elle alliee d'un humain (c'est elle que les joueurs interrogent) ?
local function TalksToHumans(i, brain)
    if brain.BrainType == 'Human' or ArmyIsCivilian(i) or brain:IsDefeated() then return false end
    for j, other in ipairs(ArmyBrains) do
        if j ~= i and other.BrainType == 'Human' and IsAlly(i, j) then return true end
    end
    return false
end

function EmitState()
    local armies = {}
    local intel = {}
    for i, brain in ipairs(ArmyBrains) do
        if not ArmyIsCivilian(i) then
            table.insert(armies, ArmySummary(i, brain))
            if TalksToHumans(i, brain) then
                local ok, res = pcall(TeamIntel, i, brain)
                if ok then
                    table.insert(intel, res)
                else
                    Json.Emit('err', { where = 'intel', msg = tostring(res) })
                end
            end
        end
    end
    Json.Emit('state', { tick = GetGameTick(), armies = armies, intel = intel })
end

local function StateThread()
    WaitSeconds(2)
    Json.Emit('sim_hello', { proto = PROTOCOL, tick = GetGameTick() })
    while true do
        local ok, err = pcall(EmitState)
        if not ok then Json.Emit('err', { where = 'state', msg = tostring(err) }) end
        WaitSeconds(STATE_PERIOD)
    end
end

function Start()
    ForkThread(StateThread)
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
    import('/lua/SimSyncUtils.lua').SyncAIChat({ group = group, text = text, sender = brain.Nickname })
    return nil
end

-- Mesure du temps aller-retour : le pont compare le tick de reception au sien.
Actions.ping = function(a)
    Json.Emit('pong', { tick = GetGameTick(), id = a.id })
    return nil
end

-- Demande un resume d'etat immediat.
Actions.state = function(a)
    EmitState()
    return nil
end

--- Point d'entree du SimCallback 'WAFL_LLM'. data = { seq = n, actions = {...} }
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
