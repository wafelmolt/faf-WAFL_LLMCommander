--------------------------------------------------------------------------------
-- [WAFL] LLM Commander - etiquette flottante au-dessus de l'ACU d'une IA pilotee :
-- icone du fournisseur + nom lisible du modele. Le sim envoie l'identifiant de l'ACU
-- (Sync.WAFL_ModelTags) ; l'UI ne dessine que les ACU que le joueur voit (GetUnitById).
-- Le pseudo de l'IA n'est jamais modifie.
--------------------------------------------------------------------------------
local Group = import('/lua/maui/group.lua').Group
local Bitmap = import('/lua/maui/bitmap.lua').Bitmap
local UIUtil = import('/lua/ui/uiutil.lua')
local LayoutHelpers = import('/lua/maui/layouthelpers.lua')

local ICON_DIR = '/mods/WAFL_LLMCommander/textures/llm/'
local ICON = 16
local LIFT = 4   -- hauteur de l'etiquette au-dessus de la position de l'ACU (unites du monde)

local Tags = {}      -- id d'entite -> { label, icon, ctrl }
local Layer = nil    -- groupe plein ecran de la vue de gauche

local function MakeLabel(parent, t)
    local g = Group(parent)
    g:DisableHitTest()
    local icon = Bitmap(g, ICON_DIR .. (t.icon or 'generic') .. '.dds')
    icon:DisableHitTest()
    icon.Width:Set(ICON)
    icon.Height:Set(ICON)
    LayoutHelpers.AtLeftTopIn(icon, g, 0, 0)
    local text = UIUtil.CreateText(g, t.label or '?', 12, 'Arial Gras')
    text:DisableHitTest()
    text:SetDropShadow(true)
    LayoutHelpers.RightOf(text, icon, 3)
    LayoutHelpers.AtVerticalCenterIn(text, icon)
    g.Height:Set(ICON)
    g.Width:Set(function() return ICON + 3 + text.Width() end)
    g:Hide()
    return g
end

local function EnsureLayer()
    if Layer and not IsDestroyed(Layer) then return Layer end
    local view = import('/lua/ui/game/worldview.lua').viewLeft
    if not view then return nil end
    local layer = Group(view)
    layer.view = view
    layer:DisableHitTest()
    LayoutHelpers.FillParent(layer, view)
    LayoutHelpers.DepthOverParent(layer, view, 5)
    layer:SetNeedsFrameUpdate(true)
    layer.OnFrame = function(self, delta)
        if not self.wafl_frame then self.wafl_frame = true; LOG('[WAFL LLM] etiquettes ACU : OnFrame actif') end
        for id, t in Tags do
            local unit = GetUnitById(id)
            local shown = false
            if unit and not unit:IsDead() then
                local pos = unit:GetPosition()
                if pos then
                    if not t.ctrl then
                        t.ctrl = MakeLabel(self, t)
                        LOG('[WAFL LLM] etiquettes ACU : ACU ' .. tostring(id) .. ' visible, etiquette dessinee')
                    end
                    local p = self.view:Project(Vector(pos[1], pos[2] + LIFT, pos[3]))
                    t.ctrl.Left:Set(p.x - 0.5 * t.ctrl.Width())
                    t.ctrl.Top:Set(p.y - t.ctrl.Height())
                    shown = true
                end
            end
            if t.ctrl then
                if shown then t.ctrl:Show() else t.ctrl:Hide() end
            end
        end
    end
    Layer = layer
    return layer
end


--- Diagnostic (12 releves toutes les 10 s) : GetUnitById voit-il l'ACU, ou est-il ?
local function Probe()
    ForkThread(function()
        for n = 1, 12 do
            WaitSeconds(10)
            for id, t in Tags do
                local unit = GetUnitById(id)
                local info = 'inconnu'
                if unit then
                    local pos = unit:GetPosition()
                    info = 'vu, pos ' .. (pos and (math.floor(pos[1]) .. ',' .. math.floor(pos[3])) or 'nil')
                        .. (unit:IsDead() and ', mort' or '')
                end
                LOG('[WAFL LLM] etiquettes ACU : sonde ' .. n .. ' ' .. tostring(t.label) .. ' (' .. tostring(id) .. ') ' .. info
                    .. ', etiquette ' .. (t.ctrl and 'creee' or 'absente'))
            end
        end
    end)
end

local Pending = false
local Probing = false

--- Le mod se charge avant la creation de la vue du monde : on reessaie jusqu'a ce qu'elle existe.
local function WaitLayer()
    if Pending then return end
    Pending = true
    ForkThread(function()
        for _ = 1, 240 do   -- 2 minutes au plus
            if EnsureLayer() then
                LOG('[WAFL LLM] etiquettes ACU : couche creee')
                break
            end
            WaitSeconds(0.5)
        end
        Pending = false
    end)
end

--- t = { army, id, label, icon } : un ACU a etiqueter.
function Add(t)
    if type(t) ~= 'table' or not t.id then return end
    local old = Tags[t.id]
    if old and old.ctrl and not IsDestroyed(old.ctrl) then old.ctrl:Destroy() end
    Tags[t.id] = { label = t.label, icon = t.icon }
    LOG('[WAFL LLM] etiquettes ACU : ' .. tostring(t.label) .. ' sur ' .. tostring(t.id))
    if not EnsureLayer() then WaitLayer() end
    if not Probing then Probing = true; Probe() end
end
