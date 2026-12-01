--------------------------------------------------------------------------------
-- [WAFL] LLM Commander - hook de /lua/SimCallbacks.lua
--------------------------------------------------------------------------------
Callbacks.WAFL_LLM = function(data, units)
    local ok, err = pcall(function()
        import('/mods/WAFL_LLMCommander/lua/sim/LLMSim.lua').OnCallback(data)
    end)
    if not ok then WARN('[WAFL LLM] callback : ' .. tostring(err)) end
end
