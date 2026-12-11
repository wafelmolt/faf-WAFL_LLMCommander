--------------------------------------------------------------------------------
-- [WAFL] LLM Commander - encodeur JSON minimal (Lua 5.0, sim et UI).
-- Sert uniquement a ecrire des lignes de log lisibles par le pont externe.
--------------------------------------------------------------------------------

local function EscapeChar(c)
    if c == '"' then return '\\"' end
    if c == '\\' then return '\\\\' end
    if c == '\n' then return '\\n' end
    if c == '\r' then return '\\r' end
    if c == '\t' then return '\\t' end
    return string.format('\\u%04x', string.byte(c))
end

local function EncodeString(s)
    return '"' .. string.gsub(s, '[%c"\\]', EscapeChar) .. '"'
end

local EncodeValue

local function IsArray(t)
    local n = table.getn(t)
    if n == 0 then return next(t) == nil end
    local count = 0
    for _ in pairs(t) do count = count + 1 end
    return count == n
end

EncodeValue = function(v, depth)
    depth = depth or 0
    if depth > 12 then return 'null' end
    local tv = type(v)
    if tv == 'string' then
        return EncodeString(v)
    elseif tv == 'number' then
        if v ~= v or v == 1/0 or v == -1/0 then return 'null' end
        if v == math.floor(v) and math.abs(v) < 1e15 then
            return string.format('%d', v)
        end
        return string.format('%.3f', v)
    elseif tv == 'boolean' then
        return v and 'true' or 'false'
    elseif tv == 'table' then
        local parts = {}
        if IsArray(v) then
            for i = 1, table.getn(v) do
                table.insert(parts, EncodeValue(v[i], depth + 1))
            end
            return '[' .. table.concat(parts, ',') .. ']'
        end
        -- cles triees : sortie identique sur chaque PC (le log n'influe pas
        -- sur le sim, mais autant rester deterministe)
        local keys = {}
        for k in pairs(v) do
            if type(k) == 'string' or type(k) == 'number' then
                table.insert(keys, k)
            end
        end
        table.sort(keys, function(a, b) return tostring(a) < tostring(b) end)
        for _, k in ipairs(keys) do
            table.insert(parts, EncodeString(tostring(k)) .. ':' .. EncodeValue(v[k], depth + 1))
        end
        return '{' .. table.concat(parts, ',') .. '}'
    end
    return 'null'
end

function Encode(v) return EncodeValue(v, 0) end

-- Le LOG du moteur garde en memoire environ 300 octets par caractere de ponctuation ou de classes melangees (bancs 28243455 a
-- 28243636 : 5 fois plus que des lettres seules, qui coutent le moins). Les lignes vers le pont sont donc ecrites en lettres
-- seules : `WAFLLLM Z` + base 52 (a-z A-Z, 3 octets -> 5 lettres, remplissage par des octets nuls a retirer). Voir bridge/src/follow.rs.
local ALPHABET = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz'
local LETTER = {}
for i = 1, 52 do LETTER[i - 1] = string.sub(ALPHABET, i, i) end

---@param raw string
---@return string
function EncodeLetters(raw)
    local len = string.len(raw)
    local out, n = {}, 0
    for i = 1, len, 3 do
        local v = string.byte(raw, i) * 65536 + (string.byte(raw, i + 1) or 0) * 256 + (string.byte(raw, i + 2) or 0)
        local q5 = math.floor(v / 52)
        local d5 = v - q5 * 52
        local q4 = math.floor(q5 / 52)
        local d4 = q5 - q4 * 52
        local q3 = math.floor(q4 / 52)
        local d3 = q4 - q3 * 52
        local q2 = math.floor(q3 / 52)
        local d2 = q3 - q2 * 52
        n = n + 1
        out[n] = LETTER[q2] .. LETTER[d2] .. LETTER[d3] .. LETTER[d4] .. LETTER[d5]
    end
    return table.concat(out)
end

-- ===== Paquets d'etat : deltas + LZ optionnel (issue #76) =====
-- `WAFLLLM Y<type><schema><seq:2 lettres><lettres>` : type F (etat complet) ou D (delta) ; schema R (JSON brut) ou L (LZ77
-- puis base 52) ; seq = numero modulo 2704 (le pont detecte un trou et demande un etat complet). Format : bridge/src/packet.rs.

