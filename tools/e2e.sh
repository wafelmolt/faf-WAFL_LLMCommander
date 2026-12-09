#!/usr/bin/env bash
# Test de bout en bout hors jeu : faux LLM + pont + faux jeu (vrai Lua du mod).
# Usage : tools/e2e.sh <binaire du pont>   (nécessite python3 et lupa)
set -eu
BIN="$(readlink -f "$1")"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
W="${E2E_DIR:-$(mktemp -d)}"; mkdir -p "$W"
mkdir -p "$W/logs" "$W/mods"
cp -r "${MOD_DIR:-$ROOT/mod}/WAFL_LLMCommander" "$W/mods/"
MOCK_SHOW_PROMPT=1 python3 "$ROOT/tools/mock_llm.py" 8799 >"$W/mock.txt" 2>&1 &
MOCK=$!
sleep 1
# synthèse vocale : faux Piper et faux lecteur audio, qui notent ce qu'ils reçoivent
mkdir -p "$W/bin" "$W/voix"
cat >"$W/bin/piper" <<'P'
#!/usr/bin/env bash
{ echo "ARGS $*"; echo "TEXTE $(cat)"; } >>"$(dirname "$0")/../piper.txt"
head -c 4410 /dev/zero
P
printf '#!/usr/bin/env bash\ncat >/dev/null; echo lu >>"$(dirname "$0")/../lecteur.txt"\n' >"$W/bin/pw-play"
chmod +x "$W/bin/piper" "$W/bin/pw-play"
for m in siwis-medium tom-medium gilles-low upmc-medium; do
    : >"$W/voix/fr_FR-$m.onnx"; echo '{"audio":{"sample_rate":22050}}' >"$W/voix/fr_FR-$m.onnx.json"
done
PATH="$W/bin:$PATH" "$BIN" --mode llm --base-url http://127.0.0.1:8799/v1 --model mock --logs "$W/logs" --mods "$W/mods" \
    --review 0.3 --cooldown 0 ${E2E_TTS:+--tts --piper "$W/bin/piper" --voix "$W/voix"} ${E2E_ARGS:-} >"$W/bridge.txt" 2>&1 &
BRIDGE=$!
sleep 1
FAKE_DURATION=70 python3 "$ROOT/tools/fake_game.py" "$W/logs" "$W/mods" \
    'ia ping|ia défends-moi|ia donne-moi de la masse|ia mets-toi en tortue|!signal attack 450 60|!mex 120 400|!mex 120 400|!don 300 420|!menace 62 452 20|ia !! défends ma base|!bouge 60 -20|!tueexp 300 200|ia explique-moi la SMD|ia quelle est la portée du monkeylord ?' >"$W/game.txt" 2>&1
sleep 3
kill "$BRIDGE" "$MOCK" 2>/dev/null || true
cat "$W/bridge.txt"
echo "----- jeu -----"
cat "$W/game.txt"
fail=0
for want in "pong" "order defend SO appliqué" "give mass" "posture TURTLE appliqué" "acu push appliqué" "posture TURTLE gardée" "pas de menace aérienne" "Attaque en zone NE" "promesse de don retirée" "research pv_acu appliqué"; do
    if ! grep -q "$want" "$W/bridge.txt"; then echo "ÉCHEC : « $want » absent de la sortie du pont"; fail=1; fi
done
for want in "SIGNAL alert" "MARQUEUR" "Je t'envoie de la masse." "sur 300 demandés" "RM OnBuy armée 2 : acu_hp"; do
    if ! grep -q "$want" "$W/game.txt"; then echo "ÉCHEC : « $want » absent du faux jeu"; fail=1; fi
done
# voix (pont compilé avec --features tts, E2E_TTS=1) : l'IA alliée a le personnage QAI (12)
if [ -n "${E2E_TTS:-}" ]; then
grep -q "fr_FR-upmc-medium.onnx .*--noise_scale 0.15 .*--speaker 1" "$W/piper.txt" 2>/dev/null \
    || { echo "ÉCHEC : voix de QAI jamais synthétisée"; fail=1; }
