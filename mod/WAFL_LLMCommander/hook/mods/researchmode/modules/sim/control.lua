-- =====================================================================
-- [WAFL] LLM Commander (Wafèlmolt) - ajoute a la fin de
-- /mods/researchmode/modules/sim/control.lua (Research Mode). Le code est
-- concatene par le systeme de hooks de FA : il voit la locale S du module.
-- Expose deux fonctions globales pour le levier « donner recherche » :
--   WAFL_LLM_RP(army)                 -> points de recherche en stock (ou nil)
--   WAFL_LLM_GiveRP(from, to, amount) -> quantite transferee, ou nil + raison
-- Deterministe : appele seulement depuis le SimCallback du pont.
-- =====================================================================

local function WAFL_RPState(army)
    local st = nil
    pcall(function() st = S.army[army] end)
    if type(st) ~= 'table' or type(st.rp) ~= 'number' then return nil end
    return st
end

rawset(_G, 'WAFL_LLM_RP', function(army)
    local st = WAFL_RPState(army)
    return st and st.rp or nil
end)

rawset(_G, 'WAFL_LLM_GiveRP', function(from, to, amount)
    local a, b = WAFL_RPState(from), WAFL_RPState(to)
    if not a or not b then return nil, 'points de recherche indisponibles (Research Mode absent ou économie sans RP)' end
    local n = math.floor(math.min(tonumber(amount) or a.rp * 0.3, a.rp * 0.5))
    if n < 1 then return nil, 'pas assez de points de recherche' end
    a.rp = a.rp - n
    b.rp = b.rp + n
    return n
end)
