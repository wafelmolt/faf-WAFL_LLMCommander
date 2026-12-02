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

--- Ecrit une ligne `WAFLLLM {json}` dans le log du jeu.
---@param kind string
---@param data table
function Emit(kind, data)
    data = data or {}
    data.k = kind
    LOG('WAFLLLM ' .. Encode(data))
end
