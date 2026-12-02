#!/usr/bin/env bash
# Test de bout en bout hors jeu : faux LLM + pont + faux jeu (vrai Lua du mod).
# Usage : tools/e2e.sh <binaire du pont>   (nécessite python3 et lupa)
set -eu
BIN="$(readlink -f "$1")"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
W="$(mktemp -d)"
mkdir -p "$W/logs" "$W/mods"
cp -r "$ROOT/mod/WAFL_LLMCommander" "$W/mods/"
python3 "$ROOT/tools/mock_llm.py" 8799 >"$W/mock.txt" 2>&1 &
MOCK=$!
sleep 1
"$BIN" --mode llm --base-url http://127.0.0.1:8799/v1 --model mock --logs "$W/logs" --mods "$W/mods" \
    --review 0.3 --cooldown 0 ${E2E_ARGS:-} >"$W/bridge.txt" 2>&1 &
BRIDGE=$!
sleep 1
FAKE_DURATION=32 python3 "$ROOT/tools/fake_game.py" "$W/logs" "$W/mods" \
    'ia ping|ia défends-moi|ia donne-moi de la masse|ia mets-toi en tortue|!signal attack 450 60' >"$W/game.txt" 2>&1
sleep 3
kill "$BRIDGE" "$MOCK" 2>/dev/null || true
cat "$W/bridge.txt"
echo "----- jeu -----"
cat "$W/game.txt"
fail=0
for want in "pong" "order defend SO appliqué" "give mass" "posture TURTLE appliqué" "focus air appliqué" "Attaque en zone NE" "promesse de don retirée"; do
    if ! grep -q "$want" "$W/bridge.txt"; then echo "ÉCHEC : « $want » absent de la sortie du pont"; fail=1; fi
done
for want in "SIGNAL alert" "MARQUEUR" "Je t'envoie de la masse." "sur 300 demandés"; do
    if ! grep -q "$want" "$W/game.txt"; then echo "ÉCHEC : « $want » absent du faux jeu"; fail=1; fi
done
# audit de la partie : XML conforme au schéma, réponses et leviers vus
python3 "$ROOT/tools/audit.py" "$W"/logs/*.log --bridge "$W/bridge.txt" -o "$W/audit.xml"
# leviers en outils (défaut) : appels reçus, et réflexion pour le point stratégique seulement
if [ -z "${E2E_ARGS:-}" ]; then
    grep -q "appelle l'outil don" "$W/bridge.txt" || { echo "ÉCHEC : aucun appel d'outil reçu"; fail=1; }
    [ "$(grep -c 'réflexion demandée' "$W/mock.txt")" -ge 1 ] || { echo "ÉCHEC : réflexion jamais demandée"; fail=1; }
    [ "$(grep -c 'réflexion demandée' "$W/mock.txt")" -lt "$(grep -c 'outils proposés' "$W/mock.txt")" ] \
        || { echo "ÉCHEC : réflexion demandée à chaque appel"; fail=1; }
fi
if command -v xmllint >/dev/null; then
    xmllint --noout --schema "$ROOT/tools/audit-1.0.xsd" "$W/audit.xml" || { echo "ÉCHEC : audit non conforme au schéma"; fail=1; }
fi
for want in 'repondu="true"' 'type="give"' 'type="demande"'; do
    if ! grep -q "$want" "$W/audit.xml"; then echo "ÉCHEC : « $want » absent de l'audit"; fail=1; fi
done
python3 "$ROOT/tools/audit.py" "$W"/logs/*.log --bridge "$W/bridge.txt" --format text
if grep -q '"k":"err"' "$W"/logs/*.log; then echo "ÉCHEC : erreur Lua dans le log"; grep '"k":"err"' "$W"/logs/*.log; fail=1; fi
[ $fail -eq 0 ] && echo "E2E OK"
exit $fail
