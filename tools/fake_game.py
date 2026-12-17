#!/usr/bin/env python3
"""Banc de test hors jeu du pont LLM.

Exécute le VRAI code Lua du mod (Bridge.lua, LLMSim.lua, Json.lua) dans un
interpréteur Lua (lupa), avec des bouchons pour les fonctions du moteur FA :
LOG écrit dans un faux log de partie, DiskGetFileInfo/doscript lisent l'inbox,
SimCallback appelle directement le sim, SyncAIChat renvoie le message de l'IA
dans le chat. Le pont Rust tourne à côté sur ces dossiers comme en vrai.

Usage : python3 fake_game.py <dossier_logs> <dossier_mods> [script]
"""
import os, sys, time
from lupa import LuaRuntime

logs, mods = sys.argv[1], sys.argv[2]
MOD = os.path.join(mods, 'WAFL_LLMCommander')
logfile = open(os.path.join(logs, f'game_{int(time.time())}.log'), 'a', encoding='utf-8')
tick = [0]

lua = LuaRuntime(unpack_returned_tuples=True)
g = lua.globals()

def LOG(s):
    logfile.write('INFO: ' + str(s) + '\n'); logfile.flush()

def vfs(path):
    p = str(path)
    assert p.lower().startswith('/mods/wafl_llmcommander/'), p
    # le VFS de FA ignore la casse : on la retrouve composant par composant
    cur = MOD
    for part in [x for x in p[len('/mods/wafl_llmcommander/'):].split('/') if x]:
        names = os.listdir(cur) if os.path.isdir(cur) else []
        cur = os.path.join(cur, next((n for n in names if n.lower() == part.lower()), part))
    return cur

