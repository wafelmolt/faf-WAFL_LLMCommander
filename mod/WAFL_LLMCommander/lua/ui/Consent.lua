--------------------------------------------------------------------------------
-- [WAFL] LLM Commander - avertissement de collecte des donnees (UI, chaque PC).
-- En debut de partie, chaque joueur accepte ou refuse que ses donnees partent
-- vers l'IA generative. Le choix est envoye au sim par SimCallback (meme tick
-- partout), qui le loggue : le pont de l'hote le lit.
-- « Se souvenir de mon choix » le garde dans les preferences locales (Prefs),
-- tant que le texte ne change pas (VERSION).
--------------------------------------------------------------------------------

local UIUtil = import('/lua/ui/uiutil.lua')
local LayoutHelpers = import('/lua/maui/layouthelpers.lua')
local Group = import('/lua/maui/group.lua').Group
local Popup = import('/lua/ui/controls/popups/popup.lua').Popup

--- A augmenter des que le texte ou les donnees collectees changent : le choix memorise
--- ne vaut plus et la fenetre revient.
VERSION = 1
local PREF = 'WAFL_LLMCommander_consent'

TITLE = '[WAFL] LLM Commander : tes données'
TEXT = "Cette partie utilise une IA générative (LLM) dont l'hôte a la responsabilité. "
    .. "Si tu acceptes, ton pseudo, tes messages de chat et l'état de ton armée "
    .. "(unités, ressources, positions) lui sont envoyés pour que les IA alliées te répondent "
    .. "et coordonnent leurs actions avec toi.\n"
    .. "Si tu refuses, rien de tout cela ne lui est envoyé : tes messages sont ignorés et ton "
    .. "armée est retirée des informations transmises. Tu restes dans la partie normalement. "
    .. "Si c'est toi qui héberges l'IA et que tu refuses, elle reste désactivée pour tout le monde."
REMEMBER = 'Se souvenir de mon choix'

local function Remembered()
    local p = GetPreference(PREF)
    if type(p) == 'table' and p.v == VERSION and type(p.ok) == 'boolean' then
        return p.ok
    end
    return nil
end

local function Send(ok)
    SimCallback({ Func = 'WAFL_LLM_Consent', Args = { army = GetFocusArmy(), ok = ok, v = VERSION } }, false)
end

--- Lignes du texte coupees a la largeur donnee (les \n forcent un retour).
local function Wrap(ctrl, text, width)
    local lines = {}
    local start = 1
    while true do
        local s, e = string.find(text, '\n', start, true)
        local para = string.sub(text, start, (s or 0) - 1)
        if not s then para = string.sub(text, start) end
        local wrapped = import('/lua/maui/text.lua').WrapText(para, width,
            function(t) return ctrl:GetStringAdvance(t) end)
        for _, l in ipairs(wrapped) do table.insert(lines, l) end
        if not s then break end
        start = e + 1
    end
    return lines
end

--- Affiche la fenetre ; done(ok) est appele une fois le choix fait.
local function Show(done)
    local parent = GetFrame(0)
    local dialog = Group(parent, 'WAFLLLMConsent')
    LayoutHelpers.SetWidth(dialog, 520)

    local title = UIUtil.CreateText(dialog, TITLE, 20, UIUtil.titleFont)
    LayoutHelpers.AtTopIn(title, dialog, 12)
    LayoutHelpers.AtHorizontalCenterIn(title, dialog)

    local probe = UIUtil.CreateText(dialog, '', 14, UIUtil.bodyFont)
    probe:Hide()
    local prev = title
    local height = title.Height() + LayoutHelpers.ScaleNumber(22)
    for _, l in ipairs(Wrap(probe, TEXT, dialog.Width() - LayoutHelpers.ScaleNumber(40))) do
        local t = UIUtil.CreateText(dialog, l, 14, UIUtil.bodyFont)
        LayoutHelpers.Below(t, prev, prev == title and 10 or 0)
        LayoutHelpers.AtLeftIn(t, dialog, 20)
        prev = t
        height = height + t.Height()
    end

    local remember = UIUtil.CreateCheckbox(dialog, '/CHECKBOX/', REMEMBER, true, 14)
    LayoutHelpers.Below(remember, prev, 12)
    LayoutHelpers.AtLeftIn(remember, dialog, 16)
    height = height + remember.Height() + LayoutHelpers.ScaleNumber(12)

    dialog.Height:Set(height + LayoutHelpers.ScaleNumber(70))

    local popup = Popup(parent, dialog)
    -- un choix est obligatoire : ni Echap ni clic a cote ne ferment la fenetre
    popup.OnShadowClicked = function() end
    popup.OnEscapePressed = function() end

    local function Choose(ok)
        if remember:IsChecked() then
            SetPreference(PREF, { v = VERSION, ok = ok })
            SavePreferences()
        end
        popup:Close()
        done(ok)
    end

    local accept = UIUtil.CreateButtonWithDropshadow(dialog, '/BUTTON/medium/', 'Accepter')
    local refuse = UIUtil.CreateButtonWithDropshadow(dialog, '/BUTTON/medium/', 'Refuser')
    LayoutHelpers.AtBottomIn(accept, dialog, 10)
    LayoutHelpers.AtBottomIn(refuse, dialog, 10)
    accept.Left:Set(function() return dialog.Left() + dialog.Width() * 0.25 - accept.Width() * 0.5 end)
    refuse.Left:Set(function() return dialog.Left() + dialog.Width() * 0.75 - refuse.Width() * 0.5 end)
    accept.OnClick = function() Choose(true) end
    refuse.OnClick = function() Choose(false) end
end

--- Demande (ou reprend) le choix du joueur, l'envoie au sim, puis appelle done(ok).
function Ask(done)
    local ok = Remembered()
    if ok ~= nil then
        Send(ok)
        done(ok)
        return
    end
    local shown, err = pcall(Show, function(choice)
        Send(choice)
        done(choice)
    end)
    if not shown then
        -- fenetre impossible a afficher : on ne collecte rien
        WARN('[WAFL LLM] fenetre de consentement : ' .. tostring(err))
        Send(false)
        done(false)
    end
end
