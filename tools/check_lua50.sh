#!/usr/bin/env bash
# Vérifie que tous les .lua du mod se chargent sous Lua 5.0 (version du moteur de Forged Alliance :
# pas d'opérateur %, pas de math.mod absent, etc.). Compile Lua 5.0 depuis le dépôt lua/lua (tag v5.0)
# puis exécute loadfile() sur chaque fichier. Usage : tools/check_lua50.sh [dossier_cache]
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CACHE="${1:-${LUA50_DIR:-$ROOT/.cache/lua50}}"
BIN="$CACHE/lua50"
if [ ! -x "$BIN" ]; then
  mkdir -p "$CACHE/src"
  cd "$CACHE/src"
  git init -q .
  git fetch -q --depth=1 https://github.com/lua/lua refs/tags/v5.0
  git checkout -q FETCH_HEAD
  # linit.c est obsolète dans cette version ; ltests.c est un outil de test interne
  gcc -O1 -w -std=gnu89 -D_POSIX_C_SOURCE=2 -I. -o "$BIN" $(ls l*.c | grep -vE '^(ltests|linit)\.c$') -lm
  cd "$ROOT"
fi
"$BIN" -e 'print(_VERSION)'
cat > "$CACHE/check.lua" <<'LUA'
local bad = 0
for i = 1, table.getn(arg) do
  local f, err = loadfile(arg[i])
  if not f then
    print("ECHEC " .. tostring(err))
    bad = bad + 1
  end
end
print(table.getn(arg) .. " fichiers Lua, " .. bad .. " en échec sous Lua 5.0")
if bad > 0 then os.exit(1) end
LUA
cd "$ROOT"
find "${MOD_DIR:-mod}" -name '*.lua' -print0 | sort -z | xargs -0 "$BIN" "$CACHE/check.lua"
