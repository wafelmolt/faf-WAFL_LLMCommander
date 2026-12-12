-- Colonne « LLM » par slot IA du lobby : l'hote choisit, par clic, le modele qui pilote l'IA
-- (clic gauche : suivant, clic droit : precedent ; le cycle commence par « aucun »).
-- Cle d'option de joueur WAFL_LLM : '' = aucun, sinon identifiant de modele (true = ancienne case
-- cochee, lue comme le modele par defaut). Diffusee par SetPlayerOption comme les autres options
-- de joueur, donc presente dans ScenarioInfo.ArmySetup. Utilisee quand l'option de lobby
-- « IA pilotees » = slots (voir LLMSim.lua, TalksToHumans). Sans effet sur les autres modes.
-- La liste des modeles vient de inbox/models.lua, ecrit par le pont au demarrage ; sans ce fichier,
-- la colonne reste une case a cocher.
--
-- La cle WAFL_LLM doit exister dans PlayerData (voir PatchPlayerData).
--
-- POURQUOI PAS UN HOOK de lobby.lua : (1) le jeu n'applique pas les hooks du lobby pour ce mod
-- (test du 10/12, game_28250025) ; (2) GUI, gameInfo et lobbyComm sont des locales du lobby.lua, donc
-- invisibles pour un hook. Seul code de mod qui tourne dans le lobby : lua/AI/LobbyOptions/lobbyoptions.lua,
-- charge pendant l'import de lobby.lua. Il appelle Install() ci-dessous, qui
--   1) remplace la classe ColumnLayout (les slots en sont des instances, creees dans l'ordre : l'en-tete,
--      puis les slots 1..N, tous avec la meme table de positions) pour les retrouver ;
--   2) remplace SetSlotInfo du module lobby.lua (global du module) au premier ColumnLayout cree.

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


local Groups = {}      -- ColumnLayout du lobby courant : [1] = en-tete, [i + 1] = slot i
local GroupsKey = nil  -- table de positions du lobby courant (nouvelle table = nouveau lobby)
local Info = {}        -- slot -> dernier playerInfo vu par SetSlotInfo
local Lobby = nil      -- module lobby.lua

local function Build(slot, row)
    local UIUtil = import('/lua/ui/uiutil.lua')
    local LayoutHelpers = import('/lua/maui/layouthelpers.lua')
    local Bitmap = import('/lua/maui/bitmap.lua').Bitmap
    local box = UIUtil.CreateText(slot, 'llm', 13, 'Arial Gras')
    slot.wafl_llm = box
    -- pas de slot:AddChild : un slot est un ColumnLayout, AddChild y creerait une colonne
    LayoutHelpers.AtRightIn(box, slot.name, 22)
    LayoutHelpers.AtVerticalCenterIn(box, slot.name)
    LayoutHelpers.DepthOverParent(box, slot, 50)
    box.HandleEvent = function(self, event)
        if event.Type == 'ButtonPress' then
            local info = Info[row]
            if info and info.Human == false then
                LoadModels()
                local mods = event.Modifiers or {}
                local _, cur = pcall(function() return info.WAFL_LLM end)
                local new = Cycle(cur, mods.Right and -1 or 1)
                if mods.Shift then   -- Maj+clic : meme choix pour toutes les IA
                    for i, other in pairs(Info) do
                        if other.Human == false then Lobby.SetPlayerOption(i, 'WAFL_LLM', new) end
                    end
                else
                    Lobby.SetPlayerOption(row, 'WAFL_LLM', new)
                end
            end
            return true
        end
        return false
    end
    import('/lua/ui/game/tooltip.lua').AddControlTooltipManual(box, 'LLM Commander',
        'Clic gauche : modele suivant. Clic droit : precedent. Maj + clic : meme choix pour toutes les IA. Le cycle commence par aucun.')
    local icon = Bitmap(slot)   -- icone du fournisseur, a gauche du texte
    slot.wafl_llm_icon = icon
    LayoutHelpers.DepthOverParent(icon, slot, 50)
    icon.Width:Set(16)
    icon.Height:Set(16)
    LayoutHelpers.LeftOf(icon, box, 3)
    LayoutHelpers.AtVerticalCenterIn(icon, box)
    icon:Hide()
    return box
end