g.LOG = LOG
g.WARN = lambda s: print('WARN', s)
g.DiskGetFileInfo = lambda p: os.path.exists(vfs(p)) and lua.table() or False
g.DiskFindFiles = lambda d, pat: lua.table(*[d + f for f in os.listdir(vfs(d)) if f.endswith('.lua')])
g.GameTick = lambda: tick[0]
g.GetGameTick = lambda: tick[0]
g.GetFocusArmy = lambda: 1
g.SessionIsReplay = lambda: False
g.GetCurrentCommandSource = lambda: 0
g.ArmyIsCivilian = lambda i: False
g.IsAlly = lambda i, j: (i in (1, 2)) == (j in (1, 2))
g._consent = os.environ.get('FAKE_CONSENT', '1') != '0'
g._read = lambda p: open(vfs(p), encoding='utf-8').read()
lua.execute('''
table.getn = function(t) return #t end
math.mod = math.fmod  -- Lua 5.0 : math.mod (pas d operateur %)
function doscript(path, env)
  local f, e = load(_read(path), path, "t", env)
  if not f then error(e) end
  return f()
end
categories = setmetatable({}, {__index = function(t, k) return {k} end,})
local cm = {__mul = function(a, b) return a end, __sub = function(a, b) return a end, __add = function(a, b) return a end}
for _, k in ipairs({"LAND","MOBILE","ENGINEER","AIR","NAVAL","STRUCTURE","EXPERIMENTAL","ALLUNITS","WALL","MASSPRODUCTION","ENERGYPRODUCTION","COMMAND","SUBCOMMANDER","ANTIMISSILE","SILO","NUKE","FACTORY","ARTILLERY","STRATEGIC","DIRECTFIRE","INDIRECTFIRE","DEFENSE","SHIELD"}) do
  categories[k] = setmetatable({k}, cm)
end
local Brain = {}
Brain.__index = Brain
function Brain:IsDefeated() return false end
function Brain:GetEconomyIncome(r) return r == "MASS" and 4.2 or 61 end
function Brain:GetEconomyStored(r) return 350 end
local EcoBp = { Economy = { ProductionPerSecondMass = 2, ProductionPerSecondEnergy = 20 } }
local OwnId = 1000
local function FakeUnit(kind)
  OwnId = OwnId + 1
  local id = OwnId
  return { kind = kind, GetBlueprint = function(self) return EcoBp end,
           GetEntityId = function(self) return id end, GetFractionComplete = function(self) return 1 end,
           GetPosition = function(self) return {100, 0, 300} end }
end
-- ACU de chaque armee, pres des terrestres ennemies du sud-ouest pour l'IA alliee (danger)
local Acus = {}
local function Acu(brain)
  if not Acus[brain] then
    local x, z = brain.sx, brain.sz
    if brain.M28AI then x, z = 85, 440 end
    Acus[brain] = { kind = "COMMAND", GetBlueprint = function(self) return {Economy = {BuildCostMass = 5000}} end,
      GetEntityId = function(self) return 900 end, GetFractionComplete = function(self) return 1 end,
      GetPosition = function(self) return {x, 0, z} end, GetHealth = function(self) return 7000 end,
      GetMaxHealth = function(self) return 10000 end }
  end
  return Acus[brain]
end
local NoUnits = { DEFENSE = true, EXPERIMENTAL = true, ANTIMISSILE = true, NUKE = true, FACTORY = true, SUBCOMMANDER = true, EVOCAP = true, SUPPLYRELAY = true }
-- a chaque appel, de nouvelles unites terminees : la production recente augmente
function Brain:GetListOfUnits(c, b)
  if c[1] == "COMMAND" then return {Acu(self)} end
  if NoUnits[c[1]] then return {} end
  -- les unites deja produites restent en vie (sinon chaque releve compterait des avions perdus)
  self.made = self.made or {}
  table.insert(self.made, FakeUnit("AIR")); table.insert(self.made, FakeUnit("LAND")); table.insert(self.made, FakeUnit("AIR"))
  local t = {}
  for _, u in ipairs(self.made) do table.insert(t, u) end
  return t
end
function Brain:GetEconomyRequested(r) return r == "MASS" and 1.0 or 50 end
function Brain:GetEconomyStoredRatio(r) return r == "MASS" and (self.BrainType == "Human" and 0.92 or 0.3) or 0.05 end
function Brain:GetArmyStartPos() return self.sx, self.sz end
function Brain:GetArmyIndex() for i, b in ipairs(ArmyBrains) do if b == self then return i end end end
local Blip = {}
Blip.__index = Blip
function Blip:IsSeenNow(a) return self.seen end
function Blip:IsOnRadar(a) return false end
function Blip:IsOnSonar(a) return false end
function Blip:IsOnOmni(a) return false end
local Unit = {}
Unit.__index = Unit
function Unit:GetBlip(a) return setmetatable({seen = self.seen}, Blip) end
function Unit:GetPosition() return self.pos end
function Unit:GetEntityId() return self.id end
function Unit:GetArmy() return 3 end
function Unit:BeenDestroyed() return self.Dead or false end
function Unit:GetBlueprint()
  if self.kind == "STRUCTURE" then return {BlueprintId = "s", Economy = {ProductionPerSecondMass = 2, ProductionPerSecondEnergy = 0}} end
  if self.kind == "LAND" then
    return {BlueprintId = "l", Economy = {BuildCostMass = 60}, Physics = {MaxSpeed = 3}, Weapon = {{Label = "Gun", MaxRadius = 26}}}
  end
  return {BlueprintId = self.kind, Economy = {}}
end
local NextId = 0
local function U(kind, x, z, seen)
  NextId = NextId + 1
  return setmetatable({id = NextId, kind = kind, pos = {x, 0, z}, seen = seen}, Unit)
end
-- unites ennemies persistantes : terrestres au sud-ouest (pres de la base 1, une de
-- plus toutes les 5 s, une detruite a la vue a 10 s), 4 avions au centre dont
-- 1 hors de vue, 2 extracteurs au nord-est
local Pool = {}
for k = 1, 6 do table.insert(Pool, U("LAND", 60 + k, 450, true)) end
for k = 1, 4 do table.insert(Pool, U("AIR", 256, 256, k ~= 4)) end
table.insert(Pool, U("STRUCTURE", 450, 50, true))
table.insert(Pool, U("STRUCTURE", 460, 60, true))
local Added = 0
function _addEnemy(kind, x, z) local u = U(kind, x, z, true); table.insert(Pool, u); return u end
function Brain:GetUnitsAroundPoint(c, p, r, who)
  if who == "Ally" then return {} end
  local want = math.floor(GetGameTick() / 50)
  while Added < want do Added = Added + 1; table.insert(Pool, U("LAND", 70 + Added, 455, true)) end
  if GetGameTick() >= 100 then Pool[1].Dead = true end
  for _, u in ipairs(Pool) do if u.killAt and GetGameTick() >= u.killAt then u.Dead = true end end
  local t = {}
  for _, u in ipairs(Pool) do if not u.Dead then table.insert(t, u) end end
  return t
end
function EntityCategoryContains(c, u)
  local k = c[1]
  if k == "MOBILE" then return u.kind ~= "STRUCTURE" end
  return u.kind == k
end
ScenarioInfo = { size = {512, 512} }
-- quelques blueprints d'unites (fiches de la base de connaissances) ; le 2e index est numerique
-- comme dans __blueprints du jeu, et un projectile n'est pas une unite
__blueprints = {
  url0402 = {BlueprintId = "url0402", Description = "<LOC url0402_desc>Experimental Spiderbot",
    General = {FactionName = "Cybran", UnitName = "<LOC url0402_name>Monkeylord"},
    Categories = {"EXPERIMENTAL", "LAND", "MOBILE", "DIRECTFIRE"}, Economy = {BuildCostMass = 20000, BuildCostEnergy = 300000},
    Defense = {MaxHealth = 45000}, Physics = {MaxSpeed = 3}, Weapon = {{Label = "HeavyMicrowaveLaser", MaxRadius = 40}, {Label = "DeathWeapon", WeaponCategory = "Death", MaxRadius = 10}}},
  uab4302 = {BlueprintId = "uab4302", Description = "Strategic Missile Defense",
    General = {FactionName = "Aeon", UnitName = "Will O'Wisp"}, Categories = {"STRUCTURE", "TECH3", "ANTIMISSILE", "SILO", "DEFENSE"},
    Economy = {BuildCostMass = 1200}, Defense = {MaxHealth = 3000}},
  proj = {BlueprintId = "proj", Categories = {"PROJECTILE"}},
}
__blueprints[1] = __blueprints.url0402
MODS = {}
function GetGameTimeSeconds() return GetGameTick() / 10 end
function GetSurfaceHeight(x, z) return 10 end
function ForkThread(f, ...) end
function WaitSeconds(s) end
function gcinfo() return collectgarbage('count') end  -- Lua 5.0 : tas en Ko
function Brain:TakeResource(k, n) local s = self.stock or 350; local t = math.min(s, n); self.stock = s - t; return t end
function Brain:GiveResource(k, n) _event("don reçu par " .. self.Nickname .. " : " .. n .. " " .. k) end
function Brain:GetArmyStat(name, d) return {Value = 4000} end
function Brain:SendChatToAllies(fmt, args) _event("chat moteur : " .. string.format((string.gsub(string.gsub(fmt, "<LOC [^>]*>", ""), "%%d", "%%.0f")), args[1], args[2], args[3])) end
-- faux DarkLegacyAI : PingOrder trace l'ordre ; DLAIBrain = vraies tables de phases
-- (extrait) + notre hook, pour tester WAFL_SetPhase
MODS["/lua/ai/sorianutilities.lua"] = { AISendPing = function(pos, kind, army)
  _event(string.format("SIGNAL %s de l'armée %d en (%.0f, %.0f)", kind, army, pos[1], pos[3])) end }
local PingId = {}
MODS["/lua/simping.lua"] = {
  SpawnPing = function(d) PingId[d.Owner] = (PingId[d.Owner] or 0) + 1
    _event(string.format("MARQUEUR « %s » de l'armée %d en (%.0f, %.0f)", d.Name, d.Owner + 1, d.Location[1], d.Location[3])) end,
  GetPingID = function(o) return (PingId[o] or 0) + 1 end,
  UpdateMarker = function(d) if d.Action == "delete" then _event(string.format("MARQUEUR %d de l'armée %d retiré", d.ID, d.Owner + 1)) end end }
MODS["/mods/darklegacyai/lua/ai/dlaiattack.lua"] = { PingOrder = function(b, pos, kind)
  _event(string.format("DLAI %s : %s vers (%.0f, %.0f)", b.Nickname, kind, pos[1], pos[3])); return true end }
MODS["/mods/researchmode/modules/sim/control.lua"] = { OnBuy = function(d)
  _event(string.format("RM OnBuy armée %d : %s", d.army, d.id)) end }
do
  local src = "local tPhases = { TURTLE = { bDefenseCreep = true, fAttackRatio = 0.8 }, RUSH = { fAttackRatio = 0.35 }, TECH = { fAttackRatio = 0.5 } }\\n"
    .. "local tPhasesEasy = tPhases\\nlocal tAdaptState = { [2] = { phase = 'RUSH', nextAt = 0 } }\\n"
    .. _read("/mods/WAFL_LLMCommander/hook/mods/DarkLegacyAI/lua/AI/DLAIBrain.lua")
  local m = setmetatable({}, {__index = _G})
  assert(load(src, "DLAIBrain.lua", "t", m))()
  MODS["/mods/darklegacyai/lua/ai/dlaibrain.lua"] = m
  _G.DLAIState = m
end
ArmyBrains = {
  setmetatable({Nickname = "Wafèlmolt", BrainType = "Human", sx = 50, sz = 460}, Brain),
  setmetatable({Nickname = "M28 Allié", BrainType = "AI", sx = 100, sz = 300, M28AI = true, DLAICfg = {}, M28PersNavy = true, M28ChatPers = 12}, Brain),
  setmetatable({Nickname = "M28 Ennemi", BrainType = "AI", sx = 460, sz = 50}, Brain),
}
MODS = MODS or {}
function import(p)
  p = string.lower(p)
  if MODS[p] then return MODS[p] end
  local m = setmetatable({}, {__index = _G})
  MODS[p] = m
  if p == "/lua/simsyncutils.lua" then
    m.SyncAIChat = function(d) _aichat(d.sender, d.text) end
    return m
  end
  local f = assert(load(_read(p), p, "t", m))
  f()
  return m
end
function SimCallback(cb, sel)
  local sim = import("/mods/WAFL_LLMCommander/lua/sim/LLMSim.lua")
  if cb.Func == "WAFL_LLM_Consent" then sim.OnConsent(cb.Args) else sim.OnCallback(cb.Args) end
end
-- modules d'interface de FA : seule la partie « choix mémorisé » de Consent.lua tourne ici
for _, p in ipairs({"/lua/ui/uiutil.lua", "/lua/maui/layouthelpers.lua", "/lua/maui/group.lua", "/lua/ui/controls/popups/popup.lua"}) do
  MODS[p] = {}
end
function OkayToMessWithArmy(i) return i == 1 end
function GetPreference(k) return {v = 1, ok = _consent} end
''')
def event(t):
    print(f'  [jeu] {t}')
