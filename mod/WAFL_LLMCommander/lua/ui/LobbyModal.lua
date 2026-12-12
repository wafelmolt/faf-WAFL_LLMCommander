-- Fenetre « LLM » du lobby : choisit en une fois le modele de plusieurs IA.
-- Ouverte par le bouton « LLM » de l'en-tete de la colonne (voir LobbyColumn.lua), qui reste la vue
-- de detail (un clic par slot). Ecrit l'option de joueur WAFL_LLM, comme la colonne.
--
-- 1) Cibles : toutes les IA, IA alliees des humains, IA ennemies des humains, une equipe (1..8).
-- 2) Modeles : « aucun » (retire le LLM) et ceux du pool (inbox/models.lua), plusieurs cochables.
-- 3) « Alterner » : les IA ciblees (dans l'ordre des slots) recoivent a tour de role les modeles
--    coches ; sans alterner, tout le monde recoit le premier modele coche.
-- Les equipes du lobby : option de joueur Team, 1 = pas d'equipe, n = equipe n - 1.

local Group = import('/lua/maui/group.lua').Group
local UIUtil = import('/lua/ui/uiutil.lua')
local LayoutHelpers = import('/lua/maui/layouthelpers.lua')

local GREEN, GREY, WHITE = 'ff66ff66', 'ff999999', 'ffffffff'
local NONE = '\n'   -- repere interne de « aucun » (jamais une valeur de modele)

local function TeamOf(info)
    local ok, t = pcall(function() return info.Team end)
    if ok and type(t) == 'number' then return t end
    return 1
end

--- Slots IA (tries) et equipes des humains ; info = table slot -> playerInfo du lobby.
local function Scan(info)
    local ais, humanTeams, aiTeams = {}, {}, {}
    for slot, p in pairs(info) do
        if p and p.Human == false then
            table.insert(ais, slot)
            local t = TeamOf(p)
            if t > 1 then aiTeams[t - 1] = true end
        elseif p and p.Human == true then
            local t = TeamOf(p)
            if t > 1 then humanTeams[t] = true end
        end
    end
    table.sort(ais)
    return ais, humanTeams, aiTeams
end

--- Slots vises par la cible : { kind = 'all' | 'ally' | 'enemy' | 'team', n = numero d'equipe }.
local function Targets(info, target)
    local ais, humanTeams = Scan(info)
    local out = {}
    for _, slot in ipairs(ais) do
        local t = TeamOf(info[slot])
        local ally = t > 1 and humanTeams[t] == true
        if target.kind == 'all'
            or (target.kind == 'ally' and ally)
            or (target.kind == 'enemy' and not ally)
            or (target.kind == 'team' and t == target.n + 1) then
            table.insert(out, slot)
        end
    end
    return out
end

--- Modeles a repartir : liste de valeurs WAFL_LLM ('' = aucun), selon les cases cochees.
local function Chosen(models, checked, alternate)
    local vals = {}
    if checked[NONE] then table.insert(vals, '') end
    for _, m in ipairs(models) do
        if checked[m.id] then table.insert(vals, m.id) end
    end
    if not alternate and table.getn(vals) > 1 then vals = { vals[1] } end
    return vals
end

--- info : slot -> playerInfo ; models : { { id =, label = } } ; setOption(slot, value).
function Open(info, models, setOption)
    local ais, _, aiTeams = Scan(info)
    if table.getn(ais) == 0 then return end
    local Popup = import('/lua/ui/controls/popups/popup.lua').Popup

    local W = 440
    local content = Group(GetFrame(0))
    content.Width:Set(W)
    local popup
    local y = 12

    local function Label(text, size, x, yy, color)
        local t = UIUtil.CreateText(content, text, size, 'Arial Gras')
        t:SetColor(color or WHITE)
        LayoutHelpers.AtLeftTopIn(t, content, x, yy)
        return t
    end

    Label('LLM Commander', 17, 12, y)
    y = y + 30

    local target = { kind = 'all', n = 0 }
    local checked = {}
    local alternate = false
    local summary

    local function Summary()
        local slots = Targets(info, target)
        local vals = Chosen(models, checked, alternate)
        if table.getn(slots) == 0 then
            summary:SetText('Aucune IA ne correspond a cette cible.')
        elseif table.getn(vals) == 0 then
            summary:SetText(table.getn(slots) .. ' IA ciblee(s) : coche au moins un modele.')
        else
            summary:SetText(table.getn(slots) .. ' IA ciblee(s), ' .. table.getn(vals) .. ' modele(s) a repartir.')
        end
    end

    -- Cibles : une seule active
    Label('Cibles', 14, 12, y, GREY)
    y = y + 22
    local targetRows = {}
    local function AddTarget(text, kind, n, x, yy)
        local t = Label(text, 13, x, yy, GREY)
        t.kind, t.n = kind, n
        t.HandleEvent = function(self, event)
            if event.Type == 'ButtonPress' then
                target = { kind = kind, n = n }
                for _, o in ipairs(targetRows) do
                    o:SetColor((o.kind == kind and o.n == n) and GREEN or GREY)
                end
                Summary()
                return true
            end
            return false
        end
        table.insert(targetRows, t)
        return t
    end
    AddTarget('Toutes les IA', 'all', 0, 24, y)
    AddTarget('Alliees des humains', 'ally', 0, 164, y)
    AddTarget('Ennemies des humains', 'enemy', 0, 300, y)
    y = y + 22
    local x = 24
    for n = 1, 8 do
        if aiTeams[n] then
            AddTarget('Equipe ' .. n, 'team', n, x, y)
            x = x + 90
        end
    end
    if x > 24 then y = y + 22 end
    for _, o in ipairs(targetRows) do o:SetColor(o.kind == 'all' and GREEN or GREY) end
    y = y + 8

    -- Modeles : plusieurs cochables
    Label('Modeles (clic pour cocher)', 14, 12, y, GREY)
    y = y + 22
    local modelRows = {}
    local function AddModel(text, id)
        local t = Label(text, 13, 24, y, GREY)
        t.HandleEvent = function(self, event)
            if event.Type == 'ButtonPress' then
                checked[id] = not checked[id] or nil
                self:SetColor(checked[id] and GREEN or GREY)
                Summary()
                return true
            end
            return false
        end
        table.insert(modelRows, t)
        y = y + 20
    end
    AddModel('Aucun (retire le LLM)', NONE)
    for _, m in ipairs(models) do AddModel(m.label, m.id) end
    y = y + 8

    local alt = Label('Alterner les modeles coches entre les IA : non', 13, 12, y, GREY)
    alt.HandleEvent = function(self, event)
        if event.Type == 'ButtonPress' then
            alternate = not alternate
            self:SetText('Alterner les modeles coches entre les IA : ' .. (alternate and 'oui' or 'non'))
            self:SetColor(alternate and GREEN or GREY)
            Summary()
            return true
        end
        return false
    end
    y = y + 28

    summary = Label('', 13, 12, y, WHITE)
    y = y + 30

    local apply = UIUtil.CreateButtonWithDropshadow(content, '/BUTTON/medium/', 'Appliquer')
    LayoutHelpers.AtRightIn(apply, content, 150)
    LayoutHelpers.AtTopIn(apply, content, y)
    apply.OnClick = function(self)
        local slots = Targets(info, target)
        local vals = Chosen(models, checked, alternate)
        local nv = table.getn(vals)
        if nv > 0 then
            for i, slot in ipairs(slots) do
                local idx = i - 1
                while idx >= nv do idx = idx - nv end   -- Lua 5.0 : pas d'operateur %
                setOption(slot, vals[idx + 1])
            end
        end
        popup:Close()
    end
    local close = UIUtil.CreateButtonWithDropshadow(content, '/BUTTON/medium/', 'Fermer')
    LayoutHelpers.AtRightIn(close, content, -10)
    LayoutHelpers.AtTopIn(close, content, y)
    close.OnClick = function(self) popup:Close() end
    y = y + 50

    content.Height:Set(y)
    Summary()
    popup = Popup(GetFrame(0), content)
end
