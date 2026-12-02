--------------------------------------------------------------------------------
-- [WAFL] LLM Commander - hook de /lua/SimPing.lua
-- Les signaux des joueurs humains (Attaque, Alerte, Deplacement) sont journalises
-- pour le pont ; le signal lui-meme est traite exactement comme avant.
--------------------------------------------------------------------------------
local WAFL_LLM_SpawnPing = SpawnPing
function SpawnPing(data)
    local r = WAFL_LLM_SpawnPing(data)
    local ok, err = pcall(function()
        import('/mods/WAFL_LLMCommander/lua/sim/LLMSim.lua').OnPing(data)
    end)
    if not ok then WARN('[WAFL LLM] signal : ' .. tostring(err)) end
    return r
end
