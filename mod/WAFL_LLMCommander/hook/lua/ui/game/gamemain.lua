--------------------------------------------------------------------------------
-- [WAFL] LLM Commander - hook de /lua/ui/game/gamemain.lua (UI)
--------------------------------------------------------------------------------
do
    local WAFLLLM_OldCreateUI = CreateUI
    function CreateUI(isReplay, a, b, c)
        local res = WAFLLLM_OldCreateUI(isReplay, a, b, c)
        local ok, err = pcall(function()
            import('/mods/WAFL_LLMCommander/lua/ui/Bridge.lua').Start(isReplay)
        end)
        if not ok then WARN('[WAFL LLM] demarrage UI : ' .. tostring(err)) end
        return res
    end
end
