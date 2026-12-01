--------------------------------------------------------------------------------
-- [WAFL] LLM Bridge - partie interface (UI), propre a chaque PC.
-- 1) Loggue chaque message de chat recu (joueurs et IA).
-- 2) Surveille inbox/ : le pont externe y depose bNNNNNN.lua (un lot d'ordres).
--    Chaque lot est envoye a tous les joueurs par SimCallback, donc applique
--    au meme tick partout. Seul le PC qui fait tourner le pont depose des lots.
--------------------------------------------------------------------------------

local Json = import('/mods/WAFL_LLMBridge/lua/Json.lua')

local INBOX = '/mods/WAFL_LLMBridge/inbox/'
local POLL_SECONDS = 0.5     -- verification de l'inbox (une seule lecture de fichier)
local DIAG_SECONDS = 15      -- ligne de diagnostic (fichiers vus par le jeu)
local MAX_ACTIONS = 16
local PROTOCOL = 1

local NextSeq = 1
local SeenIds = {}
local SeenCount = 0

function OnChat(sender, msg)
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

local function SanitizeActions(actions)
    -- ne transmet que des tables de chaines / nombres / booleens (pas de fonctions)
    local out = {}
    for i = 1, math.min(table.getn(actions), MAX_ACTIONS) do
        local a = actions[i]
        if type(a) == 'table' and type(a.type) == 'string' then
            local c = {}
            for k, v in pairs(a) do
                local tv = type(v)
                if type(k) == 'string' and (tv == 'string' or tv == 'number' or tv == 'boolean') then
                    c[k] = v
                end
            end
            table.insert(out, c)
        end
    end
    return out
end

local function Poll()
    local path = InboxPath(NextSeq)
    if not DiskGetFileInfo(path) then return end
    local batch, err = ReadBatch(path)
    local seq = NextSeq
    NextSeq = NextSeq + 1
    if not batch then
        Json.Emit('bad_batch', { seq = seq, err = err })
        return
    end
    SimCallback({ Func = 'WAFL_LLM', Args = { seq = seq, actions = SanitizeActions(batch.actions) } }, false)
    Json.Emit('sent', { seq = seq, tick = GameTick(), next = NextSeq })
end

--- Une verification de l'inbox (exposee pour le banc de test hors jeu).
function PollOnce() return Poll() end

local function Diag()
    local files = DiskFindFiles(INBOX, '*.lua') or {}
    Json.Emit('poll', { next = NextSeq, files = table.getn(files), tick = GameTick() })
end

local function Run()
    Json.Emit('ui_hello', { proto = PROTOCOL, next = NextSeq, focus = GetFocusArmy() })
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

function Start(isReplay)
    if isReplay or SessionIsReplay() then return end
    -- un observateur ne peut pas envoyer d'ordres au sim
    if GetFocusArmy() == -1 then
        Json.Emit('ui_hello', { proto = PROTOCOL, observer = true })
        return
    end
    ForkThread(Run)
end