g._event = event

def aichat(sender, text):
    print(f'  [jeu] chat IA affiché : {sender} : {text}')
    ui.OnChat(sender, lua.table_from({'text': text, 'to': 'allies', 'aisender': sender}))
g._aichat = aichat

ui = lua.eval('import("/mods/WAFL_LLMCommander/lua/ui/Bridge.lua")')
sim = lua.eval('import("/mods/WAFL_LLMCommander/lua/sim/LLMSim.lua")')

def chat(sender, text):
    if text.startswith('!mex '):
        # libération d'un extracteur par le Coop Patch : « !mex X Z » (IA alliée 2 → joueur 1)
        _, x, z = text.split()
        print(f'  [jeu] le Coop Patch libère un extracteur en ({x}, {z})')
        lua.eval('function(x, z) rawget(_G, "WAFL_LLM_Event")("mex_release", {army = 2, to = 1, x = x, z = z, kind = "mex", reserved = 180}) end')(float(x), float(z))
        return
    if text.startswith('!don '):
        # conversion d'un extracteur par le Coop Patch : « !don X Z » (IA alliée 2 → joueur 1, T2)
        _, x, z = text.split()
        print(f'  [jeu] le Coop Patch donne un extracteur en ({x}, {z})')
        lua.eval('function(x, z) rawget(_G, "WAFL_LLM_Event")("mex_gift", {army = 2, to = 1, x = x, z = z, kind = "mex", bp = "ueb1202", tech = 2, storages = 1}) end')(float(x), float(z))
        return
    if text.startswith('!tueexp '):
        # « !tueexp X Z » : un expérimental ennemi vu en (X, Z), détruit 25 s plus tard (au moins un état entre les deux) (haut fait)
        _, x, z = text.split()
        print(f'  [jeu] un expérimental ennemi en ({x}, {z}) va être détruit')
        lua.eval('function(x, z) local u = _addEnemy("EXPERIMENTAL", x, z); u.killAt = GetGameTick() + 250 end')(float(x), float(z))
        return
    if text.startswith('!menace '):
        # « !menace X Z N » : N terrestres ennemies vues en (X, Z) (veille des menaces, arbitrage)
        _, x, z, n = text.split()
        print(f'  [jeu] {n} terrestres ennemies arrivent en ({x}, {z})')
        lua.eval('function(x, z, n) LastGroup = {}; for k = 1, n do table.insert(LastGroup, _addEnemy("LAND", x + k % 5, z + k % 3)) end end')(float(x), float(z), int(n))
        return
    if text.startswith('!bouge '):
        # « !bouge DX DZ » : le dernier groupe de « !menace » se déplace (blob en marche)
        _, dx, dz = text.split()
        print(f'  [jeu] le groupe ennemi se déplace de ({dx}, {dz})')
        lua.eval('function(dx, dz) for _, u in ipairs(LastGroup or {}) do u.pos = {u.pos[1] + dx, 0, u.pos[3] + dz} end end')(float(dx), float(dz))
        return
    if text.startswith('!signal '):
        # signal d'un joueur humain (Attaque, Alerte, Déplacement) : ce que fait le hook de SimPing
        _, kind, x, z = text.split()
        print(f'  [jeu] {sender} lance un signal {kind} en ({x}, {z})')
        sim.OnPing(lua.table_from({'Owner': 0, 'Type': kind, 'Location': lua.table_from([float(x), 10.0, float(z)])}))
        return
    print(f'  [jeu] {sender} écrit : {text}')
    ui.OnChat(sender, lua.table_from({'text': text, 'to': 'allies', 'Id': f'{tick[0]}-{text}'}))

