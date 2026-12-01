#!/usr/bin/env bash
# [WAFL] LLM Commander - lance le pont avec le jeu, puis l'arrête à la sortie.
# Auteur : Wafèlmolt
#
# Dans le client FAF (Options de ligne de commande), placer ce script devant la
# commande habituelle, par exemple :
#   bash "/chemin/wafl-llm-run.sh" "/chemin/faf-optimize.sh" %s
# ou, sans script d'optimisation :
#   bash "/chemin/wafl-llm-run.sh" %s
# (« bash » devant : l'archive de la CI ne garde pas les droits d'exécution)
#
# Configuration : ~/.config/wafl-llm/env (voir env.example), lue par bash.
# Journal du pont : ~/.local/state/wafl-llm/bridge.log
set -u

DIR="$(dirname "$(readlink -f "$0")")"
CONF="${XDG_CONFIG_HOME:-$HOME/.config}/wafl-llm/env"
STATE="${XDG_STATE_HOME:-$HOME/.local/state}/wafl-llm"
LOG="$STATE/bridge.log"

WAFL_LLM_BRIDGE=""
WAFL_LLM_ARGS=()
if [ -f "$CONF" ]; then
    set -a
    # shellcheck source=/dev/null
    . "$CONF"
    set +a
fi

# binaire : celui de la config, sinon le plus récent à côté de ce script
BIN="$WAFL_LLM_BRIDGE"
if [ -z "$BIN" ]; then
    BIN="$(ls -t "$DIR"/wafl-llm-bridge-linux* 2>/dev/null | head -n 1)"
fi

mkdir -p "$STATE"
PID=""
# l'archive de la CI perd les droits d'exécution : on les remet
if [ -n "$BIN" ] && [ -f "$BIN" ] && [ ! -x "$BIN" ]; then chmod u+x "$BIN" 2>/dev/null; fi
if [ -n "$BIN" ] && [ -x "$BIN" ]; then
    {
        echo
        echo "=== $(date '+%F %T') : lancement du pont ($BIN) ==="
    } >>"$LOG"
    "$BIN" "${WAFL_LLM_ARGS[@]}" >>"$LOG" 2>&1 &
    PID=$!
else
    echo "=== $(date '+%F %T') : pont introuvable ou non exécutable (« $BIN ») : jeu lancé sans lui ===" >>"$LOG"
fi

stop_bridge() {
    if [ -n "$PID" ] && kill -0 "$PID" 2>/dev/null; then
        kill "$PID" 2>/dev/null
        wait "$PID" 2>/dev/null
        echo "=== $(date '+%F %T') : pont arrêté ===" >>"$LOG"
    fi
}
trap stop_bridge EXIT INT TERM

# le jeu (ou le script d'optimisation), avec tous ses arguments, sans changement
"$@"
exit $?
