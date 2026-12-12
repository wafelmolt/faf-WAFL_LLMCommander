--------------------------------------------------------------------------------
-- [WAFL] LLM Commander - partie interface (UI), propre a chaque PC.
-- 1) Loggue chaque message de chat recu (joueurs et IA).
-- 2) Surveille inbox/ : le pont externe y depose bNNNNNN.lua (un lot d'ordres).
--    Chaque lot est envoye a tous les joueurs par SimCallback, donc applique
--    au meme tick partout. Seul le PC qui fait tourner le pont depose des lots.
--------------------------------------------------------------------------------

local Json = import('/mods/WAFL_LLMCommander/lua/Json.lua')

local INBOX = '/mods/WAFL_LLMCommander/inbox/'
local POLL_SECONDS = 0.3     -- verification de l'inbox (une seule lecture de fichier)
local DIAG_SECONDS = 15      -- ligne de diagnostic (fichiers vus par le jeu)
local MAX_ACTIONS = 16
local PROTOCOL = 1

local NextSeq = 1
local SeenIds = {}
local SeenCount = 0

local Active = false   -- vrai seulement dans une vraie partie, chez un joueur

function OnChat(sender, msg)
    -- en replay ou en observateur, rien ne part vers le pont (il appellerait le LLM pour rien)
    if not Active then return end
    if type(msg) ~= 'table' or type(msg.text) ~= 'string' then return end
    if msg.to == 'notify' then return end
    -- un meme message arrive par deux chemins (reseau et sim) : dedoublonner
    if msg.Id then
        if SeenIds[msg.Id] then return end
        SeenIds[msg.Id] = true
        SeenCount = SeenCount + 1
        if SeenCount > 500 then SeenIds = {}; SeenCount = 0 end
    end
    Json.Emit('chat', {
        from = tostring(sender),
        to = msg.to,
        text = msg.text,
        ai = msg.aisender and true or false,
        tick = GameTick(),
    })
end

local function InboxPath(seq)
    return INBOX .. string.format('b%06d.lua', seq)
end

local function ReadBatch(path)
    local env = {}
    local ok, err = pcall(doscript, path, env)
    if not ok then return nil, tostring(err) end
    local b = env.Batch
    if type(b) ~= 'table' or type(b.actions) ~= 'table' then
        return nil, 'Batch absent ou invalide'
    end
    return b, nil
end

-- Copie recursive (profondeur 3 au plus) : seules les tables de chaines / nombres / booleens passent.
-- Avant #151 les champs table etaient jetes, donc `items` de `vmarks` n'arrivait jamais au sim.
local function CleanValue(v, depth)
    local tv = type(v)
    if tv == 'string' or tv == 'number' or tv == 'boolean' then return v end
    if tv ~= 'table' or depth >= 3 then return nil end
    local c = {}
    for k, x in pairs(v) do
        if type(k) == 'string' or type(k) == 'number' then
            local cx = CleanValue(x, depth + 1)
            if cx ~= nil then c[k] = cx end
        end
    end
    return c
end

local function SanitizeActions(actions)
    -- ne transmet que des tables de chaines / nombres / booleens (pas de fonctions)
    local out = {}
    for i = 1, math.min(table.getn(actions), MAX_ACTIONS) do
        local a = actions[i]
        if type(a) == 'table' and type(a.type) == 'string' then
            local c = {}
            for k, v in pairs(a) do
                if type(k) == 'string' then
                    local cv = CleanValue(v, 1)
                    if cv ~= nil then c[k] = cv end
                end
            end
            table.insert(out, c)
        end
    end
    return out
end

local ReadFails = 0
local MAX_READ_TRIES = 3

local function BaseName(f)
    local b = string.gsub(f, '^.*[/\\]', '')
    return string.lower(b)
end

--- Cherche b<seq>.lua dans la liste du repertoire. DiskGetFileInfo ne voit pas
--- les fichiers crees apres le lancement, mais DiskFindFiles si (test du 01/12).
local function FindBatch(seq)
    local want = string.format('b%06d.lua', seq)
    local files = DiskFindFiles(INBOX, '*.lua') or {}
    for _, f in ipairs(files) do
        if BaseName(f) == want then
            if string.find(f, '/', 1, true) then return f end
            return INBOX .. f
        end
    end
    return nil
end

local function Poll()
    local path = FindBatch(NextSeq)
    if not path then return end
    local batch, err = ReadBatch(path)
    local seq = NextSeq
    if not batch then
        -- fichier peut-etre en cours d'ecriture : on reessaie avant d'abandonner
        ReadFails = ReadFails + 1
        Json.Emit('read_err', { seq = seq, err = err, path = path, try = ReadFails })
        if ReadFails < MAX_READ_TRIES then return end
        ReadFails = 0
        NextSeq = NextSeq + 1
        Json.Emit('bad_batch', { seq = seq, err = err, path = path })
        return
    end
    ReadFails = 0
    NextSeq = NextSeq + 1
    SimCallback({ Func = 'WAFL_LLM', Args = { seq = seq, actions = SanitizeActions(batch.actions) } }, false)
    Json.Emit('sent', { seq = seq, tick = GameTick(), next = NextSeq })
end

--- Une verification de l'inbox (exposee pour le banc de test hors jeu).
function PollOnce() return Poll() end

local function Diag()
    local files = DiskFindFiles(INBOX, '*.lua') or {}
    local names = {}
    for i = 1, math.min(table.getn(files), 5) do table.insert(names, tostring(files[i])) end
    Json.Emit('poll', { next = NextSeq, files = table.getn(files), list = table.concat(names, ' '),
        found = FindBatch(NextSeq) or '', tick = GameTick() })
end

local function Run()
    Json.Emit('ui_hello', { proto = PROTOCOL, next = NextSeq, focus = GetFocusArmy(),
        observer_host = (GetFocusArmy() == -1) or nil })
    local sinceDiag = 0
    while true do
        WaitSeconds(POLL_SECONDS)
        local ok, err = pcall(Poll)
        if not ok then Json.Emit('err', { where = 'poll', msg = tostring(err) }) end
        sinceDiag = sinceDiag + POLL_SECONDS
        if sinceDiag >= DIAG_SECONDS then
            sinceDiag = 0
            pcall(Diag)
        end
    end
end

--- Suite du choix du joueur (fenetre de collecte des donnees).
function Consented(ok)
    if not ok then
        -- si ce PC heberge le pont, il reste inactif : aucun message ni lot ne passe
        Json.Emit('ui_hello', { proto = PROTOCOL, refused = true, focus = GetFocusArmy() })
        return
    end
    Active = true
    ForkThread(Run)
end

function Start(isReplay)
    if isReplay or SessionIsReplay() then return end
    -- un observateur n'a pas d'armee : il n'heberge le pont que si l'option de lobby
    -- experimentale WAFL_LLM_ObserverHost est « on » (le moteur livre-t-il son SimCallback au sim ?
    -- a verifier en jeu : le sim repond par un ack, ou rien). Pas de fenetre de consentement :
    -- aucune donnee de joueur n'est la, et ceux des autres ont leur propre fenetre.
    if GetFocusArmy() == -1 then
        local o = SessionGetScenarioInfo and SessionGetScenarioInfo().Options
        if o and o.WAFL_LLM_ObserverHost == 'on' then
            Active = true
            ForkThread(function()
                while GameTick() < 1 do WaitSeconds(0.2) end
                Run()
            end)
        else
            Json.Emit('ui_hello', { proto = PROTOCOL, observer = true })
        end
        return
    end
    -- rien ne part vers le pont avant le choix du joueur (fenetre de collecte des donnees)
    ForkThread(function()
        while GameTick() < 1 do WaitSeconds(0.2) end
        import('/mods/WAFL_LLMCommander/lua/ui/Consent.lua').Ask(Consented)
    end)
end
