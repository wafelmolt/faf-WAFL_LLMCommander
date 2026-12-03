#!/usr/bin/env bash
# Copie les XLIFF à jour du mod de traduction (wafelmolt/faf-WAFL_DarkSideI18n, branche main)
# dans bridge/kb/i18n/, embarqués ensuite dans le pont. Usage : tools/sync_i18n.sh
# Nécessite gh connecté avec un accès en lecture au dépôt (ou GH_TOKEN).
set -eu
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
REPO="${I18N_REPO:-wafelmolt/faf-WAFL_DarkSideI18n}"
DEST="$ROOT/bridge/kb/i18n"
mkdir -p "$DEST"
for lang in fr en; do
    gh api -H "Accept: application/vnd.github.raw" "repos/$REPO/contents/xliff/$lang.xlf?ref=main" >"$DEST/$lang.xlf.tmp"
    grep -q "<xliff" "$DEST/$lang.xlf.tmp" || { echo "XLIFF $lang invalide" >&2; rm -f "$DEST/$lang.xlf.tmp"; exit 1; }
    mv "$DEST/$lang.xlf.tmp" "$DEST/$lang.xlf"
done
sha=$(gh api "repos/$REPO/commits/main" --jq '.sha[0:7]')
echo "$REPO@$sha" >"$DEST/SOURCE"
echo "XLIFF synchronisés depuis $REPO@$sha"