--- Patch de `old` vers `new` (nil si identiques). Objet : `{['~'] = {cles supprimees}, cle = patch...}` ; liste de meme longueur :
--- `{['~a'] = 1, ['<indice>'] = patch...}` ; tout le reste (scalaire, liste de longueur differente, objet absent avant) est remplace. Le pont applique le patch (apply_patch dans packet.rs).
---@param old any
---@param new any
---@return any
function Diff(old, new)
    local newTab, oldTab = type(new) == 'table', type(old) == 'table'
    if newTab and oldTab and IsArray(new) and IsArray(old) and table.getn(new) == table.getn(old) and table.getn(new) > 0 then
        -- listes de meme longueur : patch element par element, `{['~a'] = 1, ['1'] = patch, ...}`
        local patch, changed = { ['~a'] = 1 }, false
        for i = 1, table.getn(new) do
            local d = Diff(old[i], new[i])
            if d ~= nil then
                patch[tostring(i)] = d
                changed = true
            end
        end
        if not changed then return nil end
        return patch
    end
    if not newTab or IsArray(new) or not oldTab or IsArray(old) then
        if EncodeValue(old, 1) == EncodeValue(new, 1) then return nil end
        return new
    end
    local patch, removed, changed = {}, {}, false
    for k, v in pairs(new) do
        local d = Diff(old[k], v)
        if d ~= nil then
            patch[k] = d
            changed = true
        end
    end
    for k in pairs(old) do
        if new[k] == nil then
            table.insert(removed, k)
            changed = true
        end
    end
    if not changed then return nil end
    patch['~'] = removed
    return patch
end

--- Copie profonde (l'etat envoye sert de reference au delta suivant ; les tables du sim peuvent etre modifiees apres coup).
function Copy(v)
    if type(v) ~= 'table' then return v end
    local c = {}
    for k, x in pairs(v) do c[k] = Copy(x) end
    return c
end

-- LZ77 octet par octet. Jeton < 128 : suivent (jeton + 1) octets litteraux ; jeton >= 128 : copie de (jeton - 125) octets
-- (3 a 130) depuis `decalage` octets en arriere (2 octets, 1 a 65535 ; recouvrement permis).
---@param s string
---@return string
function LzCompress(s)
    local n = string.len(s)
    local out, o, head, lit, i = {}, 0, {}, 1, 1
    while i <= n do
        local best, off = 0, 0
        if i + 2 <= n then
            local key = string.sub(s, i, i + 2)
            local p = head[key]
            head[key] = i
            if p and i - p <= 65535 then
                local l = 3
                while l < 130 and i + l <= n and string.byte(s, p + l) == string.byte(s, i + l) do l = l + 1 end
                best, off = l, i - p
            end
        end
        if best >= 3 then
            while lit < i do
                local c = math.min(128, i - lit)
                o = o + 1
                out[o] = string.char(c - 1) .. string.sub(s, lit, lit + c - 1)
                lit = lit + c
            end
            local hi = math.floor(off / 256)
            o = o + 1
            out[o] = string.char(125 + best, hi, off - hi * 256)
            for j = i + 1, math.min(i + best - 1, n - 2) do head[string.sub(s, j, j + 2)] = j end
            i = i + best
            lit = i
        else
            i = i + 1
        end
    end
    while lit <= n do
        local c = math.min(128, n - lit + 1)
        o = o + 1
        out[o] = string.char(c - 1) .. string.sub(s, lit, lit + c - 1)
        lit = lit + c
    end
    return table.concat(out)
end

local LZ_MIN_RAW = 200   -- sous cette taille on n'essaie meme pas (CPU) ; au-dessus on garde le plus court des deux (LZ ou brut)

--- Ecrit un paquet d'etat. Le JSON se termine par `\n` : le dernier octet n'est jamais nul (le pont retire les zeros de fin
--- du remplissage base 52) et le `\n` n'apparait nulle part ailleurs (les chaines l'echappent), donc c'est toujours un litteral.
---@param kind string F ou D
---@param seq number 0..2703
---@param data table
function EmitPacket(kind, seq, data)
    local raw = Encode(data) .. '\n'
    local schema = 'R'
    if string.len(raw) >= LZ_MIN_RAW then
        local z = LzCompress(raw)
        if string.len(z) < string.len(raw) then raw, schema = z, 'L' end
    end
    local hi = math.floor(seq / 52)
    LOG('WAFLLLM Y' .. kind .. schema .. LETTER[hi] .. LETTER[seq - hi * 52] .. EncodeLetters(raw))
end

--- Ecrit une ligne `WAFLLLM Z<lettres>` dans le log du jeu (le JSON, encode en lettres seules).
---@param kind string
---@param data table
function Emit(kind, data)
    data = data or {}
    data.k = kind
    LOG('WAFLLLM Z' .. EncodeLetters(Encode(data)))
end
