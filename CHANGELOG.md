# Changelog — [WAFL] LLM Commander

Toutes les évolutions du mod `WAFL_LLMCommander` et du pont `wafl-llm-bridge`.
Format inspiré de [Keep a Changelog](https://keepachangelog.com/fr/1.1.0/). Depuis la 0.1.0-preview, la version est celle du fichier `VERSION` (semver) ; avant, vN (`version` de `mod_info.lua`, suffixe `vN` de l'uid).
Les archives non validées en partie s'appellent `-SNAPSHOT.aaaammjj+SHA`.

## [0.2.0-preview] — 08/12/2026 (non validée en partie)
- `tools/audit.py`: the `creux_ordres` finding (8 min without an applied order) now reports the ACU death tick and the number of orders the game refused inside the gap; a gap after the army's ACU died is level `info` (suffered, not a pilot failure). Game 28244998: 0 HTTP 429, 0 refused batches, 144 LLM calls; the gaps of armies 1 and 3 followed their ACU deaths (armies 3 and 1 at 50:04 and 52:22) and `no force available` refusals.
- **Dynamic state period (issue #75).** The sim announces `state_period` (game seconds, `STATE_PERIOD * STATE_EVERY`) and `trend_secs` (window of the intel trends) in `sim_hello`; the bridge reads them (and updates on every new `sim_hello`) instead of assuming 10 s. Peak reaction = `FEAT_SUSTAIN_SECS` (20 game seconds) instead of 2 states; the peak habit decay is `1 - exp(-period / 245 s)` (= the old 0.96/0.04 at 10 s); the alert text states the real window and a per-minute rate. Sim: trend window = ~15 s of game time (`TREND_SCANS` derived from the period), `CLOSING` threshold scales with the period. Bridge tests run with 5, 10 and 15 s periods. The period is a lobby option (`WAFL_LLM_StatePeriod`: 10 default, 5 or 15 s). Fallback 10 s only for a sim that does not announce it. E2E fixture adapted to the 10 s cadence.
- **Two distributions.** CI now builds a classic archive (debug code removed at build time by `tools/strip_debug.py`: `WAFL_LLM_Bisect` option, bench sets, memory probe, `IntelStage`) and a debug archive (`…+SHA.debug`, everything compiled in). Same binaries, same uid. Markers in Lua: `--#DEBUG-BEGIN/END`, trailing `--#DEBUG`, `--#CLASSIC <code>`. `WAFL_LLM_Debug` (AI chat) is kept in both.
- **Bissection mémoire (test)** : nouvelle option de lobby `WAFL_LLM_Bisect` (`full` par défaut = comportement inchangé ; `state` = état envoyé au pont + sonde, sans leviers ni relevés ACU ; `probe` = sonde seule). Mesure de la partie 28241314 (4 IA pilotées, sans joueur, plantage à 19 min, 3 859 Mo) : tas Lua du sim retenu `ret` 180 → 208 Mo seulement (+28 Mo pour 212 → 866 unités), déchets ≤ 14 Mo, tables du mod petites (`known` ≤ 495, `own` ≤ 395, `khist` 52, `blobs` ≤ 2) alors que les adresses 32 bits montent de ~100 Mo/min : la mémoire du sim côté Lua n'est pas en cause, le surcoût est dans le moteur. Trois parties 4 IA (full / state / probe) localisent la partie périodique responsable.
- **Bissection, résultat des parties `probe` et `state`** : `probe` ~17 Mo/min (= partie sans LLMC), `state` 58 → 99 Mo/min (= `full`) : le coût vient de l'état envoyé au pont (`EmitState`), pas des leviers ni du suivi ACU ; le texte émis ne pèse que 1,4 Mo sur 10 min. Nouveau mode `WAFL_LLM_Bisect = etapes` : comme `state`, avec le renseignement ennemi activé par paliers de 4 min de jeu (0-4 : résumé et production seulement ; 4-8 : + balayage des ennemis `GetUnitsAroundPoint` ; 8-12 : + mémorisation des unités et zones ; ensuite tout). La sonde `mem` ajoute `stage` et `t` (secondes de jeu).
- **Bissection, résultat de `etapes` (28241681)** : pente 28-43 Mo/min aux étapes 1 à 3 (résumé, balayage, mémorisation : le pari « mémorisation » est écarté), puis 55 → 93-100 Mo/min dès l'étape 4 (à partir de ~12 min de jeu) : le coût est dans la partie de `TeamIntel` après la mémorisation (leviers, blobs, points d'intérêt, forces, marqueurs, puissance). `etapes` est affiné : 3 min par palier de 2 à 17 min, étape 4 = + `LeverState` et blobs, 5 = + `Poi`, 6 = + `Forces`, 7 = + marqueurs de blobs, 8 = + `PowerIntel` et `ShareOut`.
- **Correctif probable de la montée mémoire : combinaisons de catégories construites une seule fois** (hypothèse, à valider en jeu). Bissection `etapes` des parties 28241681 et 28241939 : pente ~30 Mo/min jusqu'aux blobs, puis 60-100 Mo/min dès les points d'intérêt, en croissant avec le nombre d'unités, alors que le tas Lua reste à 180-250 Mo. Une combinaison de catégories (`categories.A * categories.B`, `+`, `-`) construit dans le moteur un ensemble de milliers de plans d'unités (Dark Legacy en a beaucoup), hors tas Lua : le ramasse-miettes Lua ne voit pas cette mémoire et la libère tard. `LLMSim.lua` en reconstruisait des dizaines par relevé et par IA (`POI_CATS`, groupes de combat, forces libres, comptages, éclaireurs…). Elles passent par `Memo(clé, construction)` : une seule construction par clé. Aucun changement de comportement. À mesurer : pente de `fa-mem.log` en partie 4 IA, mode `full`.
- **Banc `WAFL_LLM_Bisect = bench`, 2 versions.** 1re (28243317) : un appel moteur isolé par fenêtre de 2 min, ~5 000 appels/s (`GetListOfUnits`, `GetUnitsAroundPoint`, `GetPosition`, `GetBlueprint`, `GetHealth`, `EntityCategoryContains`, combinaison de catégories, `LOG` de 4 × 12 Ko) : aucune fenêtre au-dessus de la base, pente ~17 Mo/min partout, tas du jeu 864 Mo à 20 min : aucun de ces appels ne fait monter la mémoire. 2e version : une fonction réelle du sim par fenêtre de 90 s, appelée 6 fois toutes les 0,5 s (quelques dizaines de fois le rythme normal) : `Poi`, `Forces`, `Blobs`, `PowerIntel`, `TeamIntel`, `EmitState`, résumé + production, puis appel à vide. Aucun envoi au pont, aucune décision ; la sonde `mem` note l'indice de fenêtre (`bench`).
- **Banc `bench` v2 (28243384) : `EmitState` coûte environ 9 Mo de mémoire du moteur par appel.** `Poi`, `Forces`, `Blobs`, `PowerIntel` appelés isolément et en rafale ne font pas monter la mémoire (pente ~17 Mo/min, comme la base) ; `TeamIntel` rafale : +154 Mo/min ; puis la fenêtre `EmitState` (2 à 3 appels/s, soit ~20× le rythme normal) : +1 427 Mo en une minute, plantage à 10 min 36 de jeu. Au rythme normal (1 appel / 5 s) cela fait ~100 Mo/min : c'est la pente observée en `full`. Le coût est donc dans `EmitState` hors `TeamIntel` : `ArmySummary`, `RecentProduction`, ou l'encodage/écriture de l'état. Banc v3 : `EmitState` coupé en `BuildState` (construction) et `Json.Emit` (écriture) ; fenêtres de 90 s dans l'ordre `encode` et `emit` (état réel déjà construit, rejoué), `summary`, `build`, `state`.
- **Bancs sélectionnables.** `WAFL_LLM_Bisect` accepte `bench1` (appels moteur isolés), `bench2` (fonctions du sim) et `bench3` (EmitState découpé ; `bench` reste un alias de `bench3`). `bench4` : même ligne d'état écrite par `LOG` avec des caractères changés (voir résultat bench3). Les jeux de tests restent dans `LLMSim.lua` (`BENCH_SETS`) pour la distribution de débogage.
- **Banc `bench3` (28243455) : le coût est dans `LOG()` de la ligne d'état.** Fenêtre `encode` (encodage seul, ~12/s) : plate (+11 Mo/min) ; fenêtre `emit` (encodage + `LOG` d'une ligne de 7,7 Ko, ~12/s) : +947 Mo d'espace d'adresses en une demi-minute, plantage ensuite. Environ 3 Mo de mémoire moteur par ligne de 7,7 Ko, alors que 12 Ko de `x` (bench1) ne coûtaient rien : le moteur n'aime pas ce contenu. Banc `bench4` pour isoler le caractère fautif.
- **Banc `bench4` (28243492) : le contenu compte, ni les guillemets ni les accolades seuls.** `LOG` de 4 lignes/s de 7,7 Ko : `x` répétés +69 Mo/min, `x` uniques +79, ligne d'état sans guillemets +721, sans accolades/crochets +704 (le brut, 5e fenêtre, jamais atteint : fin de partie). Base ~10 Mo/min. `bench5` : lignes de 2 Ko par classe de caractères (alphanumérique, espaces, ponctuation, chiffres, lettres) et `SPEW`/`WARN`.
- **Banc `bench5` (28243525) : le coût suit la variété du contenu, pas la taille.** 4 lignes/s de 2 Ko, en Mo/min (base ~12) : `x` ≈0, chiffres seuls (212 car.) ≈0, lettres seules (927 car.) +21, `SPEW` ≈0 (filtré ?), alphanumérique mêlé +80, avec espaces +70, ponctuation seule (861 car.) +139, `WARN` +141, brut +185. Banc `bench6` (demande de Thibaud) : même source de 1 500 octets encodée en hex, base 16 lettres, 26, 36, 52, 58, 62, 64, plus le brut.
- **Banc `bench6` (28243636) : les lettres seules coûtent ~5× moins que le JSON brut.** Mo/min par 360 Ko/min de source, base ~12 retirée : 16 lettres +22, base 52 +22, base 26 +47, brut +115, base 64 +138, hex +204, base 58 +211, base 62 +219, base 36 +225 (tout alphabet qui mêle chiffres et lettres est pire que le brut).
- **Lignes du sim écrites en lettres seules.** `Json.Emit` écrit `WAFLLLM Z<base 52>` (3 octets → 5 lettres, remplissage nul retiré) au lieu de `WAFLLLM {json}`, pour cesser de nourrir la mémoire du `LOG` du moteur. Le pont (`follow.rs`, tests) et `tools/audit.py` (`tools/wafl_decode.py`) lisent les deux formats ; l'E2E vérifie le nouveau. À valider par une partie `full` (pente attendue bien sous les 60-100 Mo/min d'avant).
- **Partie `full` 28243987 (22 min, 4 IA, lettres seules) : pente ~25 Mo/min** (60-100 avant, ~15 sans LLMC), 0 erreur de décodage. Reste : l'état (6,4 Mo de log, ~10 Mo/min) → un état toutes les 10 s au lieu de 5 s (`STATE_EVERY = 2` ; leviers et relevés ACU restent à 5 s). Côté pont : texte d'alerte « depuis le dernier état (10 s) », décroissance de l'habitude de pic 0,96 (au lieu de 0,98) pour garder ~5 min. Reste à faire : compenser le delta de cadence dans les calculs du pont (issue).
- **Sonde mémoire du sim** (mesure seule, aucune décision changée ; constat : 28240761, 4 IA pilotées sans joueur, 3 980 Mo d'adresses 32 bits à 28 min, tas Lua 1 164 Mo, contre 2 490 Mo et 800 Mo dans 28240963 sans LLMC ; mêmes 4 IA M28, observateur, cap 750 : la seule différence de mods est LLMC, mais le tas Lua n'explique qu'environ 360 Mo des ~1 500 Mo d'écart) : `LLMSim.lua` journalise `k:'mem'` toutes les 60 s : `heap` (Ko Lua, `gcinfo()` : le `collectgarbage('count')` de Lua 5.4 n'existe pas en Lua 5.0), `units` (unités vivantes, toutes armées), effectif de chaque mémorisation du mod (`known`, `own`, `built`, `acu`, `khist`, `blobs`, `intel`, `profiles`, `gift`, `mark`, `scout`). Avec l'option `WAFL_LLM_Debug` on, un ramasse-miettes complet précède une 2e mesure `ret` (tas retenu hors déchets). À lire sur la prochaine partie : si `ret` et les effectifs restent plats pendant que `fa-mem.log` monte, le mod n'est pas en cause côté Lua.
- **Audit : journal du pont coupé par partie** (le `bridge.log` est cumulatif entre parties et se copiait en entier) : `tools/audit.py` ne lit que la section de la partie auditée (de `[pont] === partie : …game_N.log ===` à la prochaine ligne `===` : autre partie, arrêt ou relance du pont ; avant, l'arrêt du pont et les parties suivantes de la même session polluaient la dernière section). Nouvelle option `--bridge-out FICHIER` : écrit l'extrait (en-tête de lancement + réglages + section de la partie), à envoyer à la place de tout l'historique ; sans `--bridge`, lit `~/.local/state/wafl-llm/bridge.log`. Format XML inchangé : schéma 1.1 conservé.
- **Correctif : `LLMSim.lua` ne se chargeait plus** (partie game_28240501, archive SNAPSHOT.20261208+9fb8a4e : `llmsim.lua(902): 'then' expected near '%'`, donc aucun état envoyé au pont). Le moteur FA utilise Lua 5.0, sans opérateur `%` : `PowerIntel` (#69) utilise désormais `q - math.floor(q / n) * n` (valable en Lua 5.0 comme en 5.4, le banc de test hors jeu n'a pas `math.mod`). Les tests hors jeu (lupa, Lua 5.4) ne pouvaient pas le détecter. Aucun autre `%` arithmétique dans `mod/`.
- **Test de chargement sous Lua 5.0** (le moteur de FA est un Lua 5.0 modifié, pas le 5.4 de lupa ; PR #69 passait ses tests mais `LLMSim.lua` ne se chargeait pas en jeu à cause de `%`, corrigé en PR #70) : `tools/check_lua50.sh` compile Lua 5.0 (dépôt lua/lua, tag v5.0) et fait `loadfile` sur tous les `.lua` du mod ; étape CI avant les autres tests. Limite : syntaxe seule, les tests lupa (5.4) restent à porter.
- **Mesure des rapports de force** (issue #66, étape 1 validée par Wafèlmolt le 08/12 : mesures seules, AUCUNE décision modifiée) : nouveau `lua/sim/LLMPower.lua` (fonctions pures, `tools/test_power.py`, 21 tests Lua via lupa) et champ `power` dans l'état de chaque IA pilotée, une mesure tous les 3 relevés (15 s). Trois classes par camp : sol (PV + bouclier mobile, DPS sol), air (aéronefs armés contre le sol), aa (toutes unités armées contre l'air) ; pour chacune n, PV réels (recherche comprise, santé appliquée), DPS soutenu (dégâts × salve ÷ cycle, sans mort, nucléaire ni contre-mesure), `o` = salve de l'arme sol à plus grande portée, `r` sa portée. Rapports en loi linéaire (N h d = H D / N) et quadratique (√(H D)), mélange géométrique pondéré par la confiance `c` (part de la force ennemie vue, `VisShare`) : linéaire si peu d'information, quadratique sinon ; `est` = force ennemie estimée (vu ÷ c, plafond ×10), `r` = rapport contre l'estimé, `rv` contre le vu seul ; détail par zone. Supply (si actif) : facteur α = cadence selon la réserve (table de `SupplyConfig.Levels`, copie de secours), ACU exclu de la mesure (voir #67), batterie moyenne et unités à sec des deux camps, relais ennemis vus ; pas d'attrition M(t). Limites : bonus de dégâts de recherche non pris en compte ; PV ennemis lus dans le moteur (max réel, santé au dernier contact). `tools/power_calibrate.py` rejoue des logs de partie et compare chaque prédicteur (effectifs, linéaire, quadratique, mélange, simulation d'Euler 1 s sur 180 s) au bilan des pertes à 3 min (rho de Spearman, signe juste). Base mesurée sur game_28239085 : les effectifs seuls ne prédisent rien (rho −0,02, signe juste 50 % sur 830 fenêtres). Le champ `power` n'est pas encore dans l'audit XSD (à ajouter si la mesure se confirme utile).
- **Valeur de l'ACU : mesures seules** (issue #67, étape 1 validée par Wafèlmolt le 08/12 ; AUCUNE décision modifiée). Le coût en masse ne suffit pas (Legacy ACU peut être très déséquilibré, certaines améliorations n'ont pas de lien linéaire coût/puissance) : le sim journalise (`LLMSim.lua`, section « Mesure de la valeur des ACU », relevé toutes les 5 s) : 1) `k:'acu'` par ACU (création, chaque changement d'amélioration, puis toutes les 60 s) : liste des améliorations avec coût en masse et CLASSE (table `ACU_CLASSES` : dps, survie, mobilité, eco, build, intel, stratégique, inconnue, avec un coefficient de valeur tactique par masse, valeurs initiales à calibrer), coût total, valeur tactique, PV, DPS soutenu des armes d'après les blueprints (hors anti-air, mort, tir manuel ; les bonus d'amélioration appliqués par buff n'y sont pas), puissance `s` = racine(PV max × DPS), blueprint et drapeau `legacy` (heuristique : identifiant commençant par `g`) ; 2) `k:'acu_death'` à chaque mort d'ACU (callback `OnKilled`, repli par le relevé), 12 s après pour laisser exploser : masse détruite par l'armée de l'ACU pendant la fenêtre, son rythme normal (derniers 60 s), estimation de l'explosion = détruit − rythme normal, valeur de perte (`ACU_BASE_MASS` 4000 + coût des améliorations, × `ACU_VICTORY_MULT` 3 si l'option de lobby `Victory` vaut `demoralization`), bilan net, PV au dernier relevé, ennemis à 40 et leur masse, poussée d'ACU active. La puissance au combat (`s`, valeur tactique) reste séparée de la valeur de perte (condition de victoire). `tools/audit.py` / `audit-1.1.xsd` (ajouts facultatifs, schéma 1.1 non encore figé) : élément `acus` (relevés et morts), constats `acu_perte_deficitaire` et `acu_amelioration_inconnue`, lignes dédiées du format texte. À faire après mesures sur 2 à 3 parties : calibrer les coefficients et la base, y brancher le modèle S de l'issue #66, puis (plus tard) hauts faits nets des pertes. Testé hors jeu (bouchons Lua + audit sur un log synthétique, validation XSD) ; le callback `OnKilled` et les noms d'améliorations réels sont à vérifier en jeu (un `acu_death` avec `how:"releve"` signale que le callback n'a pas joué).
- **Bilan des pertes en direct et diversité des objectifs** (audit 1.1 de la partie 28239085 : MCS500 a laissé 11 min sans ordre de 23:44 à 35:25, 26 661 de masse perdue contre 13 554 détruite ; 14 ordres sur 22 visaient la zone C) : le pont calcule dans « Constats calculés par le pont » (nouveau `bridge/src/trade.rs`, 4 tests) : 1) le bilan sur 3 min glissantes de l'équipe de l'IA, masse détruite (compteur moteur `kmass`) contre masse perdue (= `kmass` des armées adverses), avec le rapport chiffré ; PERTES DÉFAVORABLES dès 1 500 perdue et plus de 1,5 perdue pour 1 détruite, avec le conseil de replier (`defendre`) ou de changer d'objectif ; sinon une simple ligne de bilan si au moins 1 500 de masse ont été échangés ; 2) OBJECTIFS TROP UNIFORMES quand au moins 6 ordres appliqués des 15 dernières min dont 60 % ou plus visent la même cible (zone, blob ou base) : conseil de viser une base, un expérimental ou un lance-missiles des points clés ennemis. Le bilan est celui de l'équipe (le moteur ne donne pas les pertes par armée). À mesurer en jeu : l'IA se replie ou change-t-elle de cible ? Vérifier les seuils sur la partie 28239085.
- **Décision par équipe** (audit game_28239085 : les IA d'une même équipe reçoivent le même renseignement et décidaient en double — focus normal des 4 IA entre t=4821 et 4971, 4 frappes sur la zone C entre t=8750 et 8942 ; outils `role` et `consigne` : 0 appel) : le point stratégique autonome n'est plus lancé par IA mais **par équipe** (mode outils, au moins 2 IA pilotées vivantes avec pilote M28/DLAI). Un seul appel au LLM, décidé par l'IA dont le minuteur arrive, décrit l'équipe (section « ÉQUIPE D'IA À PILOTER » : rôle, forces, leviers de chaque IA) et répartit les ordres. Tous les outils d'action reçoivent un paramètre facultatif `ia` (pseudo de l'IA qui exécute) ; le pont vérifie chaque ordre avec les contraintes de l'IA visée (pilote, force libre, délai d'ordre, éclaireur libre). L'outil `role` est demandé en premier ; répartition d'office du pont en secours s'il n'est pas appelé. `consigne` est retiré dans un point d'équipe (l'ordre direct `ia` la remplace sans second appel) ; elle reste pour les demandes et alertes. **Garde-fou, sans délai** (condition de performance) : une frappe autonome (point stratégique, alerte) vers une cible déjà frappée par une autre IA de l'équipe, décidée dans une autre requête, est refusée si cette frappe perd (au moins 500 de masse détruite par les deux camps depuis son départ, `JOIN_EVIDENCE`, et masse tuée par le camp < masse tuée par l'adversaire), ou si elle n'a ni engagé le combat ni progressé (poussée < 30 %, `JOIN_PUSH`). Un renfort vers une frappe qui gagne (K/D ≥ 1) ou qui avance est permis. Les renforts d'une même décision d'équipe passent toujours : c'est ainsi que s'organise une attaque coordonnée (un point d'équipe désigne la même cible à plusieurs IA). Jamais pour un joueur. **Poussée géographique** : le sim exporte `levers.strike_push` (progression en % du barycentre des unités terrestres de combat de l'IA vers la cible depuis son dernier ordre `frapper`, `ForceCentroid`/`StrikePush` dans `LLMSim.lua`). Coût attendu : ~1 appel de point stratégique pour N IA au lieu de N. Une IA seule dans son équipe : comportement inchangé. À mesurer en jeu : nombre d'appels `[llm] … (point d'équipe)`, appels `role`, doublons de frappes (audit), refus « sans combat mesuré » / « perd » (journal `[levier]`).
- **Écart aérien → `focus air` conditionné à la létalité** (partie game_28239085 : équipe 2+4 avec 2-10 avions contre 16-30 réels chez l'ennemi, aucun `focus air` posé) : le pont ajoute le constat « ÉCART AÉRIEN » (dès 8 min, avions vus × `AIR_INTEL_MARGIN` 1,5 ≥ 8 et ≥ 2× les nôtres). Si l'air ennemi est létal (≥ 4 avions de l'équipe perdus en 5 min, nouveau compteur `built.air_lost5` du sim) il conseille `focus air` ; sinon il dit de NE PAS le poser (l'ennemi a des avions mais n'en fait rien). Le sim accepte désormais `focus air` sur létalité avérée (≥ 4 pertes en 5 min, `AIR_LOST_MIN`) en plus de ≥ 6 avions vus près des bases (qui sous-estimait l'air). L'air ennemi estimé = vu ÷ part vue de l'air (`share.air` du sim, PR #62, plancher 0,1) ; `AIR_INTEL_MARGIN` 1,5 seulement en repli sans `share`. À mesurer en jeu : `focus air` posé quand l'écart est fort.
- **Hôte observateur (expérimental)** : option de lobby `WAFL_LLM_ObserverHost` (défaut off). On : un poste observateur (focus -1) lit l'inbox et envoie ses lots par SimCallback, sans fenêtre de consentement ; le pont l'annonce (`ui_hello.observer_host`). Le répartiteur FAF et `Callbacks.WAFL_LLM` n'exigent aucune armée, mais la livraison du SimCallback d'un observateur par le moteur n'est PAS vérifiée : test réel requis (un `ack` doit revenir dans le log ; sinon le moteur ignore l'observateur).
- **Réflexion moins systématique** (mesure ci-dessous : ~4-5 s par point avec réflexion contre ~1 s sans) : un point stratégique autonome sur 3 réfléchit par IA (`REVIEW_THINK_EVERY`, le premier réfléchit), les autres répondent sans réflexion (libellé `[llm] … (point stratégique)`) ; effort de réflexion OpenAI/OpenRouter `low` → `minimal`.
- **Mesure de latence** : la ligne `[llm] fini` du pont ajoute `, fournisseur <hébergeur amont / modèle servi>` (champs `provider` et `model` du flux OpenRouter) ; l'audit (`tools/audit.py`, schéma 1.1, ajouts facultatifs) donne par type d'appel (avec ou sans réflexion) la médiane et le max du premier texte, les jetons du prompt estimés et les jetons d'entrée facturés, plus l'attribut `fournisseur` ; nouveau type d'appel `fait` (hauts faits, avant : classés « demande »).
- **Outil `ordre` retiré sans force libre** (partie game_28237596 : 5 frappes sur 7 refusées « aucune force disponible », la pause de 60 s ne jouait qu'après le refus) : le sim expose `levers.free_force` = unités terrestres de combat terminées (hors ACU, ingénieurs) sans ennemi vu à moins de 90, comme `LaunchFist` de DLAI ; le pont retire l'outil `ordre` sous 4 unités (DLAI exige 4 pour défendre, 6 pour frapper/tenir) et l'indique dans « Tes leviers » (entre 4 et 5 : défendre seulement). Le repli après refus (60 s) reste. À mesurer en jeu : refus « aucune force disponible » attendus à ~0.
- **Constats « économie faible » et « ingénieurs perdus »** (partie game_28237596 : revenu de masse à 34 % de la moyenne des IA ennemies, 55 ingénieurs perdus sur 61, levier `eco` posé seulement à 3 h 22 de jeu) : le pont calcule dans l'état envoyé au LLM une section « Constats calculés par le pont ». ÉCONOMIE FAIBLE : dès 8 min de jeu, revenu de masse de l'IA < 50 % de la moyenne des IA ennemies vivantes (seul le pourcentage est donné) → conseil levier `eco`. INGÉNIEURS PERDUS : au moins 5 pertes dans les 5 dernières minutes, ou ≥ 10 pertes et ≥ 60 % des ingénieurs construits → conseil `defendre` sur la base (et `eco` si l'économie est déjà faible). Le sim compte maintenant, par armée pilotée, les ingénieurs construits et perdus (`built.eng_total`, `eng_lost`, `eng_lost5`). À mesurer en jeu : l'IA pose-t-elle `eco` plus tôt ?
- **Garde-fou offensif** (partie game_28237596, t=6657 : posture RUSH avec 16 unités terre contre 53 à 117 réelles ; doctrine offensive de la PR #34 trop forte) : le sim (`OffenseGuard`, `LLMSim.lua`) refuse la posture `rush` et l'ordre `frapper` quand les forces mobiles de l'IA (hors ingénieurs, ACU, SACU) sont sous la moitié des ennemis estimés. Estimation = ennemis mobiles vus depuis moins de 30 s × 2,0 (marge d'erreur du renseignement : terre ~20 % vu, donc le décompte est un minimum). Constantes `RUSH_MIN_RATIO` (0,5) et `INTEL_MARGIN` (2,0). Aucun ennemi vu : pas de refus. Le refus est annoncé à l'IA (« forces trop faibles : N unités contre M ennemis vus »). Au-dessus du seuil, tout reste permis : l'esprit punitif est conservé. Tourner les constantes après mesure en jeu.
- **Renseignement partiel compensé** (audit game_28239085 : part vue 27-46 % terre, 11-50 % air ; RUSH à t=5443 avec 89 terre contre 134 réels dont 36 vus, t=12459 avec 274 contre 316) : le sim mesure par IA la part des unités mobiles ennemies (terre, air, mer) connues de l'équipe (vues depuis moins de 30 s par un membre quelconque de l'équipe, IA ou humain : union de la vision de l'équipe, `TeamVisible` ÷ total réel, lissée, ignorée sous 10 unités). `OffenseGuard` estime les forces ennemies = vu ÷ part vue par catégorie (plancher 0,1 ; expérimentaux comptés tels quels) à la place de la marge fixe ×2 (`INTEL_MARGIN`, gardée en repli tant que la part n'est pas mesurée). L'état d'intel porte `share` ; le pont ajoute au prompt « Renseignement partiel : on ne voit que … » et « Forces ennemies ESTIMÉES (vu ÷ part vue) … Compare tes forces à ces estimations ». À mesurer en jeu : refus de rush ajustés, l'IA cesse-t-elle de répéter « nos forces dépassent ce qu'on voit » ?
- **Levier `eclaireur ZONE`** (outil, demande d'un joueur et point stratégique ; refusé en alerte, sur signal, et pour une IA vanilla) : envoie une unité d'éclairage libre (catégorie SCOUT, air d'abord, la plus proche de la zone) au centre de la zone par un simple ordre de déplacement du sim (aucun appel à M28/DLAI, qui peut ensuite reprendre l'unité). Garde-fous : un envoi par zone toutes les 90 s, un ordre toutes les 8 s par IA, l'unité n'est pas renvoyée avant son arrivée estimée, signal « déplacement » posé sur la carte. Le sim compte les éclaireurs libres (`levers.scouts`) : à 0, le pont retire l'outil et l'indique dans « Tes leviers ». Partie game_28237069 : renseignement terre 18 %, « ia fouille côté NE » sans effet. Consignes : on n'écrit plus « pas d'éclaireur ». `tools/audit.py` ne signale plus l'éclaireur comme levier manquant. À mesurer en jeu : M28 peut annuler l'ordre en réaffectant l'unité.
- `tools/audit.py` / schéma `tools/audit-1.1.xsd` (remplace 1.0, ajouts facultatifs, même espace de noms) : pour chaque ordre, pertes en masse de chaque camp dans les 3 min après et avant (`pertesNous`, `pertesAdversaire`, `…Avant` ; pertes d'un camp = masse tuée par l'autre, compteur `kmass`) ; élément `creux` = plus de 8 min sans ordre appliqué (constat `creux_ordres`) ; attribut `faible` et constat `frappe_zone_faible` pour une frappe vers une zone où au plus 1 ennemi mobile est vu. Testé sur game_28237069.
- **Pilotage des IA ennemies** (demande de Wafèlmolt, 07/12) :
  - ~~Option `--ennemis`~~ **retirée** (08/12) au profit de l'option de lobby `WAFL_LLM_Piloted` (« LLM Commander : IA pilotées » : allies par défaut, none, team1, team2, all), lue par le sim, annoncée dans l'état (`piloted`, et `piloted` par armée) ; le pont s'y conforme. L'action `enemies` n'existe plus. Un poste observateur ne peut toujours pas héberger le pont (faisabilité SimCallback non vérifiée). `tools/audit.py` : section « Comparaison A/B » (pilotée oui/non par IA : revenu de masse 10-25 min, unités finales, masse détruite, survie). Ancien texte :. Autonomie seulement : points stratégiques, alertes, hauts faits, jamais d'ordre de chat. Auparavant, seules les IA ayant un allié humain étaient pilotées (équipes hybrides comprises, sans pouvoir recevoir de chat de leur humain, puisque le pont ne lit que le chat de l'hôte).
  - Isolation entre équipes : chaque entrée d'historique du chat porte sa visibilité (chat d'équipe = équipe de l'auteur) ; les phrases des IA entrent dans l'historique dès qu'elles sont dites (le chat des équipes ennemies n'arrive pas au log de l'hôte). Le renseignement était déjà limité à l'équipe de l'IA.
  - Nouvel outil `consigne` (Request/Alert/Review) : une IA donne une consigne à un allié IA (frapper, défendre, tenir, production, posture). Canal interne du pont : l'allié la reçoit comme un message de joueur, avec ses leviers (sans don) ; pas de consigne en chaîne ; une toutes les 30 s par IA.
  - Option de lobby `WAFL_LLM_Debug` (section « AI Options », `lua/AI/LobbyOptions/lobbyoptions.lua`, lue par le sim) : équipes 100 % IA muettes par défaut ; en debug elles parlent en chat « tous » et les consignes s'affichent. Équipes avec humain : inchangé (chat d'équipe). Le sim annonce l'option dans l'état (`debug`).
  - Coût et saturation : `--parallele N` (défaut 2) limite les appels automatiques simultanés ; un 429 suspend les appels automatiques le temps d'attendre ; le budget (`--budget`, `--max-requests`) reste commun à toutes les IA. Un point stratégique n'attend plus qu'aucune alerte ne parte (plusieurs IA pilotées).
- **Routage des demandes entre IA alliées** (retour du 07/12 : la première IA alliée recevait tout) : `ai_for` choisit l'IA dont le pseudo est cité dans le message ; sinon alternance entre les IA alliées vivantes du joueur (compteur par joueur). Les signaux (pings) suivent la même règle. Le critère « IA la plus proche » n'est pas retenu : l'état envoyé ne porte pas de position d'armée, seulement la zone de départ.
- Retrait de la mention « prototype » : nom du mod `[WAFL] LLM Commander`, description, commentaire de `mod_info.lua`, `bridge/Cargo.toml` et README. uid et version inchangés.

## [0.1.0-preview] — 07/12/2026 — première pré-version (ex-v14)
Le mod passe de la numérotation vN à la version sémantique : `version = 0.1` dans `mod_info.lua`, uid `…7f2e9d3cv0-1-0`, fichier `VERSION` = `0.1.0-preview`, étiquette `v0.1.0-preview`, Release en pré-version (décision de Wafèlmolt, 07/12). Contient tout ce qui suit et l'historique v14 ci-dessous.

- **Détection du type de pilote de chaque IA** (audits 28235007 et 28235146 : leviers refusés en boucle, et réponse fausse « prudence normale » à « replie l'acu » alors que le levier `acu` était refusé) : au démarrage le sim détecte `m28` (`brain.M28AI`), `dlai` (`DLAIBrain.WAFL_SetPhase` et `DLAIAttack.PingOrder` présents, sans M28) ou `vanilla`, et l'envoie dans l'état des leviers (`ai_kind`, tracé dans le log). Le pont ne donne au LLM que les outils utilisables : `dlai` perd `production`, `acu`, `eco` ; `vanilla` ne garde que `recherche`, `don`, `dire`. Le prompt n'évoque plus « pilote DLAI » pour une IA vanilla : une consigne dit qu'elle ne peut rien faire d'autre et doit le dire franchement. État d'un mod plus ancien sans `ai_kind` : traité comme `m28`.
- **Frapper les groupes ennemis vus** (game_28234580 : 0 `frapper`, 9 `defend` refusés sur 14) : l'outil `ordre` accepte `frapper` avec un numéro de blob (`frapper blob N`, `frapper bN`) ou une zone, au point stratégique et en alerte automatique (plus seulement sur demande d'un joueur). Une frappe décidée seule exige des ennemis mobiles vus : blob suivi (position du dernier relevé, de l'équipe) ou zone avec centroïde ; sinon refus explicite. `defendre`/`tenir` restent refusés au point stratégique, `tenir` en alerte. Consignes : le combat rapporte des points de recherche, ne pas rester passif face à un groupe vu si la force n'est pas nettement inférieure ; l'alerte préfère frapper un groupe vu et réserve `defendre` aux zones sans ennemi visible.
- Correctif `tools/audit.py` : plantage `'list' object has no attribute 'get'` quand le Lua encode une entrée `near` vide en liste `[null, …]` (partie 28234580). Les entrées non-dict sont ignorées.
- **Levier `recherche`** (outil, Request/Review/Signal) : met en file UN niveau d'une recherche de points de vie de Research Mode pour l'IA (`pv_acu`, `pv_terre`, `pv_air`, `pv_marine`, `pv_base` = `acu_hp`, `land_hp`, `air_hp`, `navy_hp`, `base_hp`), via `OnBuy` de `modules/sim/control.lua` de RM (garde toutes les règles de RM : recherche coupée au lobby, paliers, plafond de file). Une demande toutes les 90 s par IA, réservé aux IA. Demande de Wafèlmolt (07/12) : l'ACU est puissant mais fragile en début de partie, les PV de recherche le renforcent. Les RP se paient au fil de l'eau (même pot que les paliers) : à mesurer en jeu.

- **Coordination des IA alliées** (partie game_28234580) : chaque IA voit la posture et la production en cours des autres IA alliées pilotées ; hystérésis de 10 min : une IA ne change pas de posture dans les 10 min après la précédente (refus du pont, annoncé dans « Tes leviers »). Le levier `eco` compte aussi : il force la posture TECH côté jeu (constaté game_28234777, 12 changements dont 5 par eco hors hystérésis).
- **Répartition des rôles entre IA alliées** : nouvel outil `role` (attaque | soutien). La première IA qui parle répartit, l'autre prend l'inverse (verrou 10 min, validité 20 min) ; l'état envoyé au LLM contient la section « RÔLES DES IA ALLIÉES » ; le point stratégique pousse l'attaquant à des frappes régulières (le combat rapporte des points de recherche). Partie 28234777 (build 48ceb99) : 0 appel de `role` sur 20 points stratégiques, postures toujours jumelles ; le pont répartit donc d'office au premier point (attaque = plus d'unités de combat) et refuse un rush au soutien / une tortue à l'attaquant. Mesure partie 28234580 : gains de RP ≥ 48 k côté ennemi (3 IA) contre ≥ 10 k côté allié (2 IA + joueur), masse détruite 209 k contre 88 k.
- Événement `supply_energy` (SupplyNetwork DLAI Compat) : ajouté à l'historique de l'IA concernée quand l'énergie manque pour son réseau de ravitaillement.
Feuille de route validée le 03/12/2026 (à partir de la 0.1.0-preview) :
- **Recherche vectorielle** pour la base de connaissances, si le plein texte ne suffit pas en partie
  (modèle proposé par Wafèlmolt : lightonai/modernbert-embed-large, français et poids à vérifier).
- **DuckDB** pour stocker les états de partie (tendances, audit), plus tard.
- **v1.0 stable** : étiquette et Release après une partie réelle réussie.
- En suspens : synthèse vocale (services payants à évaluer), levier repli.

## [v14, historique intégré à 0.1.0-preview] — 02-03/12/2026 — Points clés, veille des menaces, hauts faits, base de connaissances, collecte des données
Archives v14-SNAPSHOT successives, même version du mod tant qu'elle n'est pas validée en partie.
### Corrigé et ajouté (retours game_28232936, 07/12 : « IA alliée faible et passive »)
Diagnostic : `FinDePartie/28232936/DIAGNOSTIC.md` (économie de l'IA pilotée écrasée par DLAI, tortue choisie par DLAI puis reconduite, ACU jamais à plus de 107 de sa base, blobs fantômes).
- **Levier `eco`** (outil, Request/Review/Signal) : priorité à l'économie N min (≤ 10) : phase DLAI TECH + orientation de production « tech » et drapeau `WAFL_EcoUntil` lu par le Coop Patch (pas de poing sur signal d'allié pendant ce temps). Regroupe des réglages existants : effet à mesurer en jeu (revenu de masse comparé dans l'audit).
- **Levier `acu`** (avancer / normal, N min) : l'ACU est le relais mobile des unités militaires (début comme fin de partie) et reste l'unité de combat la plus puissante avec DarkLegacy et LegacyACU ; l'avancer à portée de ses groupes ne dépend pas de la zone calme (revue de Wafèlmolt). Drapeau `WAFL_ACUPushUntil` lu par le Coop Patch (M28ACU : fuite sur menace ≥ 3× l'alliée au lieu de 1×, seuil d'upgrades à 1, fuite sur PV bas inchangée). Corrige l'ACU immobile 9 min à PV 100 %. Engagement **gradué** (revue de Wafèlmolt : pas d'indicateur binaire) : un risque continu 0..1 (danger sur l'ACU, blob ou ACU qui approche, PV, fragilité avant 15 min : PV de départ faibles, explosion d'un ACU ennemi) fixe la marge de fuite du Coop Patch (`WAFL_ACUPushRatio`) de 3,0 × la menace alliée sans risque à 1,0 (prudence normale) au risque maximal, sans refus. Le Coop Patch met aussi en tête les améliorations de PV/bouclier/régénération faisables avant 20 min.
- **État exposé au LLM** : phase DLAI courante (`dlai_phase`) et depuis quand, imposée par lui ou choisie par le diagnostic de DLAI ; `acu_push_s`, `eco_s`. Une tortue peut se renouveler si sa raison persiste (consigne de Wafèlmolt) : on ne l'interdit pas.
- **Blobs fantômes** : seules les unités vues depuis moins de 10 s comptent (30 s avant : un groupe qu'un joueur venait de détruire restait signalé) ; regroupement par densité point à point (type DBSCAN : voisines à moins de 30, au moins 4 voisines) au lieu de cases chaînées : une colonne se scinde quand sa densité chute et se recolle quand elle remonte. Seuil numéraire dynamique `BlobMinUnits` (revue de Wafèlmolt) : 20 de base, croît avec le revenu de masse du camp le plus riche et avec le rapport ennemi / allié des capacités de production (revenu de masse et usines, chacune comptée 1 + 0,5 par stockage de masse adjacent, car DarkLegacy booste ces usines ; borné 12 à 80). Médiane mesurée sur la partie : 78 unités par blob.
- **Ordre défendre/tenir refusé sans ennemi** : au moins 1 ennemi mobile vu à moins de 100 de la cible, sinon le pilote DLAI défend seul (2 gardes de 40 s données à une zone vide dans game_28232936).
- **Production air conditionnée** : refusée sauf si au moins 6 avions ennemis sont vus à moins de 150 d'une base de l'équipe (8 avions construits en 15 min de « focus air » face à un air peu létal). Le prompt du point stratégique renvoie vers `eco` quand la masse est à 0 %.
- **Audit** : les pauses du joueur ne comptent plus comme du jeu lent (faux « 0,36x » : 6,5 min de pause) ; nouveaux constats `economie_faible` (revenu de masse < 50 % de celui des IA ennemies, 10-25 min), `ingenieurs_perdus` (≥ 60 % perdus) et `tech_bloquee` (0 T2/T3 face à des ennemis qui en ont ≥ 10), lus dans le JsonStats de fin de partie.
- Dons de mex conditionnels et refus des signaux d'allié à ratio < 1:4 : Coop Patch (autre fil), non repris ici. Centre logistique inchangé (sert aussi de relais, décision de Wafèlmolt).

### Ajouté (issue #37, 07/12)
- **Vecteurs d'approche des blobs** : le danger d'une unité d'un blob suivi (≥ 2 relevés, ≥ 1,5 u/s) vient du vecteur du blob : cap vers le point, distance de passage minimale (CPA ≤ portée + rayon du blob + 20) et temps d'arrivée ≤ 60 s. Un blob qui longe, s'éloigne ou se masse est un **risque**, plus un danger. Unités isolées et blobs non suivis : test par unité inchangé.
- **Projections simultanées avec probabilités** : chaque blob en marche reçoit `proj` = jusqu'à 3 objectifs de l'équipe (ACU, Centre, SML, SACU, exp., bases, postes ; objectifs à < 60 fusionnés) avec probabilité (gaussienne sur la distance de passage, incertitude = rayon + 12 % de la distance, ×1,5 si suivi < 3 relevés, atténuée par le temps d'arrivée), arrivée, distance de passage, et `proj_other` (« ailleurs »). Le prompt les donne au LLM comme estimation, jamais comme certitude. Objectifs de joueurs ayant refusé la collecte retirés (`redact_state`).
- Commentaires de revue PR #34 : déjà traités par PR #36 (textes à 40 s).

### Corrigé (retours game_28215468, 06/12)
- **Garde des ordres raccourcie** : défendre/tenir garde le groupe d'attaque 40 s sur place une fois arrivé (au lieu de 150 s), via un 4e argument optionnel de `PingOrder` fourni par le Coop Patch (DarkLegacyAI Coop Patch v10-SNAPSHOT.20261206). Sans ce patch DLAI garde 150 s. Pings des joueurs humains inchangés (150 s). Un 2e ordre pendant une garde remplace la précédente.
- **IA alliée trop prudente** : chaque ordre défendre/tenir parquait le groupe d'attaque de DLAI 150 s (63 ordres, 0 frappe sur la partie, posture tortue 4× contre rush 1×). Doctrine offensive dans le prompt (contre-attaque après une défense réussie, frappe des cibles exposées, tortue seulement face à une supériorité nette), alerte = défendre seulement si un ACU ou un Centre est en danger élevé/critique, et l'état « groupe déjà en garde encore N s » est exposé au LLM.
- **Danger ≠ risque** : un ennemi n'est un danger que s'il est vu maintenant ET se rapproche (≥ 3 unités de distance gagnées entre deux relevés), ou déjà à portée de tir. Les ennemis qui pourraient seulement arriver en 60 s (non vus, immobiles, qui s'éloignent) sont un **risque**, listé à part et à ne pas présenter comme une attaque imminente.
- **Réflexion libre** (~400 jetons de sortie par appel) : le LLM répond seulement par appels d'outils.
- **Ordre « aucune force disponible »** : l'outil ordre est retiré 60 s après ce refus.
- **Conseils répétés** : une phrase automatique proche (≥ 60 % de mots en commun) d'une phrase dite dans les 3 dernières minutes est coupée.

### Ajouté
- **Blobs ennemis** : le sim repère les gros rassemblements d'unités mobiles ennemies (≥ 20 unités ou ≥ 15 000 de masse, cases de 40 reliées), les suit d'un relevé à l'autre (centroïde, vitesse, zone visée dans 30 s) et une IA par équipe les marque sur la carte (4 plus lourds, marqueur rouge silencieux qui suit le centroïde dès qu'il bouge de 40). Le prompt les liste (« EN MARCHE vers zone S » ou « immobile, se masse »).
- **Points clés** transmis au LLM : ACU (et ACU détruits), SACU, expérimentaux, défenses antimissiles,
  lance-missiles nucléaires, Centre logistique, relais menacés, bases et postes avancés de l'équipe, avec
  **position exacte**, zone, santé, ravitaillement et **indice de danger** (ennemis connus à portée de
  tir, par type, en masse ; ceux qui peuvent l'être en moins de 60 s, avec leur délai). Portées et
  vitesses lues dans les blueprints.
- **Cibles ennemies connues**, gardées sous le brouillard : bases (usines), lance-missiles, défenses
  antimissiles, artillerie stratégique, expérimentaux et ACU vus récemment.
- **Urgence du joueur** : « ia !! … », « … !! », « urgent » ou « urgence » passe outre le délai entre
  deux questions ; l'IA répond en une phrase et agit tout de suite.
- **Veille des menaces** (calculée par le pont, sans LLM) : un point clé qui passe en danger (ACU dès
  « moyen », les autres dès « ÉLEVÉ », approche ennemie comprise) déclenche un signal Alerte, un marqueur
  sur sa position exacte et une alerte de l'IA alliée.
- **Arbitrage** : groupes de combat de l'IA par zone (masse, ravitaillement moyen, unités à sec) et,
  quand plusieurs points clés sont menacés, tableau enjeu / menace / groupe le plus proche, ACU en tête
  puis Centre logistique. Un groupe à sec (Supply Network : cadence 0,10, vitesse 0,05) ne peut ni
  rejoindre ni se replier : le LLM choisit où intervenir et ce qu'il laisse.
- **Hauts faits** : l'IA réagit en une phrase, sans levier, aux exploits de l'équipe et aux siens :
  pic de masse ennemie détruite sur 30 s (au moins 2 000 et trois fois l'habitude de l'armée, soutenu
  sur deux états de suite), ou cible stratégique ennemie vue détruite (ACU, expérimental, lance-missile,
  défense antimissile, artillerie stratégique). Anti-spam : une réaction par pic, puis 3 min de silence
  pour l'IA qui a réagi (30 s après un ACU ennemi). `--no-feats` les coupe.
- **Base de connaissances** (SQLite FTS5 dans le pont, plein texte sans accents, classement bm25) :
  glossaire des abréviations FAF et de nos mods, règles des mods WAFL et du pack, fiches d'unités tirées
  des blueprints chargés dans la partie (jeu + mods : nom, faction, rôles, coût, PV, portée, vitesse).
  Rien dans le contexte de départ : pour chaque message d'un joueur, le pont ajoute au plus 2 entrées
  du glossaire ou des règles et 3 fiches d'unités, seulement si un terme du message touche leur titre ou
  leurs mots-clés. DuckDB écarté pour ce besoin (extension fts téléchargée au premier usage, pont de
  64 Mo, 11 min de compilation).
- **Extracteurs libérés** : quand le Coop Patch libère un extracteur ou une centrale à hydrocarbure pour
  équilibrer l'équipe, l'IA l'annonce au joueur (zone, position, durée de réservation), pose un marqueur
  sur l'emplacement et un signal Déplacement. Interface : `WAFL_LLM_Event('mex_release', {...})` côté sim.
- **Collecte des données** : en début de partie, chaque joueur accepte ou refuse dans une fenêtre que
  ses données partent vers l'IA générative (LLM) dont l'hôte a la responsabilité. Case « Se souvenir de
  mon choix » gardée dans les préférences du jeu, redemandée si le texte change. Refus d'un joueur : ses
  messages et signaux sont ignorés et son armée est retirée de l'état envoyé. Refus de l'hôte : le pont
  reste inactif. Personne n'est exclu de la partie.
- **`--jeu JEU [ARGS…]`** : le pont lance le jeu lui-même et s'arrête quand le jeu se ferme. Une seule
  ligne dans le client FAF, sans bash : c'est le lanceur de Windows (marche aussi sous Linux).
  Journal dans `%LOCALAPPDATA%\wafl-llm\bridge.log` (Windows) ou `~/.local/state/wafl-llm/`.
- Audit : contrôle du style (commentaires sur ses règles, 3e personne, réponses en anglais).
### Modifié
- Chat (partie 28212625) : en mode outils, l'IA ne parle plus que par l'outil `dire` ; son texte libre est sa réflexion, journalisée mais jamais dite (secours : une réponse à un joueur écrite sans `dire` est dite quand même). Les refus de levier ne vont plus dans le chat, seulement dans le log.
- Ordres de combat : réserve de 3 ordres d'affilée (ordres multiples, correction d'une erreur), un ordre rendu toutes les 20 s, au lieu d'un ordre toutes les 30 s. L'outil `ordre` est retiré du prompt tant qu'aucun ordre n'est disponible.
- Extracteurs libérés : un même emplacement n'est annoncé qu'une fois en 15 min, et une annonce au plus toutes les 90 s par joueur (les autres sont comptées dans la suivante). Nouvel événement `mex_gift` du Coop Patch (extracteur converti, déjà construit, au joueur, avec tier et stockages) : annoncé et marqué 30 s, sans réservation.
- Contexte allégé (partie 28212625, rejouée hors jeu : prompt de fin de partie ≈8 400 → ≈4 500 jetons estimés) : points clés semblables (même type, joueur et zone) regroupés en une ligne, 14 groupes au plus ; cibles ennemies regroupées, 10 au plus ; arbitrage limité aux 5 points les plus prioritaires (il en listait 40). Une alerte ou un signal ne reçoit que les ACU, Centres, SACU et expérimentaux ; un haut fait ni les zones ennemies ni l'arbitrage.
- Alertes regroupées : un appel au LLM au plus par minute et par IA ; les alertes entre-temps gardent leur signal et leur marqueur et sont reprises dans l'appel suivant (oubliées après 2 min).
- Jetons : chaque appel journalise la taille de chaque bloc du prompt (`[jetons] prompt ≈… : état, chat, base, consignes, outils, système`) et les jetons facturés en entrée et en sortie.
- Consignes : un ordre ou un accord du joueur s'exécute sans redemander ; confirmation seulement contre un
  conseil de l'IA ; première personne, sans commenter ses règles ; toujours en français ; possessifs
  (« tes RP » = ceux de l'IA) ; l'information utile dans la première phrase (la suite peut être coupée).
- **Synthèse vocale mise en pause** : voix locales jugées insuffisantes (Piper, Kyutai, Chatterbox,
  Kokoro). Le pont de l'archive est compilé sans elle : `--tts`, `--tts-test` et `--mode ecoute` sont
  refusés, le ton du personnage M28 n'est plus donné au LLM. Code conservé : `cargo build --features tts`.
- CI : caches GitHub (apt, pip, Rust), une seule CI par PR, délais maximum.
### Corrigé
- Blobs : erreur Lua en boucle « attempt to perform arithmetic on field `vx` (a nil value) » (partie du 03/12) ; vitesse d'un blob calculée sans `^` et à 0 tant qu'il n'a pas été suivi sur deux relevés.
- Base de connaissances (partie 28212625) : les textes russes de Dark Legacy (692 noms et descriptions) sont traduits avec les XLIFF du mod WAFL_DarkSideI18n (source unique des traductions), embarqués dans le pont (`bridge/kb/i18n/`, mis à jour par `tools/sync_i18n.sh`, ou par la CI si le secret `I18N_TOKEN` existe) ; un `xliff/fr.xlf` plus récent dans le dossier du mod installé les remplace ; le mod n'a pas besoin d'être dans le modset (145 entrées, 100 % des textes de la partie couverts) ; sans ce mod, un texte encore en cyrillique est écarté (titre = nom latin, sinon l'id) ; plus de doublons de titre (variantes d'une même unité) ; au plus 2 fiches d'unités par message au lieu de 3.
- Logs du jeu sous Windows : le pont cherchait `~/.faforever/logs` (chemin Linux) ; il cherche
  maintenant `%APPDATA%\Forged Alliance Forever\logs`, sinon `C:\ProgramData\FAForever\logs`.
### Tests
- e2e : jeu lancé par `--jeu` ; extracteur libéré ; accord puis refus de l'hôte ; veille des menaces,
  tableau d'arbitrage, urgence du joueur, haut fait (expérimental ennemi détruit), extraits de la base de connaissances.

## [v13] — 02/12/2026 — Synthèse vocale
### Ajouté
- **`--tts`** : les messages des IA alliées sont lus à voix haute, hors ligne, par Piper (programme
  séparé, installé par `bin/install-voix.sh` avec 4 voix françaises).
- **Une voix fixe par personnage M28** (14 personnages, genres vérifiés) : le mod transmet au pont le
  personnage tiré par M28 (`M28ChatPers`). QAI : voix quasi humaine au ton plat, sans effet robotique.
  Seraphim : traduction française seule, grave et lente, légère réverbération, sans voix de fond.
  Autre IA : voix tirée de son nom, stable. Surcharge par IA dans `~/.config/wafl-llm/voix.toml`.
- **Ton du personnage donné au LLM**, pour que le texte colle à la voix.
- **`--mode ecoute`** : pour un joueur qui n'est pas l'hôte. Ni LLM ni clé, rien n'est envoyé au jeu.
- **`--tts-test PERSONNAGE [TEXTE]`** : essai d'une voix sans partie.
### Tests
- e2e avec faux Piper et faux lecteur : voix de QAI choisie, lignes du jeu non lues, ton dans le prompt.

## [v12] — 02/12/2026 — Leviers en appels d'outils, réflexion dynamique
### Ajouté
- **Appels d'outils** (function calling, API OpenAI et Anthropic) : `ordre`, `don`, `production` et
  `posture`, avec schéma JSON. Seuls les outils permis dans le contexte sont proposés (alerte : défendre
  ou tenir ; point stratégique et signal : production et posture). Chaque appel est converti en balise
  et vérifié comme elle ; un outil inconnu ou des arguments incomplets sont refusés et notés.
- **Réflexion dynamique** : activée, effort faible, pour les points stratégiques (plafond de 2000 jetons),
  coupée pour le dialogue, les alertes et les signaux, qui doivent rester rapides. Aucune option à régler.
- `--leviers balises` : ancien mode, pour un modèle sans outils.
### Modifié
- `--max-tokens` passe de 300 à 600 par défaut.
### Tests
- Faux LLM : appels d'outils en flux (formats OpenAI et Anthropic) ; e2e dans les deux modes de leviers.

## [Outils] — 02/12/2026 — Audit qualité d'une partie
- `tools/audit.py` : croise le log du jeu et le journal du pont, sans appel au LLM. Cohérence (dons
  annoncés non partis, leviers inexistants, chiffres introuvables, demandes sans réponse), tactique
  (ordres, menaces et réaction), stratégie (forces à chaque décision), part des forces ennemies vues,
  coût, vitesse du jeu et heap. Sortie XML par défaut, schéma `tools/audit-1.0.xsd` ; `--format text`.
- Rejoué sur les 5 parties de test : il retrouve les promesses de dons et les éclaireurs inventés, et
  les trois plantages mémoire (heap ≥ 1,47 Go).

## [v11] — 02/12/2026 — Cohérence des dons, signaux des joueurs
Suite à l'analyse de la partie game_28209120.
### Ajouté
- **Signaux des joueurs** : un signal Attaque, Alerte ou Déplacement posé par un humain est remonté
  au pont (hook de `SimPing.SpawnPing`). L'IA alliée le commente en une phrase (ce qu'elle sait de la
  zone, base proche) et peut seulement ajuster sa production ou sa posture : DarkLegacyAI exécute
  déjà le signal, aucun ordre n'est donné en double. Un commentaire par joueur toutes les 30 s.
- **Don expliqué** : le message du jeu donne le montant réel et ce qui l'a limité
  (« 175 de masse envoyés à X sur 300 demandés : je garde la moitié de mon stock »).
- **Trace des marqueurs** : chaque marqueur posé par le mod écrit une ligne `lever` silencieuse dans le
  log, pour ne plus les confondre avec ceux de M28.
### Corrigé
- Une phrase qui annonce un don n'est dite que si un don part dans la même réponse ; sinon le pont la
  retire. Le point stratégique, les alertes et les signaux ne peuvent plus promettre de don.
- Les montants cités par le modèle dans une annonce de don sont effacés (le jeu affiche le vrai).
- Le modèle ne propose plus de faire lui-même une action sans levier (éclaireur, repli, construction).
### Tests
- Test de bout en bout : signal d'un humain, promesse de don sans balise.

## [v10] — 02/12/2026 — Production récente, don de recherche
### Ajouté
- Production des 2 dernières minutes de l'IA (unités terminées par type).
- `[[donner recherche N PSEUDO]]` : don de points de recherche (Research Mode, hook de `control.lua`).
- Stock de points de recherche affiché pour notre camp ; plafond de don transmis au modèle.
### Corrigé (partie game_28206918)
- Répliques automatiques du pilote DLAI (« [Fletcher] … ») marquées comme celles de l'IA, qui ne les
  renie plus.
- Montant réel du don annoncé dans le chat.
- « production normale » ignorée quand aucune orientation n'est active.
- Économie ennemie affichée « inconnue » : toute estimation était 15 à 100 fois trop basse.
- Un marqueur par zone et par minute au plus.
- Messages vides ignorés ; lots de l'inbox supprimés une fois appliqués.

## [v9] — 01/12/2026 — Économie ennemie recalibrée
- L'estimation d'après les plans d'unités ignorait Infinite Mass Extractors, la recherche et les
  améliorations : elle est recalée sur le rapport réel/théorique de nos propres bâtiments.
- Totaux par camp affichés « contre ≥ N », sans rapport de force trompeur.

## [v8] — 01/12/2026 — Alignement sur la réalité
- Don à un joueur nommé (« donner masse 500 AzKite »), plus seulement au demandeur.
- Historique du chat avec l'heure de jeu et le camp de l'auteur (ENNEMI signalé) ; chiffres des
  messages d'IA masqués (périmés).
- Délai entre deux dons transmis au modèle.
- « Nom : » retiré en tête des phrases ; lignes du moteur étiquetées « (jeu) » ; préfixe « ai » accepté.
- Règles : chiffres actuels seulement ; une baisse d'ennemis vus n'est pas une perte.

## [v7] — 01/12/2026 — [WAFL] LLM Commander
- Mod renommé `WAFL_LLMCommander` (même préfixe d'uid).
- Replays et observateurs : le pont n'agit que dans une partie jouée en direct.
- Lanceur `launcher/wafl-llm-run.sh` : démarre le pont avec le jeu et l'arrête à la sortie
  (configuration dans `~/.config/wafl-llm/env`).
- CI GitHub Actions : tests, binaires Linux et Windows, test de bout en bout, archive SNAPSHOT en
  artefact (un seul zip), Release sur étiquette.

## [v6] — 01/12/2026 — Signaux et marqueurs sur la carte
- Signal du jeu (Alerte, Déplacement, Attaque) pour chaque ordre ; marqueur texte sur chaque zone citée ;
  signal et marqueur « Menace » sur une alerte ; marqueur de changement de production ou de posture.
- Deux phrases au plus par réponse ; point stratégique muet sauf changement.
- Zones calculées sur les unités vues depuis moins de 30 s : fin du scintillement.

## [v5] — 01/12/2026 — Leviers de l'IA
- Ordres au groupe d'attaque DarkLegacyAI (`[[defendre|tenir|frapper ZONE]]`), dons de ressources,
  orientation de la production (drapeaux de personnalité M28), posture (hook `WAFL_SetPhase`).
- Permissions selon le contexte : demande d'un joueur, alerte automatique, point stratégique (3 min).

## [v4] — 01/12/2026 — L'ennemi n'est connu que par observation
- Unités ennemies comptées à la découverte, oubliées après 3 min ; économie minimale d'après les
  bâtiments repérés. Le modèle ne reçoit plus les chiffres réels de l'ennemi.

## [v3] — 01/12/2026 — Ennemis repérés par zone
- Résumé toutes les 5 s ; ennemis vus par zone 3×3 (vue, radar, sonar, omni) avec tendance ; menaces
  près des bases ; alertes économiques ; phrases envoyées au fil de l'eau.

## [v2] — 01/12/2026 — Lecture de l'inbox
- L'inbox est lue via `DiskFindFiles` (`DiskGetFileInfo` ne voit pas un fichier créé en cours de partie).
  Premier test réel réussi (Haiku via OpenRouter, ~0,9 s jusqu'au premier texte).

## [v1] — 01/12/2026 — Prototype
- Mod : log du chat et de l'état, lots `inbox/bNNNNNN.lua` appliqués par SimCallback (synchrones,
  rejoués au replay), un seul pont maître.
- Pont Rust (Linux et Windows) : suivi du log, accusés de réception, réponses en flux continu ;
  API compatible OpenAI ou Anthropic ; garde-fous de coût (budget, requêtes max, délai par joueur,
  quota journalier) ; nouveaux essais sur 429.
- Outils : banc de comparaison des modèles (`tools/bench_llm.py`), faux jeu et faux LLM pour les tests.
