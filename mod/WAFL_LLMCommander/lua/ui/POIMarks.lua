--------------------------------------------------------------------------------
-- [WAFL] LLM Commander - marqueurs des cibles virtuelles (POI) dessines par l'UI (issue #147).
-- Le sim publie la liste complete d'une armee (Sync.WAFL_POIMarks, { army, items = { {x, z, text} } }) ;
-- l'UI la garde et dessine un texte flottant au-dessus de chaque POI, sans passer par SimPing (limites
-- de 1 ping/s et 15 marqueurs par armee). Visible pour les allies de l'armee et les observateurs.
--------------------------------------------------------------------------------
local Group = import('/lua/maui/group.lua').Group
local UIUtil = import('/lua/ui/uiutil.lua')
local LayoutHelpers = import('/lua/maui/layouthelpers.lua')

local Lists = {}     -- armee -> { { x, z, text, ctrl } }
local Layer = nil
local Pending = false
local LastShown = -1
local EDGE = 24   -- marge (px) des marqueurs colles au bord de la vue

local function Now() return string.format('%.0f', GetGameTimeSeconds()) end

local function Allowed(army)
    local focus = GetFocusArmy()
    return focus == -1 or focus == army or IsAlly(focus, army)
end

local function MakeLabel(parent, text)
    local t = UIUtil.CreateText(parent, '* ' .. text, 12, 'Arial Gras')
    t:DisableHitTest()
    t:SetDropShadow(true)
    t:SetColor('ffffd040')
    t:Hide()
    return t
end

local function EnsureLayer()
    if Layer and not IsDestroyed(Layer) then return Layer end
    local view = import('/lua/ui/game/worldview.lua').viewLeft
    if not view then return nil end
    local layer = Group(view)
    layer.view = view
    layer:DisableHitTest()
    LayoutHelpers.FillParent(layer, view)
    LayoutHelpers.DepthOverParent(layer, view, 4)
    layer:SetNeedsFrameUpdate(true)
    local function Frame(self, delta)
        local w, h = self.view.Width(), self.view.Height()
        local shown = 0
        for army, list in Lists do
            local ok = Allowed(army)
            for _, it in list do
                if it.ctrl then
                    local vis = false
                    if ok then
                        local p = self.view:Project(Vector(it.x, it.y or 0, it.z))
                        local lw, lh = it.ctrl.Width(), it.ctrl.Height()
                        local prefix = '* '
                        local x, y = p.x - 0.5 * lw, p.y - lh
                        -- hors de la vue : le marqueur reste colle au bord, avec une fleche vers le POI
                        if p.x < 0 or p.x > w or p.y < 0 or p.y > h then
                            local dx, dy = p.x - 0.5 * w, p.y - 0.5 * h
                            if math.abs(dx) * h > math.abs(dy) * w then
                                prefix = dx < 0 and '< ' or '> '
                            else
                                prefix = dy < 0 and '^ ' or 'v '
                            end
                            x = math.max(EDGE, math.min(w - lw - EDGE, x))
                            y = math.max(EDGE, math.min(h - lh - EDGE, y))
                        end
                        if prefix ~= it.prefix then
                            it.prefix = prefix
                            it.ctrl:SetText(prefix .. it.text)
                        end
                        it.ctrl.Left:Set(x)
                        it.ctrl.Top:Set(y)
                        vis = true
                    end
                    if vis then it.ctrl:Show(); shown = shown + 1 else it.ctrl:Hide() end
                end
            end
        end
        if shown ~= LastShown then   -- journal sur changement seulement, pas de timer
            LastShown = shown
            LOG('[WAFL LLM] marqueurs POI : ' .. shown .. ' visible(s) a l\'ecran a ' .. Now() .. ' s')
        end
    end
    -- une erreur ici serait rejouee a chaque image (227 000 lignes en 37 min sur 28261098) :
    -- une seule ligne de journal, puis le dessin s'arrete et les controles sont caches
    layer.OnFrame = function(self, delta)
        if self.wafl_dead then return end
        local ok, err = pcall(Frame, self, delta)
        if not ok then
            self.wafl_dead = true
            WARN('[WAFL LLM] marqueurs POI : OnFrame arrete a ' .. string.format('%.0f', GetGameTimeSeconds()) .. ' s : ' .. tostring(err))
            self:Hide()
        end
    end
    Layer = layer
    return layer
end

local function WaitLayer()
    if Pending then return end
    Pending = true
    ForkThread(function()
        for _ = 1, 240 do
            local layer = EnsureLayer()
            if layer then
                LOG('[WAFL LLM] marqueurs POI : couche creee a ' .. Now() .. ' s')
                for _, list in Lists do
                    for _, it in list do
                        if not it.ctrl then it.ctrl = MakeLabel(layer, it.text) end
                    end
                end
                break
            end
            WaitSeconds(0.5)
        end
        Pending = false
    end)
end

local function Clear(list)
    for _, it in list or {} do
        if it.ctrl and not IsDestroyed(it.ctrl) then it.ctrl:Destroy() end
    end
end

--- t = { army, items = { { x, z, text } } } : liste complete des POI d'une armee (vide = tout retirer).
function Set(t)
    if type(t) ~= 'table' or not t.army then return end
    local old = Lists[t.army]
    local n = 0
    local list = {}
    for _, it in t.items or {} do
        table.insert(list, { x = it.x, y = it.y, z = it.z, text = it.text })
        n = n + 1
    end
    LOG('[WAFL LLM] marqueurs POI : armee ' .. tostring(t.army) .. ' recoit ' .. n .. ' (avant ' .. (old and table.getn(old) or 0)
        .. ') a ' .. Now() .. ' s')
    Clear(old)
    Lists[t.army] = list
    local layer = EnsureLayer()
    if layer then
        for _, it in list do it.ctrl = MakeLabel(layer, it.text) end
    else
        WaitLayer()
    end
end