grep -q "^TEXTE (" "$W/piper.txt" 2>/dev/null && { echo "ÉCHEC : ligne du jeu lue à voix haute"; fail=1; }
[ -s "$W/lecteur.txt" ] || { echo "ÉCHEC : rien joué par le lecteur audio"; fail=1; }
grep -q "personnage de QAI" "$W/mock.txt" || { echo "ÉCHEC : ton du personnage absent du prompt"; fail=1; }
else
grep -q "personnage de" "$W/mock.txt" && { echo "ÉCHEC : ton du personnage envoyé sans la synthèse vocale"; fail=1; }
fi
# points clés : ACU de l'IA avec sa position et son danger (terrestres ennemies du sud-ouest à portée)
grep -q "ACU (commandant) de toi : zone SO (85, 440), santé 70 %, danger faible" "$W/mock.txt" \
    || { echo "ÉCHEC : ACU de l'IA absent des points clés"; fail=1; }
grep -q "je libère mon extracteur en zone SO (120, 400)" "$W/bridge.txt" || { echo "ÉCHEC : libération d'extracteur non annoncée"; fail=1; }
grep -q "\[veille\] alerte de .* regroupée" "$W/bridge.txt" || { echo "ÉCHEC : alertes non regroupées"; fail=1; }
python3 "$ROOT/tools/wafl_decode.py" "$W"/logs/*.log >"$W/decoded.log"
grep -q 'WAFLLLM Z' "$W"/logs/*.log || { echo "ÉCHEC : le mod n'écrit pas en lettres"; fail=1; }
[ -n "${CLASSIC:-}" ] || grep -q '"k":"mem"' "$W/decoded.log" || { echo "ÉCHEC : sonde mémoire du sim absente du log"; fail=1; }
grep -q "erreur dans le jeu" "$W/bridge.txt" && { echo "ÉCHEC : erreur Lua dans le jeu"; grep "erreur dans le jeu" "$W/bridge.txt" | head -3; fail=1; }
grep -q "MARQUEUR « Blob 2[0-9] u\." "$W/game.txt" || { echo "ÉCHEC : blob ennemi non marqué"; fail=1; }
grep -q "MARQUEUR [0-9]* de l'armée 2 retiré" "$W/game.txt" || { echo "ÉCHEC : le marqueur du blob ne suit pas son centroïde"; fail=1; }
grep -q "(120, 400) déjà annoncé" "$W/bridge.txt" || { echo "ÉCHEC : extracteur annoncé deux fois"; fail=1; }
grep -q "(300, 420) pour .* regroupé" "$W/bridge.txt" || { echo "ÉCHEC : don d'extracteur non regroupé"; fail=1; }
grep -q "MARQUEUR « Extracteur T2 donne a" "$W/game.txt" || { echo "ÉCHEC : marqueur du don d'extracteur absent"; fail=1; }
grep -q "\[jetons\] facturés : 1500 en entrée" "$W/bridge.txt" || { echo "ÉCHEC : jetons non journalisés"; fail=1; }
grep -q "outils proposés : \[.*'dire'" "$W/mock.txt" || { echo "ÉCHEC : outil dire absent"; fail=1; }
grep -q "chat IA affiché.*Je réfléchis" "$W/game.txt" && { echo "ÉCHEC : réflexion libre dite dans le chat"; fail=1; }
grep -q "Extracteur pour" "$W/game.txt" || { echo "ÉCHEC : marqueur de l'extracteur libéré absent"; fail=1; }
grep -q "Wafèlmolt accepte la collecte des données" "$W/bridge.txt" || { echo "ÉCHEC : accord de collecte non reçu"; fail=1; }
# veille des menaces : l'ACU de l'IA passe en danger, alerte sans attendre le LLM ; arbitrage entre
# les ACU et la base du joueur, menacés ensemble ; urgence du joueur
grep -q "\[veille\] ACU de .* passe en danger moyen" "$W/bridge.txt" || { echo "ÉCHEC : veille des menaces muette"; fail=1; }
grep -q "Danger moyen : ACU de" "$W/game.txt" || { echo "ÉCHEC : marqueur de la veille absent"; fail=1; }
grep -q "ARBITRAGE : [0-9] points clés menacés" "$W/mock.txt" || { echo "ÉCHEC : tableau d'arbitrage absent"; fail=1; }
grep -q "Tes groupes de combat" "$W/mock.txt" || { echo "ÉCHEC : groupes de combat absents"; fail=1; }
grep -q "URGENCE de Wafèlmolt" "$W/bridge.txt" || { echo "ÉCHEC : urgence du joueur non vue"; fail=1; }
grep -q "Message URGENT de Wafèlmolt : défends ma base" "$W/mock.txt" || { echo "ÉCHEC : urgence absente du prompt"; fail=1; }
# haut fait : expérimental ennemi vu détruit, réaction sans levier
grep -q "\[haut fait\] notre équipe a détruit un expérimental de M28 Ennemi" "$W/bridge.txt" || { echo "ÉCHEC : haut fait non vu"; fail=1; }
grep -q "HAUT FAIT : notre équipe vient de détruire un expérimental" "$W/mock.txt" || { echo "ÉCHEC : haut fait absent du prompt"; fail=1; }
# base de connaissances : fiches d'unités des blueprints, extraits seulement pour les messages concernés
grep -q "\[base\] 2 fiches d'unités chargées" "$W/bridge.txt" || { echo "ÉCHEC : fiches d'unités non chargées"; fail=1; }
grep -q "\[glossaire\] SMD : Strategic Missile Defense" "$W/mock.txt" || { echo "ÉCHEC : glossaire absent du prompt"; fail=1; }
grep -q "\[unité\] Monkeylord : Monkeylord (url0402, Cybran, Experimental Spiderbot).*portée 40" "$W/mock.txt" || { echo "ÉCHEC : fiche d'unité absente du prompt"; fail=1; }
[ "$(grep -c 'Base de connaissances' "$W/mock.txt")" -le 3 ] || { echo "ÉCHEC : extraits ajoutés à des messages sans rapport"; fail=1; }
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
    xmllint --noout --schema "$ROOT/tools/audit-1.1.xsd" "$W/audit.xml" || { echo "ÉCHEC : audit non conforme au schéma"; fail=1; }
fi
for want in 'repondu="true"' 'type="give"' 'type="demande"'; do
    if ! grep -q "$want" "$W/audit.xml"; then echo "ÉCHEC : « $want » absent de l'audit"; fail=1; fi
done
python3 "$ROOT/tools/audit.py" "$W"/logs/*.log --bridge "$W/bridge.txt" --format text
if grep -q '"k":"err"' "$W/decoded.log"; then echo "ÉCHEC : erreur Lua dans le log"; grep '"k":"err"' "$W/decoded.log"; fail=1; fi
# lancement côte à côte (--jeu) : jeu lancé avec ses arguments intacts, code rendu, pont arrêté
printf '#!/usr/bin/env bash\necho "$#:$2" >"%s/jeu.txt"; sleep 2; exit 3\n' "$W" >"$W/jeu.sh"; chmod +x "$W/jeu.sh"
set +e; XDG_STATE_HOME="$W/state" "$BIN" --logs "$W/logs" --mods "$W/mods" --jeu "$W/jeu.sh" /init "a b"; code=$?; set -e
[ "$code" = 3 ] || { echo "ÉCHEC : --jeu rend le code $code au lieu de 3"; fail=1; }
grep -qx "2:a b" "$W/jeu.txt" || { echo "ÉCHEC : --jeu a modifié les arguments du jeu"; fail=1; }
grep -q "pont arrêté" "$W/state/wafl-llm/bridge.log" || { echo "ÉCHEC : pont non arrêté par --jeu"; fail=1; }
grep -q "mode   : echo" "$W/state/wafl-llm/bridge.log" || { echo "ÉCHEC : pont non lancé par --jeu"; fail=1; }
# refus de la collecte des données par le joueur qui fait tourner le pont : le pont reste inactif
mkdir -p "$W/refus/logs" "$W/refus/mods"; cp -r "${MOD_DIR:-$ROOT/mod}/WAFL_LLMCommander" "$W/refus/mods/"
"$BIN" --mode echo --logs "$W/refus/logs" --mods "$W/refus/mods" >"$W/refus/bridge.txt" 2>&1 &
BRIDGE=$!
sleep 1
FAKE_CONSENT=0 FAKE_DURATION=5 python3 "$ROOT/tools/fake_game.py" "$W/refus/logs" "$W/refus/mods" 'ia ping' >"$W/refus/game.txt" 2>&1
sleep 2
kill "$BRIDGE" 2>/dev/null || true
grep -q "tu as refusé la collecte" "$W/refus/bridge.txt" || { echo "ÉCHEC : refus de l'hôte non vu par le pont"; fail=1; }
grep -q "pong" "$W/refus/bridge.txt" "$W/refus/game.txt" && { echo "ÉCHEC : le pont a répondu malgré le refus"; cat "$W/refus/bridge.txt"; fail=1; }
[ $fail -eq 0 ] && echo "E2E OK"
exit $fail
