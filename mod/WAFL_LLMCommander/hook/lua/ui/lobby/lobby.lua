-- Colonne « LLM » par slot IA du lobby : l'hote choisit, par clic, le modele qui pilote l'IA
-- (clic gauche : suivant, clic droit : precedent ; le cycle commence par « aucun »).
-- Cle d'option de joueur WAFL_LLM : '' = aucun, sinon identifiant de modele (true = ancienne case
-- cochee, lue comme le modele par defaut). Diffusee par SetPlayerOption comme les autres options
-- de joueur, donc presente dans ScenarioInfo.ArmySetup. Utilisee quand l'option de lobby
-- « IA pilotees » = slots (voir LLMSim.lua, TalksToHumans). Sans effet sur les autres modes.
-- La liste des modeles vient de inbox/models.lua, ecrit par le pont au demarrage (il tourne avant
-- le lobby) ; sans ce fichier, la colonne reste une case a cocher.
local OldCreateSlotsUI = CreateSlotsUI
local OldSetSlotInfo = SetSlotInfo

local MODELS_DIR = '/mods/WAFL_LLMCommander/inbox/'
local Models = {}   -- { { id =, label = } } ; relue tant qu'elle est vide

local function LoadModels()
    if table.getn(Models) > 0 then return end
    for _, f in ipairs(DiskFindFiles(MODELS_DIR, 'models.lua') or {}) do
        local env = {}
        local path = string.find(f, '/', 1, true) and f or (MODELS_DIR .. f)
        if pcall(doscript, path, env) and type(env.Models) == 'table' then
            for _, m in ipairs(env.Models) do
                if type(m) == 'table' and type(m.id) == 'string' then
                    table.insert(Models, { id = m.id, label = tostring(m.label or m.id) })
                end
            end
            return
        end
    end
end

--- Position dans le cycle (0 = aucun, 1..n = modele) de la valeur WAFL_LLM.
local function Position(v)
    if v == true then return 1 end
    if type(v) ~= 'string' or v == '' then return 0 end
    for i, m in ipairs(Models) do
        if m.id == v then return i end
    end
    return 1   -- identifiant inconnu de cette liste : on repart du premier
end

local function LabelOf(v)
    if v == true then return 'LLM' end
    for _, m in ipairs(Models) do
        if m.id == v then return m.label end
    end
    return tostring(v)   -- chez un client sans models.lua : l'identifiant brut
end

local function Refresh(slotNum, playerInfo)
    local slot = GUI and GUI.slots and GUI.slots[slotNum]
    local box = slot and slot.wafl_llm
    if not box then return end
    if playerInfo and playerInfo.Human == false then
        box:Show()
        local v = playerInfo.WAFL_LLM
        if v == true or (type(v) == 'string' and v ~= '') then
            box:SetText(string.sub(LabelOf(v), 1, 12))
            box:SetColor('ff66ff66')
        else
            box:SetText('llm')
            box:SetColor('ff777777')
        end
    else
        box:Hide()
    end
end

--- Valeur suivante (step = 1) ou precedente (step = -1) du cycle.
local function Cycle(v, step)
    local n = table.getn(Models)
    if n == 0 then   -- pas de liste : simple case a cocher
        if v == true or (type(v) == 'string' and v ~= '') then return '' end
        return true
    end
    local pos = Position(v) + step
    if pos < 0 then pos = n end
    if pos > n then pos = 0 end
    if pos == 0 then return '' end
    return Models[pos].id
end

function CreateSlotsUI(makeLabel)
    OldCreateSlotsUI(makeLabel)
    local UIUtil = import('/lua/ui/uiutil.lua')
    local LayoutHelpers = import('/lua/maui/layouthelpers.lua')
    for i, slot in GUI.slots do
        local row = i
        local box = UIUtil.CreateText(slot, 'llm', 13, 'Arial Gras')
        slot.wafl_llm = box
        slot:AddChild(box)
        LayoutHelpers.AtRightIn(box, slot.name, 22)
        LayoutHelpers.AtVerticalCenterIn(box, slot.name)
        box.HandleEvent = function(self, event)
            if event.Type == 'ButtonPress' then
                local info = gameInfo.PlayerOptions[row]
                if info and info.Human == false and lobbyComm:IsHost() then
                    LoadModels()
                    local step = (event.Modifiers and event.Modifiers.Right) and -1 or 1
                    SetPlayerOption(row, 'WAFL_LLM', Cycle(info.WAFL_LLM, step))
                end
                return true
            end
            return false
        end
        box:Hide()
    end
end

function SetSlotInfo(slotNum, playerInfo)
    OldSetSlotInfo(slotNum, playerInfo)
    Refresh(slotNum, playerInfo)
end
