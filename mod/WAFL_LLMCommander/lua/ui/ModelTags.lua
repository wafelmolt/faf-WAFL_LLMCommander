--------------------------------------------------------------------------------
-- [WAFL] LLM Commander - etiquette flottante au-dessus de l'ACU d'une IA pilotee :
-- icone du fournisseur + nom lisible du modele. Le sim envoie l'identifiant de l'ACU
-- (Sync.WAFL_ModelTags) avec son point d'apparition. L'etiquette est posee des le debut sur ce point (connu
-- de tous), suit l'ACU tant que le joueur le voit (GetUnitById), puis reste, attenuee, a la derniere position vue.
-- Jamais de position d'un ACU non vu : pas de fuite de renseignement.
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

--- Couleur du nom : vert = allie du joueur, rouge = ennemi ; blanc pour un observateur ou en cas d'echec.
local function SideColor(army)
    local focus = GetFocusArmy()
    if not army or not focus or focus < 0 then return 'ffffffff' end
    local ok, ally = pcall(IsAlly, focus, army)
    if not ok then return 'ffffffff' end
    return ally and 'ff66ff66' or 'ffff5555'
end

local function MakeLabel(parent, t)
    local g = Group(parent)
    g:DisableHitTest()
    local icon = Bitmap(g, ICON_DIR .. (t.icon or 'generic') .. '.dds')
    icon:DisableHitTest()
    icon.Width:Set(ICON)
    icon.Height:Set(ICON)
    LayoutHelpers.AtLeftTopIn(icon, g, 0, 0)
    local text = UIUtil.CreateText(g, t.label or '?', 12, 'Arial Gras')
    text:SetColor(SideColor(t.army))
    text:DisableHitTest()
    text:SetDropShadow(true)
    LayoutHelpers.RightOf(text, icon, 3)
    LayoutHelpers.AtVerticalCenterIn(text, icon)
    g.Height:Set(ICON)
    g.Width:Set(function() return ICON + 3 + text.Width() end)
    g:Hide()
    return g
end

-- un ACU a la limite de la vue clignote : le meme etat au meme endroit revient des dizaines de fois (28268515).
-- On ne journalise un etat que si son texte differe de la derniere ligne du meme etat.
local function Edge(t, state, text)
    t.logged = t.logged or {}
    if t.logged[state] == text then return end
    t.logged[state] = text
    LOG(text)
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
    local function Frame(self, delta)
        if not self.wafl_frame then self.wafl_frame = true; LOG('[WAFL LLM] etiquettes ACU : OnFrame actif') end
        for id, t in Tags do
            -- position : l'ACU quand le joueur le voit, sinon la derniere position vue, sinon le point
            -- d'apparition (connu de tous au debut de la partie). Attenue quand elle n'est plus a jour.
            local pos, live = nil, false
            local unit = GetUnitById(id)
            if unit and not unit:IsDead() then
                pos = unit:GetPosition()
                if pos then t.last = { pos[1], pos[2], pos[3] }; live = true end
            end
            if not live and t.simSeen and t.target then   -- vu d'apres le sim : releves a 1 s, on lisse
                local now = GetGameTimeSeconds()
                local ahead = now - t.targetAt
                if ahead > 1.2 then ahead = 1.2 end   -- on extrapole au plus 1,2 s apres le dernier releve
                local vx, vz = t.vel and t.vel[1] or 0, t.vel and t.vel[2] or 0
                local dx, dz = t.target[1] + vx * ahead, t.target[3] + vz * ahead
                local sh = t.shown
                if not sh or math.abs(dx - sh[1]) + math.abs(dz - sh[3]) > 60 then   -- premier releve ou saut : pas de glissement
                    sh = { dx, t.target[2], dz }
                else
                    local k = delta * 10
                    if k > 1 then k = 1 end
                    sh = { sh[1] + (dx - sh[1]) * k, t.target[2], sh[3] + (dz - sh[3]) * k }
                end
                t.shown = sh
                t.last = sh
                pos, live = sh, true
            end
            pos = pos or t.last or t.spawn
            if pos then
                if not t.ctrl then
                    t.ctrl = MakeLabel(self, t)
                    LOG('[WAFL LLM] etiquettes ACU : etiquette de ' .. tostring(id) .. ' dessinee (' .. (live and 'vu' or 'point connu') .. ')')
                end
                local p = self.view:Project(Vector(pos[1], pos[2] + LIFT, pos[3]))
                t.ctrl.Left:Set(p.x - 0.5 * t.ctrl.Width())
                t.ctrl.Top:Set(p.y - t.ctrl.Height())
                if t.live ~= live then
                    -- une ligne par changement d'etat (vu <-> perdu), pas par image : sert a savoir si l'ACU est jamais vu
                    Edge(t, live and 'vu' or 'perdu', '[WAFL LLM] etiquettes ACU : ' .. tostring(id) .. (live and ' vu' or ' perdu') .. ' en '
                        .. math.floor(pos[1]) .. ',' .. math.floor(pos[3]) .. (t.spawn and (' (apparition '
                        .. math.floor(t.spawn[1]) .. ',' .. math.floor(t.spawn[3]) .. ')') or ''))
                    t.live = live
                    t.ctrl:SetAlpha(live and 1 or 0.55, true)
                end
                t.ctrl:Show()
            end
        end
    end
    -- une erreur ici serait rejouee a chaque image (227 000 lignes en 37 min sur 28261098) :
    -- une seule ligne de journal, puis le dessin s'arrete et les controles sont caches
    layer.OnFrame = function(self, delta)
        if self.wafl_dead then return end
        local ok, err = pcall(Frame, self, delta)
        if not ok then
            self.wafl_dead = true
            WARN('[WAFL LLM] etiquettes ACU : OnFrame arrete a ' .. string.format('%.0f', GetGameTimeSeconds()) .. ' s : ' .. tostring(err))
            self:Hide()
        end
    end
    Layer = layer
    return layer
