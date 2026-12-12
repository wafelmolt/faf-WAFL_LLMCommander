-- Test sous Lua 5.0 : BlobAim ne doit pas lever d'erreur quand un blob a une vitesse mais pas vx/vz
-- (erreur « arithmetic on field vx » vue en partie 28251973). Usage : lua50 tools/test_blobaim.lua mod/WAFL_LLMCommander/lua/sim/LLMSim.lua
local f = io.open(arg[1]); local src = f:read('*a'); f:close()
local a = string.find(src, 'local function BlobAim', 1, true)
local b = string.find(src, '\nend\n', a, true)
assert(a and b, 'BlobAim introuvable')
local chunk = 'local BLOB_MOVING = 1.5\n' .. string.sub(src, a, b + 3) .. '\nreturn BlobAim'
local BlobAim = assert(loadstring(chunk))()
-- blob en marche vers +x, 2 releves
local along, cpa = BlobAim({ speed = 3, vx = 3, vz = 0, x = 0, z = 0, age = 2 }, 10, 4)
assert(along == 10 and cpa == 4, 'cap attendu')
-- cas du bug : vitesse presente, vx/vz absents
assert(BlobAim({ speed = 3, x = 0, z = 0, age = 2 }, 10, 4) == nil, 'vx nil doit donner nil')
assert(BlobAim({ speed = 3, vx = 3, x = 0, z = 0, age = 2 }, 10, 4) == nil, 'vz nil doit donner nil')
-- immobile / jeune / sans vitesse
assert(BlobAim({ speed = 1, vx = 1, vz = 0, age = 5 }, 1, 1) == nil)
assert(BlobAim({ speed = 3, vx = 3, vz = 0, age = 1 }, 1, 1) == nil)
assert(BlobAim({}, 1, 1) == nil)
print('BlobAim : OK')
