--------------------------------------------------------------------------------
-- [WAFL] LLM Commander - hook de DarkLegacyAI/lua/AI/DLAIBrain.lua (ajoute a la fin
-- du fichier d'origine : ses locales tPhases, tPhasesEasy et tAdaptState sont
-- visibles ici).
-- WAFL_SetPhase impose une phase adaptative (RUSH, TECH, TURTLE, COUNTER) pendant
-- iSeconds : on repousse le prochain diagnostic de DLAI (st.nextAt), qui reprend
-- ensuite la main normalement. Appele seulement par une action SimCallback.
--------------------------------------------------------------------------------
function WAFL_SetPhase(aiBrain, sPhase, iSeconds)
    if not aiBrain or not aiBrain.DLAICfg then return false, 'pas une IA DarkLegacyAI' end
    local tSet = (aiBrain.M28Easy and tPhasesEasy or tPhases)[sPhase or '']
    if not tSet then return false, 'phase inconnue' end
    local iNow = GetGameTimeSeconds()
    local st = tAdaptState[aiBrain:GetArmyIndex()]
    if st then
        st.phase = sPhase
        st.lastSwitch = iNow
        st.nextAt = iNow + iSeconds
        for k, v in pairs(tSet) do aiBrain.DLAICfg[k] = v end
    else
        -- style non adaptatif : on applique, puis on remet les anciennes valeurs
        local tOld = {}
        local tKeys = {}
        for k, v in pairs(tSet) do
            table.insert(tKeys, k)
            tOld[k] = aiBrain.DLAICfg[k]
            aiBrain.DLAICfg[k] = v
        end
        ForkThread(function()
            WaitSeconds(iSeconds)
            if aiBrain.DLAICfg then
                for _, k in ipairs(tKeys) do aiBrain.DLAICfg[k] = tOld[k] end
            end
        end)
    end
    LOG('[WAFL LLM] ' .. (aiBrain.Nickname or 'AI') .. ' : phase ' .. sPhase .. ' imposee pour ' .. iSeconds .. ' s')
    return true
end

-- Phase adaptative courante de DLAI (diagnostic natif ou imposee) et depuis combien de secondes.
-- Lue par LLM Commander pour que le modele sache si la posture vient de DLAI ou de lui.
function WAFL_GetPhase(aiBrain)
    if not aiBrain or not aiBrain.DLAICfg then return nil end
    local st = tAdaptState[aiBrain:GetArmyIndex()]
    if not st or not st.phase then return nil end
    return st.phase, st.lastSwitch and (GetGameTimeSeconds() - st.lastSwitch) or nil
end

-- Fin d'une phase imposee : DLAI reprend la main au prochain diagnostic (repli general, issue #108).
-- Sans effet pour un style non adaptatif (la phase y revient d'elle-meme apres sa duree, courte).
function WAFL_ReleasePhase(aiBrain)
    if not aiBrain or not aiBrain.DLAICfg then return false end
    local st = tAdaptState[aiBrain:GetArmyIndex()]
    if not st then return false end
    st.nextAt = GetGameTimeSeconds()
    return true
end