end


local Pending = false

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

--- e = { id, a = armee destinataire, seen, x, y, z } : etat « vu maintenant » d'un ACU envoye par le sim ;
--- ignore si ce n'est pas pour l'armee de ce client. seen = false : l'ACU n'est plus vu, on garde la derniere position.
function Pos(e)
    local t = type(e) == 'table' and Tags[e.id]
    if not t or e.a ~= GetFocusArmy() then return end
    if e.seen and e.x and e.z then
        local now = GetGameTimeSeconds()
        if t.simSeen and t.target and now > t.targetAt then   -- vitesse entre deux releves consecutifs, bornee
            local dt = now - t.targetAt
            local vx, vz = (e.x - t.target[1]) / dt, (e.z - t.target[3]) / dt
            local sp = math.abs(vx) + math.abs(vz)
            if sp > 12 then vx, vz = vx * 12 / sp, vz * 12 / sp end
            t.vel = { vx, vz }
        else
            t.vel = nil
        end
        t.target, t.targetAt = { e.x, e.y or 0, e.z }, now
        t.last = t.target
    else
        t.vel = nil
        t.shown = nil
    end
    local seen = e.seen and true or false
    if t.simSeen ~= seen then
        t.simSeen = seen
        local x, z = t.last and t.last[1] or 0, t.last and t.last[3] or 0
        Edge(t, seen and 'simvu' or 'simperdu', '[WAFL LLM] etiquettes ACU : ' .. tostring(e.id) .. (seen and ' vu par le sim' or ' plus vu par le sim')
            .. ' en ' .. math.floor(x) .. ',' .. math.floor(z))
    end
end

--- t = { army, id, label, icon, x, y, z (point d'apparition) } : un ACU a etiqueter.
function Add(t)
    if type(t) ~= 'table' or not t.id then return end
    local old = Tags[t.id]
    if old and old.ctrl and not IsDestroyed(old.ctrl) then old.ctrl:Destroy() end
    Tags[t.id] = { army = t.army, label = t.label, icon = t.icon, spawn = (t.x and t.z) and { t.x, t.y or 0, t.z } or nil }
    LOG('[WAFL LLM] etiquettes ACU : ' .. tostring(t.label) .. ' sur ' .. tostring(t.id))
    if not EnsureLayer() then WaitLayer() end
end
