--------------------------------------------------------------------------------
-- [WAFL] LLM Bridge - hook de /lua/simInit.lua
--------------------------------------------------------------------------------
do
    local WAFLLLM_OldBeginSession = BeginSession
    function BeginSession()
        WAFLLLM_OldBeginSession()
        import('/mods/WAFL_LLMBridge/lua/sim/LLMSim.lua').Start()
    end
end
