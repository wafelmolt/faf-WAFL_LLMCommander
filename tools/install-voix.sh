#!/usr/bin/env bash
# Installe Piper (synthèse vocale hors ligne, programme séparé, non embarqué dans le mod)
# et les 4 voix françaises utilisées par le pont (--tts). Linux ; sous Windows, lancer dans Git Bash.
#   bash tools/install-voix.sh            → ~/.local/share/wafl-llm/{piper,voix}
#   WAFL_VOIX_DIR=/chemin bash tools/install-voix.sh
set -euo pipefail
BASE="${WAFL_VOIX_DIR:-$HOME/.local/share/wafl-llm}"
PIPER_TAG="2023.11.14-2"
HF="https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0/fr/fr_FR"
VOIX=("siwis/medium/fr_FR-siwis-medium" "tom/medium/fr_FR-tom-medium"
      "gilles/low/fr_FR-gilles-low" "upmc/medium/fr_FR-upmc-medium")

get() { # url fichier : échoue bruyamment (404, coupure)
  echo "  ↓ $(basename "$2")"
  curl -fL --retry 3 -o "$2.part" "$1" || { echo "✗ échec du téléchargement : $1" >&2; rm -f "$2.part"; exit 1; }
  mv "$2.part" "$2"
}

mkdir -p "$BASE/voix"
case "$(uname -s)" in
  Linux)  arch=$(uname -m); [ "$arch" = aarch64 ] || arch=x86_64
          pkg="piper_linux_${arch}.tar.gz"; exe="$BASE/piper/piper" ;;
  MINGW*|MSYS*|CYGWIN*) pkg="piper_windows_amd64.zip"; exe="$BASE/piper/piper.exe" ;;
  *) echo "✗ système non pris en charge : $(uname -s)" >&2; exit 1 ;;
esac

if [ -x "$exe" ]; then
  echo "Piper déjà installé : $exe"
else
  echo "Piper $PIPER_TAG → $BASE/piper"
  tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
  get "https://github.com/rhasspy/piper/releases/download/$PIPER_TAG/$pkg" "$tmp/$pkg"
  case "$pkg" in *.zip) unzip -q "$tmp/$pkg" -d "$BASE" ;; *) tar -xzf "$tmp/$pkg" -C "$BASE" ;; esac
  [ -e "$exe" ] || { echo "✗ $exe absent après extraction" >&2; exit 1; }
fi

echo "Voix → $BASE/voix"
for v in "${VOIX[@]}"; do
  n=$(basename "$v")
  for ext in onnx onnx.json; do
    [ -s "$BASE/voix/$n.$ext" ] || get "$HF/$v.$ext?download=true" "$BASE/voix/$n.$ext"
  done
done

echo "✓ Prêt. Essai : wafl-llm-bridge --tts-test QAI \"Votre défaite est calculée.\""
