--------------------------------------------------------------------------------
-- [WAFL] LLM Commander - hook de /lua/ui/game/chat/ChatController.lua (UI)
-- Init() enregistre OnReceive par son nom au lancement de l'UI, et les messages
-- d'IA et ceux relayes par le sim passent aussi par OnReceive : on l'enveloppe.
--------------------------------------------------------------------------------
do
    local WAFLLLM_OldOnReceive = OnReceive
    function OnReceive(sender, msg)
        pcall(function()
            import('/mods/WAFL_LLMCommander/lua/ui/Bridge.lua').OnChat(sender, msg)
        end)
        return WAFLLLM_OldOnReceive(sender, msg)
    end
end
