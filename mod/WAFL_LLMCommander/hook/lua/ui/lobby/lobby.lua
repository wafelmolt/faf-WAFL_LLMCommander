-- Colonne « LLM » par slot IA du lobby : l'hote coche les IA pilotees par LLM Commander.
-- Cle d'option de joueur WAFL_LLM (true/false), diffusee par SetPlayerOption comme les autres
-- options de joueur, donc presente dans ScenarioInfo.ArmySetup. Utilisee quand l'option de lobby
-- « IA pilotees » = slots (voir LLMSim.lua, TalksToHumans). Sans effet sur les autres modes.
local OldCreateSlotsUI = CreateSlotsUI
local OldSetSlotInfo = SetSlotInfo

local function Refresh(slotNum, playerInfo)
    local slot = GUI and GUI.slots and GUI.slots[slotNum]
    local box = slot and slot.wafl_llm
    if not box then return end
    if playerInfo and playerInfo.Human == false then
        box:Show()
        if playerInfo.WAFL_LLM == true then
            box:SetText('LLM')
            box:SetColor('ff66ff66')
        else
            box:SetText('llm')
            box:SetColor('ff777777')
        end
    else
        box:Hide()
    end
end

function CreateSlotsUI(makeLabel)
    OldCreateSlotsUI(makeLabel)
    local UIUtil = import('/lua/ui/uiutil.lua')
    local LayoutHelpers = import('/lua/maui/layouthelpers.lua')
    for i, slot in GUI.slots do
        local row = i
        local box = UIUtil.CreateText(slot, 'llm', 13, 'Arial Gras')
        slot.wafl_llm = box
        slot:AddChild(box)
        LayoutHelpers.AtRightIn(box, slot.name, 22)
        LayoutHelpers.AtVerticalCenterIn(box, slot.name)
        box.HandleEvent = function(self, event)
            if event.Type == 'ButtonPress' then
                local info = gameInfo.PlayerOptions[row]
                if info and info.Human == false and lobbyComm:IsHost() then
                    SetPlayerOption(row, 'WAFL_LLM', not (info.WAFL_LLM == true))
                end
                return true
            end
            return false
        end
        box:Hide()
    end
end

function SetSlotInfo(slotNum, playerInfo)
    OldSetSlotInfo(slotNum, playerInfo)
    Refresh(slotNum, playerInfo)
end
