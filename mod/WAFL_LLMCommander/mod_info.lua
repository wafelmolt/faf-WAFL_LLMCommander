name = "[WAFL] LLM Commander (prototype)"
uid = "4e8d1c72-a913-wafl-5b06-7f2e9d3cv0-1-0"
version = 0.1
copyright = ""
description = "Prototype : pont entre la partie et un programme externe (LLM). Loggue le chat et un resume de l'etat, lit les ordres deposes dans inbox/ et les applique en commande synchronisee (SimCallback). Seul le joueur qui lance le pont a besoin du programme ; les autres n'ont besoin que du mod."
author = "Wafèlmolt"
url = ""
icon = ""
selectable = true
enabled = true
exclusive = false
ui_only = false
requires = {}
requiresNames = {}
conflicts = {}

-- ORDRE DE CHARGEMENT : charge apres tous les mods WAFL de la chaine (prototype,
-- hors de WAFL_Pack/tools/wafl_order.py pour ne pas republier les autres mods).
before = {}
after = { "75F56086-6E69-4F21-9E66-1F17E0AAE001" } -- Infinite Mass Extractors
do
    local na = 1
    local function After(prefix, maxv) for v = 1, maxv do na = na + 1; after[na] = prefix .. "v" .. v end end
    After("6f2b7c31-9d4e-5a8f-b3c2-7e1d0f9a4", 300) -- DarkLegacyAI
    After("a5fc2685-f77a-wafl-47ef-a3540d9c", 300) -- Lobby Limits Patch
    After("1b651941-43a8-wafl-ba28-8fd05fa86", 300) -- Evolving Unit Cap
    After("b5f55c03-b3d0-wafl-a98d-b93d386d4", 300) -- EvolvingCap DLAI Compat
    After("5b7d42a6-5719-wafl-40f7-9ec1e5de", 300) -- Supply Network
    After("df5e623b-21be-wafl-4795-8a343f79", 300) -- SupplyNetwork DLAI Compat
    After("ea3632b8-ebab-wafl-42a1-a288ac51", 300) -- Station de recherche
    After("3116d451-dba1-wafl-4a5e-9d7c2b41rpp", 300) -- ResearchMode Pacing Patch
    After("3ccdfdfd-7dba-wafl-4c11-b3b1f822", 300) -- DarkLegacyAI Coop Patch
    After("7c3e9a15-62f0-wafl-b4d8-2e61c9f0a7", 300) -- Perf
    After("225ee512-1e6a-wafl-4aae-bc5559ad", 300) -- DarkSide i18n
    After("L4c1AcU-fG8T6jW-m8DBe9b-LegacyACU0", 300) -- LegacyACU
    After("v54uFUp-fG8T6jW-m8DBe9b-TH1boFU11", 600) -- DarkLegacy
end
