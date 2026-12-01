--------------------------------------------------------------------------------
-- [WAFL] LLM Bridge - partie simulation.
-- 1) Toutes les STATE_PERIOD secondes, loggue un resume compact de chaque armee.
-- 2) Recoit les lots d'ordres du pont (SimCallback 'WAFL_LLM') et les applique.
--    Ces lots arrivent chez tous les joueurs au meme tick : on peut agir sur le
--    sim sans desync. Le log, lui, n'a aucun effet sur la partie.
--------------------------------------------------------------------------------

local Json = import('/mods/WAFL_LLMBridge/lua/Json.lua')

local STATE_PERIOD = 15      -- secondes de jeu entre deux resumes
local MAX_TEXT = 300         -- caracteres max par message de chat d'IA
local PROTOCOL = 1

local MasterSource = nil     -- source de commande du premier pont qui parle
local LastSeq = 0

local function Round(x) return math.floor(x + 0.5) end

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
    s.land = CountUnits(brain, categories.LAND * categories.MOBILE - categories.ENGINEER)
    s.air = CountUnits(brain, categories.AIR * categories.MOBILE)
    s.naval = CountUnits(brain, categories.NAVAL * categories.MOBILE)
    s.eng = CountUnits(brain, categories.ENGINEER)
    s.struct = CountUnits(brain, categories.STRUCTURE)
    s.exp = CountUnits(brain, categories.EXPERIMENTAL)
    return s
end

function EmitState()
    local armies = {}
    for i, brain in ipairs(ArmyBrains) do
        if not ArmyIsCivilian(i) then
            table.insert(armies, ArmySummary(i, brain))
        end
    end
    Json.Emit('state', { tick = GetGameTick(), armies = armies })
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