--- Bouton « LLM » de l'en-tete : ouvre la fenetre de choix groupe (LobbyModal.lua).
local function BuildHeader(refSlot)
    local header = Groups[1]
    if not header or header.wafl_llm_btn or not refSlot or not refSlot.name then return end
    local UIUtil = import('/lua/ui/uiutil.lua')
    local LayoutHelpers = import('/lua/maui/layouthelpers.lua')
    local btn = UIUtil.CreateText(header, 'LLM', 14, 'Arial Gras')
    header.wafl_llm_btn = btn
    btn:SetColor('ffffcc33')
    LayoutHelpers.AtRightIn(btn, refSlot.name, 22)
    LayoutHelpers.AtVerticalCenterIn(btn, header)
    LayoutHelpers.DepthOverParent(btn, header, 50)
    btn.HandleEvent = function(self, event)
        if event.Type == 'ButtonPress' then
            LoadModels()
            local ok, err = pcall(function()
                import('/mods/WAFL_LLMCommander/lua/ui/LobbyModal.lua').Open(Info, Models,
                    function(slot, v) Lobby.SetPlayerOption(slot, 'WAFL_LLM', v) end)
            end)
            if not ok then WARN('WAFL_LLM lobby (fenetre) : ' .. tostring(err)) end
            return true
        end
        return false
    end
    import('/lua/ui/game/tooltip.lua').AddControlTooltipManual(btn, 'LLM Commander',
        'Choisir le modele de plusieurs IA a la fois : cibles, modeles, alterner.')
end

local function Refresh(slotNum, playerInfo)
    Info[slotNum] = playerInfo
    local slot = Groups[slotNum + 1]
    BuildHeader(slot)
    if not slot or not slot.name then return end
    LoadModels()
    local box = slot.wafl_llm or Build(slot, slotNum)
    local icon = slot.wafl_llm_icon
    if playerInfo and playerInfo.Human == false then
        box:Show()
        local _, v = pcall(function() return playerInfo.WAFL_LLM end)   -- table surveillee : cle inconnue = erreur
        if v == true or (type(v) == 'string' and v ~= '') then
            box:SetText(string.sub(LabelOf(v), 1, 14))
            box:SetColor('ff66ff66')
            local path = IconOf(v)
            if path then icon:SetTexture(path); icon:Show() else icon:Hide() end
        else
            box:SetText('llm')
            box:SetColor('ff777777')
            icon:Hide()
        end
    else
        box:Hide()
        icon:Hide()
    end
end

local function PatchLobby()
    if Lobby then return end
    Lobby = import('/lua/ui/lobby/lobby.lua')
    local Old = Lobby.SetSlotInfo
    Lobby.SetSlotInfo = function(slotNum, playerInfo)
        Old(slotNum, playerInfo)
        local ok, err = pcall(Refresh, slotNum, playerInfo)
        if not ok then WARN('WAFL_LLM lobby: ' .. tostring(err)) end
    end
    -- slot vide ou ferme : le lobby appelle ClearSlotInfo, pas SetSlotInfo
    local OldClear = Lobby.ClearSlotInfo
    Lobby.ClearSlotInfo = function(slotIndex)
        OldClear(slotIndex)
        local ok, err = pcall(Refresh, slotIndex, nil)
        if not ok then WARN('WAFL_LLM lobby: ' .. tostring(err)) end
    end
    LOG('WAFL_LLM lobby: SetSlotInfo et ClearSlotInfo remplaces')
end

--- PlayerData (donnees d'un joueur du lobby) est une WatchedValueTable : seules les cles de sa table par
--- defaut existent, lire ou ecrire une autre cle est une erreur. On ajoute WAFL_LLM a la table donnee
--- a __init (modification sur place de la classe : lobby.lua en garde une copie locale du nom).
local function PatchPlayerData()
    local PD = import('/lua/ui/lobby/data/playerdata.lua').PlayerData
    local OldInit = PD.__init
    PD.__init = function(self, mapping)
        mapping = mapping or {}
        if mapping.WAFL_LLM == nil then mapping.WAFL_LLM = '' end
        OldInit(self, mapping)
    end
    LOG('WAFL_LLM lobby: PlayerData remplace')
end

function Install()
    PatchPlayerData()
    local CL = import('/lua/ui/controls/columnlayout.lua')
    local Orig = CL.ColumnLayout
    CL.ColumnLayout = ClassUI(Orig) {
        __init = function(self, parent, positions, widths)
            Orig.__init(self, parent, positions, widths)
            if positions ~= GroupsKey then
                GroupsKey = positions
                Groups = {}
                Info = {}
            end
            table.insert(Groups, self)
            if table.getn(Groups) == 1 then
                local ok, err = pcall(PatchLobby)
                if not ok then WARN('WAFL_LLM lobby: ' .. tostring(err)) end
            end
        end,
    }
    LOG('WAFL_LLM lobby: ColumnLayout remplace')
end
