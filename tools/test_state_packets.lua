-- Test sous Lua 5.0 (tools/check_lua50.sh compile le binaire) : etats fictifs -> paquets du sim (Diff, LZ, EmitPacket),
-- lignes ecrites sur stdout ; tools/test_state_packets.py les relit avec wafl_decode.py et compare a l'etat attendu.
-- Usage : lua50 tools/test_state_packets.lua mod/WAFL_LLMCommander/lua/Json.lua
dofile(arg[1])
function LOG(s) print(s) end
local function state(tick, n)
    local zones = {}
    for z = 1, n do table.insert(zones, { z = z, e = (z == 2) and tick or n * 10 + z, nom = 'zone-' .. z .. '-' .. string.rep('ab', 40) }) end
    return {
        tick = tick, piloted = 'all', debug = false,
        armies = { ['1'] = { i = 1, nick = 'a', dead = false, allies = { 2 } }, ['2'] = { i = 2, nick = 'b', dead = (tick > 20) } },
        intel = { ['1'] = { army = 1, zones = zones, near = { 1, tick }, levers = { x = tick } } },
    }
end
local sent
for step = 1, 6 do
    local s = state(step * 10, 3 + math.floor(step / 3))
    if step == 4 then s.armies['2'] = nil end                  -- armee disparue : cle supprimee
    if step == 5 then s.armies['2'] = { i = 2, nick = 'c' } end  -- reapparue sans l'ancien `dead`
    if step == 1 or step == 6 then EmitPacket('F', step + 2697, s) else EmitPacket('D', step + 2697, Diff(sent, s)) end
    sent = Copy(s)
    print('ATTENDU ' .. Encode(s))
end
