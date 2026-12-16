--------------------------------------------------------------------------------
-- [WAFL] LLM Commander - hook de /lua/UserSync.lua (UI)
-- Recoit Sync.WAFL_ModelTags (liste { army, id, label, icon }) publiee par le sim
-- (action 'announce') et la passe a l'affichage des etiquettes d'ACU.
--------------------------------------------------------------------------------
do
    local WAFLLLM_OldOnSync = OnSync
    function OnSync()
        WAFLLLM_OldOnSync()
        local tags = Sync.WAFL_ModelTags
        if tags then
            local ok, err = pcall(function()
                local M = import('/mods/WAFL_LLMCommander/lua/ui/ModelTags.lua')
                for _, t in tags do M.Add(t) end
            end)
            if not ok then WARN('[WAFL LLM] etiquettes ACU : ' .. tostring(err)) end
        end
        local pos = Sync.WAFL_ModelPos
        if pos then
            local ok, err = pcall(function()
                local M = import('/mods/WAFL_LLMCommander/lua/ui/ModelTags.lua')
                for _, e in pos do M.Pos(e) end
            end)
            if not ok then WARN('[WAFL LLM] position des etiquettes ACU : ' .. tostring(err)) end
        end
        local pois = Sync.WAFL_POIMarks
        if pois then
            local ok, err = pcall(function()
                local M = import('/mods/WAFL_LLMCommander/lua/ui/POIMarks.lua')
                for _, t in pois do M.Set(t) end
            end)
            if not ok then WARN('[WAFL LLM] marqueurs POI : ' .. tostring(err)) end
        end
    end
end