# démarrage
LOG('WAFLLLM {"k":"ui_hello","proto":1,"next":1,"focus":1}')
ui.Start(False)  # le fil qui attend la partie puis le choix n'est pas lancé (ForkThread est un bouchon)
# choix du joueur sur la collecte des données (mémorisé : FAKE_CONSENT=0 pour un refus)
lua.eval('import("/mods/WAFL_LLMCommander/lua/ui/Consent.lua")').Ask(ui.Consented)
sim.EmitBlueprints()  # fiches d'unités (le vrai sim le fait 1 s après le lancement)
sim.EmitState()
script = sys.argv[3] if len(sys.argv) > 3 else 'ia ping|ia couvre mon flanc naval|bonjour tout le monde|ia état ?'
messages = script.split('|')

start = time.time()
next_msg = 1.0
i = 0
deadline = float(os.environ.get('FAKE_DURATION', '12'))
while time.time() - start < deadline:
    time.sleep(0.1)
    tick[0] += 1
    t = time.time() - start
    if i < len(messages) and t >= next_msg:
        chat('Wafèlmolt', messages[i]); i += 1; next_msg = t + 2.0
    # une itération de la boucle de l'UI toutes les 0,3 s
    if tick[0] % 3 == 0:
        ui.PollOnce()
    # résumé d état du sim toutes les 10 s (STATE_PERIOD * STATE_EVERY)
    if tick[0] % 100 == 0:
        sim.EmitState()
    if tick[0] % 100 == 0:
        if sim.EmitMem:  # absent de la distribution classique
            sim.EmitMem()
logfile.close()
