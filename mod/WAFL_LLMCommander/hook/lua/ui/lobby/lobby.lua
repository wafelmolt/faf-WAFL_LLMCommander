-- Colonne « LLM » par slot IA du lobby : l'hote choisit, par clic, le modele qui pilote l'IA
-- (clic gauche : suivant, clic droit : precedent ; le cycle commence par « aucun »).
-- Cle d'option de joueur WAFL_LLM : '' = aucun, sinon identifiant de modele (true = ancienne case
-- cochee, lue comme le modele par defaut). Diffusee par SetPlayerOption comme les autres options
-- de joueur, donc presente dans ScenarioInfo.ArmySetup. Utilisee quand l'option de lobby
-- « IA pilotees » = slots (voir LLMSim.lua, TalksToHumans). Sans effet sur les autres modes.
-- La liste des modeles vient de inbox/models.lua, ecrit par le pont au demarrage (il tourne avant
-- le lobby) ; sans ce fichier, la colonne reste une case a cocher.
LOG('WAFL_LLM lobby: hook charge')
local OldCreateSlotsUI = CreateSlotsUI
local OldSetSlotInfo = SetSlotInfo

local MODELS_DIR = '/mods/WAFL_LLMCommander/inbox/'
local Models = {}   -- { { id =, label =, icon = } }
local Loaded = false   -- models.lua lu une seule fois par lobby

local function LoadModels()
    if Loaded then return end
    Loaded = true
    for _, f in ipairs(DiskFindFiles(MODELS_DIR, 'models.lua') or {}) do
        local env = {}
        local path = string.find(f, '/', 1, true) and f or (MODELS_DIR .. f)
        if pcall(doscript, path, env) and type(env.Models) == 'table' then
            for _, m in ipairs(env.Models) do
                if type(m) == 'table' and type(m.id) == 'string' then
                    table.insert(Models, { id = m.id, label = tostring(m.label or m.id), icon = m.icon })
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

local ICON_DIR = '/mods/WAFL_LLMCommander/textures/llm/'

--- Icone du fournisseur (fichier de textures/llm/) du modele choisi ; nil si inconnue (client sans models.lua).
local function IconOf(v)
    for _, m in ipairs(Models) do
        if m.id == v and type(m.icon) == 'string' then return ICON_DIR .. m.icon .. '.dds' end
    end
    return nil
end

local function Refresh(slotNum, playerInfo)
    LoadModels()
    local slot = GUI and GUI.slots and GUI.slots[slotNum]
    local box = slot and slot.wafl_llm
    if not box then return end
    if playerInfo and playerInfo.Human == false then
        box:Show()
        local v = playerInfo.WAFL_LLM
        if v == true or (type(v) == 'string' and v ~= '') then
            box:SetText(string.sub(LabelOf(v), 1, 12))
            box:SetColor('ff66ff66')
            local icon = IconOf(v)
            if icon then slot.wafl_llm_icon:SetTexture(icon); slot.wafl_llm_icon:Show() else slot.wafl_llm_icon:Hide() end
        else
            box:SetText('llm')
            box:SetColor('ff777777')
            slot.wafl_llm_icon:Hide()
        end
    else
        box:Hide()
        slot.wafl_llm_icon:Hide()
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
    LOG('WAFL_LLM lobby: CreateSlotsUI, GUI=' .. type(GUI) .. ' gameInfo=' .. type(gameInfo) .. ' lobbyComm=' .. type(lobbyComm))
    if type(GUI) ~= 'table' then return end   -- GUI est local au lobby.lua du jeu : inaccessible depuis un hook
    local UIUtil = import('/lua/ui/uiutil.lua')
    local LayoutHelpers = import('/lua/maui/layouthelpers.lua')
    local Bitmap = import('/lua/maui/bitmap.lua').Bitmap
    for i, slot in GUI.slots do
        local row = i
        local box = UIUtil.CreateText(slot, 'llm', 13, 'Arial Gras')
        slot.wafl_llm = box
        -- pas de slot:AddChild : les slots sont des ColumnLayout, AddChild y creerait une colonne
        LayoutHelpers.DepthOverParent(box, slot, 50)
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
        local icon = Bitmap(slot)   -- icone du fournisseur, a gauche du texte
        slot.wafl_llm_icon = icon
        LayoutHelpers.DepthOverParent(icon, slot, 50)
        icon.Width:Set(16)
        icon.Height:Set(16)
        LayoutHelpers.LeftOf(icon, box, 3)
        LayoutHelpers.AtVerticalCenterIn(icon, box)
        icon:Hide()
    end
end

function SetSlotInfo(slotNum, playerInfo)
    OldSetSlotInfo(slotNum, playerInfo)
    Refresh(slotNum, playerInfo)
end
