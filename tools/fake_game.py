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
MOD = os.path.join(mods, 'WAFL_LLMBridge')
logfile = open(os.path.join(logs, f'game_{int(time.time())}.log'), 'a', encoding='utf-8')
tick = [0]

lua = LuaRuntime(unpack_returned_tuples=True)
g = lua.globals()

def LOG(s):
    logfile.write('INFO: ' + str(s) + '\n'); logfile.flush()

def vfs(path):
    p = str(path)
    assert p.lower().startswith('/mods/wafl_llmbridge/'), p
    # le VFS de FA ignore la casse : on la retrouve composant par composant
    cur = MOD
    for part in [x for x in p[len('/mods/wafl_llmbridge/'):].split('/') if x]:
        names = os.listdir(cur) if os.path.isdir(cur) else []
        cur = os.path.join(cur, next((n for n in names if n.lower() == part.lower()), part))
    return cur

g.LOG = LOG
g.WARN = lambda s: print('WARN', s)
g.DiskGetFileInfo = lambda p: os.path.exists(vfs(p)) and lua.table() or False
g.DiskFindFiles = lambda d, pat: lua.table(*[f for f in os.listdir(vfs(d)) if f.endswith('.lua')])
g.GameTick = lambda: tick[0]
g.GetGameTick = lambda: tick[0]
g.GetFocusArmy = lambda: 1
g.SessionIsReplay = lambda: False
g.GetCurrentCommandSource = lambda: 0
g.ArmyIsCivilian = lambda i: False
g.IsAlly = lambda i, j: (i in (1, 2)) == (j in (1, 2))
g._read = lambda p: open(vfs(p), encoding='utf-8').read()
lua.execute('''
table.getn = function(t) return #t end
function doscript(path, env)
  local f, e = load(_read(path), path, "t", env)
  if not f then error(e) end
  return f()
end
categories = setmetatable({}, {__index = function(t, k) return {k} end,})
local cm = {__mul = function(a, b) return a end, __sub = function(a, b) return a end}
for _, k in ipairs({"LAND","MOBILE","ENGINEER","AIR","NAVAL","STRUCTURE","EXPERIMENTAL"}) do
  categories[k] = setmetatable({k}, cm)
end
local Brain = {}
Brain.__index = Brain
function Brain:IsDefeated() return false end
function Brain:GetEconomyIncome(r) return r == "MASS" and 4.2 or 61 end
function Brain:GetEconomyStored(r) return 350 end
function Brain:GetListOfUnits(c, b) return {1, 2, 3} end
ArmyBrains = {
  setmetatable({Nickname = "Wafèlmolt", BrainType = "Human"}, Brain),
  setmetatable({Nickname = "M28 Allié", BrainType = "AI"}, Brain),
  setmetatable({Nickname = "M28 Ennemi", BrainType = "AI"}, Brain),
}
MODS = {}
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
  import("/mods/WAFL_LLMBridge/lua/sim/LLMSim.lua").OnCallback(cb.Args)
end
''')
def aichat(sender, text):
    print(f'  [jeu] chat IA affiché : {sender} : {text}')
    ui.OnChat(sender, lua.table_from({'text': text, 'to': 'allies', 'aisender': sender}))
g._aichat = aichat

ui = lua.eval('import("/mods/WAFL_LLMBridge/lua/ui/Bridge.lua")')
sim = lua.eval('import("/mods/WAFL_LLMBridge/lua/sim/LLMSim.lua")')

def chat(sender, text):
    print(f'  [jeu] {sender} écrit : {text}')
    ui.OnChat(sender, lua.table_from({'text': text, 'to': 'allies', 'Id': f'{tick[0]}-{text}'}))

# démarrage
LOG('WAFLLLM {"k":"ui_hello","proto":1,"next":1,"focus":1}')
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
<<<<<<< ours
        chat("Wafèlmolt", messages[i]); i += 1; next_msg = t + 2.0
=======
        chat('Wafèlmolt', messages[i]); i += 1; next_msg = t + 2.0
>>>>>>> theirs
    # une itération de la boucle de l'UI toutes les 0,5 s
    if tick[0] % 5 == 0:
        ui.PollOnce()
logfile.close()
