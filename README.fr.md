# [WAFL] LLM Commander — 0.2.0-preview

🇬🇧 [English version](README.md)

Pont entre une partie FAF et un LLM. Une IA alliée répond dans le chat et pilote ses leviers
(ordres de groupe, dons, production, posture, ACU, économie, recherche, rôles) par appels d'outils.
Version courante : fichier `VERSION` (`0.2.0-preview`, pré-version non validée en partie ;
`version = 0.2` dans `mod_info.lua`). Historique : `CHANGELOG.md`.

## Contenu du dépôt
- `mod/WAFL_LLMCommander/` : le mod (sim + UI), signé Wafèlmolt. À copier dans `mods/`.
- `bridge/` : programme pont en Rust (`cargo build --release` ; Windows : `--target x86_64-pc-windows-gnu`).
- `tools/check_lua50.sh` : vérifie que tous les `.lua` du mod se chargent sous Lua 5.0 (celui du jeu), compilé depuis lua/lua.
- `tools/fake_game.py` : banc de test hors jeu (vrai Lua du mod + faux moteur, nécessite `pip install lupa`).
- `tools/mock_llm.py` : faux serveur LLM local (flux OpenAI ou Anthropic) pour tester sans clé.

## Fonctionnement
- **Jeu → pont** : le mod écrit des lignes `WAFLLLM Z<lettres>` dans le log de la partie (le JSON encodé en base 52, lettres seules, car le `LOG` du moteur garde beaucoup plus de mémoire pour la ponctuation ; `tools/wafl_decode.py` décode un log, l’ancien format `WAFLLLM {json}` reste lu) :
  `ui_hello`, `sim_hello`, `chat`, `state` (toutes les `state_period` s de jeu, annoncées dans `sim_hello` avec `trend_secs`, avec `intel`), `sent`, `ack`, `pong`,
  `poll` (diagnostic toutes les 15 s), `master`, `ignored`, `err`.
- **Pont → jeu** : le pont écrit `inbox/bNNNNNN.lua` (`Batch = { seq, actions = {...} }`).
  L'UI liste l'inbox toutes les 0,3 s (`DiskFindFiles` : `DiskGetFileInfo` ne voit pas les fichiers créés après le lancement), lit `b<next>.lua`
  (`doscript`) et l'envoie par `SimCallback{Func='WAFL_LLM'}`. Il arrive donc chez tous
  les joueurs au même tick, sans désynchro.
- **Actions** : `say` (l'IA parle via `SimSyncUtils.SyncAIChat`), `ping`, `state`.
- **Backpressure** : un seul lot non lu à la fois ; le suivant part dès que le jeu a lu le précédent (`sent`).
  Les messages en attente sont regroupés dans le lot suivant (16 actions au plus).
- **Pont maître** : le premier joueur dont le pont envoie un lot est retenu par le sim,
  et les lots des autres joueurs sont ignorés.
- **Chat capté** : enveloppe de `ChatController.OnReceive`, qui reçoit aussi les
  messages d'IA (`ai = true`). Dédoublonné par `msg.Id`.

## Ce que l'IA sait (état, mod v4)
- Par armée : revenus, stocks (et % de remplissage), dépense, unités par type, zone de départ.
- Totaux par camp et rapports **précalculés** par le pont (les petits modèles se trompent en addition).
- Alertes économiques de notre camp, calculées par le pont : masse qui déborde, masse ou énergie à sec.
- **Ennemis repérés** par l'équipe de l'IA : carte en 3x3 (NO … SE), unités par type et par zone,
  tendance depuis le relevé précédent, et menaces près de chaque base alliée (20 % de la carte).
  Seulement ce que l'équipe voit (vue, radar, sonar, omni via `GetBlip`) : pas de triche par le brouillard.
- **Ennemis estimés par observation** (v4) : chaque unité ennemie repérée est notée à sa découverte
  et retirée quand sa destruction est vue (vue au relevé précédent, ou épave près d'une de nos unités) ;
  une unité mobile non revue depuis 3 min est oubliée. Économie ennemie = minimum d'après la production
  des bâtiments repérés. Le pont ne donne jamais au modèle l'économie ni les effectifs réels de l'ennemi
  (ils restent dans le log pour l'analyse).

## Points clés et danger (0.1.0-preview)
À chaque résumé (`state_period`, 10 s), le mod calcule pour l'équipe de chaque IA alliée : ACU, SACU, expérimentaux,
défenses antimissiles, lance-missiles, Centre logistique, relais menacés, bases et postes avancés, avec leur
position exacte, leur santé et un indice de danger (nul, faible, moyen, élevé, critique) : ennemis connus à
portée de tir (portée max des armes du blueprint) et ceux qui peuvent l'être en moins de 60 s (vitesse du
blueprint). Les cibles ennemies (bases, lance-missiles, artillerie stratégique, expérimentaux, ACU) restent
en mémoire sous le brouillard à leur dernière position vue. Calcul en lecture seule : aucun effet sur la
partie, pas de risque de désynchronisation.

## Urgence, veille des menaces et arbitrage (0.1.0-preview)

- **Urgence** : « ia !! défends ma base », « … !! », « urgent » ou « urgence » passe outre le délai entre
  deux questions ; l'IA répond en une phrase et agit tout de suite.
- **Veille** (pont, sans LLM) : à chaque état, le pont compare le danger de chaque point clé au précédent.
  Un ACU qui passe en danger « moyen », ou un autre point clé en « ÉLEVÉ », déclenche un signal Alerte,
  un marqueur sur sa position et une alerte de l'IA alliée (une par point clé toutes les
  `--alert-cooldown` secondes).
- **Arbitrage** : l'état donné au LLM liste ses groupes de combat par zone (masse, ravitaillement moyen,
  unités à sec) et, si plusieurs points clés sont menacés, un tableau enjeu / menace / groupe le plus
  proche, ACU en tête puis Centre logistique. Ravitaillement lu dans Supply Network (`SNReserve`) quand
  il est actif.

## Hauts faits (0.1.0-preview)

Le pont suit, pour chaque armée de l'équipe, la masse ennemie détruite (statistique du moteur
`Enemies_MassValue_Destroyed`). Un pic sur 30 s (au moins 2 000, et trois fois l'habitude de l'armée sur
~5 min), soutenu sur deux états de suite, fait réagir l'IA alliée en une phrase : elle félicite le joueur,
ou se réjouit sobrement si c'est elle. Une cible stratégique ennemie vue détruite (ACU, expérimental,
lance-missile, défense antimissile, artillerie stratégique) déclenche aussi une réaction. Une seule
réaction par pic, puis 3 min de silence pour l'IA (30 s après un ACU). `--no-feats` désactive tout.

## Base de connaissances (0.1.0-preview)

Une petite base SQLite (FTS5, en mémoire) dans le pont :
- `bridge/kb/glossaire.md` : abréviations FAF et de nos mods (ACU, SMD, mex, snipe, RP…) ;
- `bridge/kb/regles.md` : règles de nos mods (Centre logistique, ravitaillement, unités à sec, Research
  Mode, station de recherche, partage des extracteurs, leviers de l'IA) ;
- fiches d'unités : au lancement, le sim envoie un résumé de chaque blueprint d'unité chargé (jeu et mods,
  lignes `bp`), réindexé à chaque partie.

Format des fichiers : une section `## Titre` par entrée, 1re ligne = mots-clés, puis le texte. Ils sont
compilés dans le pont (modifier, puis recompiler). Pour chaque message d'un joueur, le pont cherche les
termes du message dans les titres et mots-clés, et ajoute au prompt au plus 2 entrées du glossaire ou des
règles et 3 fiches d'unités. Le journal du pont les liste (`[base] … extrait(s)`).

## Collecte des données (0.1.0-preview)

Au début de chaque partie, une fenêtre demande à chaque joueur s'il accepte que son pseudo, ses messages
et l'état de son armée partent vers l'IA générative (LLM) dont l'hôte a la responsabilité. Le choix passe
par le sim (même tick partout) et le pont de l'hôte le lit dans le log.

- **Accepter** : le joueur est traité normalement.
- **Refuser** : ses messages et ses signaux sont ignorés, son armée, ses bases et ses points clés sont
  retirés de l'état envoyé au LLM. Il reste dans la partie.
- **Refus de l'hôte** (le joueur qui fait tourner le pont) : le pont reste inactif pour toute la partie.
- Tant qu'un joueur n'a pas répondu, il est traité comme s'il avait refusé.
- « Se souvenir de mon choix » garde la réponse dans les préférences du jeu. Elle est redemandée quand
  `VERSION` change dans `lua/ui/Consent.lua` (à augmenter dès que le texte ou les données changent).

## Signaux et marqueurs (mod v6, demande de Wafèlmolt du 01/12)
Pour suivre l'IA sans lire le chat, et vérifier que ses décisions collent au jeu :
- chaque « zone X » citée par l'IA pose un **marqueur texte** (30 s) sur la zone, avec ce qu'on y sait
  de l'ennemi (« N : 21 terre 4 mer (+3) ») ; une zone par IA toutes les 30 s ;
- une action immédiate émet le **signal** du jeu au point visé : Alerte (défendre), Déplacement (tenir),
  Attaque (frapper) — fonction standard `AISendPing` de FAF, visible des alliés seulement ;
- une alerte automatique pose un signal Alerte et un marqueur « Menace » sur la base visée, sans
  attendre le LLM ; un changement de production ou de posture pose un marqueur sur la base de l'IA.
- Marqueurs : jamais « engi » ni « smd » (M28 les lit comme des demandes).
Réponses courtes : une phrase (deux au plus dites dans le chat, le reste est coupé) ; le point
stratégique ne parle que s'il change quelque chose.

## Leviers de l'IA (outils depuis la v12 ; état 0.1.0-preview)
Depuis la v12, les leviers sont donnés au modèle en **appels d'outils** (function calling, API OpenAI
comme Anthropic) : `ordre`, `don`, `production`, `posture`, `acu`, `eco`, `recherche`, `role`, `dire`,
avec un schéma JSON. Le modèle ne reçoit que les outils permis dans le contexte (alerte : `ordre`
défendre/frapper ; point stratégique : `ordre` frapper, `production`, `posture`, `acu`, `eco`,
`recherche`, `role` ; signal : les mêmes sans `ordre`), ne peut pas en inventer, et chaque appel est
converti en balise puis vérifié comme elle. `--leviers balises` revient à l'ancien mode, pour un modèle qui ne gère pas les outils :
l'IA ajoute des balises à sa réponse ; le pont les retire du chat, vérifie qu'elles sont permises, et
les envoie au mod (SimCallback : identique chez tous, et au replay).
- `[[defendre ZONE]]`, `[[tenir ZONE]]`, `[[frapper ZONE]]`, `[[defendre base]]` : groupe d'attaque de
  DarkLegacyAI (`DLAIAttack.PingOrder`, comme les signaux Attaque/Déplacement/Alerte). Un ordre / 30 s.
  Une frappe vise le centre des ennemis vus dans la zone.
- `[[donner masse|energie|recherche N PSEUDO]]` : don à un joueur humain allié, par défaut celui qui parle
  (au plus la moitié du stock, un don / 45 s par joueur et ressource).
- `[[production terre|air|mer|tech|rush|defense|normale MIN]]` : drapeaux de personnalité de M28
  (`M28PersLand`…), valeurs d'origine rétablies à l'expiration (10 min au plus).
- `[[posture rush|tech|tortue|contre MIN]]` : phase adaptative de DarkLegacyAI, tenue pendant la durée
  (hook `WAFL_SetPhase` sur `DLAIBrain.lua`), puis DLAI reprend la main.

Nouveaux leviers de la 0.1.0-preview (détail dans `CHANGELOG.md`) :
- `ordre frapper` accepte un numéro de blob (`frapper blob N`) ou une zone ; une frappe décidée seule
  exige des ennemis mobiles vus. Le combat rapporte des points de recherche : une IA passive prend du retard.
- `acu` (avancer / normal, N min) : l'ACU avance sur le front ; l'engagement est gradué par un risque
  continu (danger, PV, début de partie), sans refus. Nécessite le Coop Patch DLAI.
- `eco` (N min) : priorité à l'économie (phase TECH + production tech). Il compte comme un changement de posture.
- `recherche` (`pv_acu`, `pv_terre`, `pv_air`, `pv_marine`, `pv_base`) : met en file un niveau de recherche
  de PV de Research Mode ; une demande par 90 s et par IA.
- `role` (attaque / soutien) : répartition des rôles entre IA alliées pilotées, la première qui parle
  décide et l'autre prend l'inverse ; répartition d'office au premier point stratégique, posture contraire
  au rôle refusée.
- Coordination : chaque IA voit la posture et la production des autres IA alliées ; hystérésis de 10 min
  entre deux changements de posture (refus du pont, annoncé dans « Tes leviers »).
- Type de pilote détecté au démarrage (`m28`, `dlai`, `vanilla`) : le pont ne propose au LLM que les outils
  utilisables (`dlai` perd `production`, `acu`, `eco` ; `vanilla` ne garde que `recherche`, `don`, `dire`).

Quand l'IA peut agir (choix de Wafèlmolt, 01/12) :
- **sur demande** d'un joueur humain : tous les leviers ;
- **alerte automatique** (≥ 8 ennemis mobiles près d'une base alliée, en hausse ; une par base / 2 min) :
  elle prévient, et peut seulement défendre ou frapper ;
- **point stratégique** toutes les 3 min : elle peut changer sa production et sa posture d'elle-même,
  en l'annonçant ; sinon elle répond « RAS » et ne dit rien.
- **signal d'un joueur** (mod v11) : un signal Attaque, Alerte ou Déplacement d'un humain est remonté
  au pont (hook de `SimPing.SpawnPing`) ; DLAI l'exécute déjà, l'IA alliée le commente en une phrase
  et peut seulement ajuster sa production ou sa posture. Un commentaire par joueur / 30 s.

Cohérence (mod v11) : une phrase qui annonce un don n'est dite que si un don part dans la même réponse
(sinon le pont la retire), et sans montant : le jeu affiche le montant réel et ce qui l'a limité
(« 175 de masse envoyés à X sur 300 demandés : je garde la moitié de mon stock »). Nos marqueurs
écrivent une ligne `lever` (`"quiet":true`) dans le log, pour les distinguer de ceux de M28.
**IA pilotées** : option de lobby « LLM Commander : IA pilotées » (section AI Options, identique chez tous) : alliées d'humains (défaut), aucune, équipe 1, équipe 2, toutes. Le sim annonce l'option dans l'état et le pont s'y conforme ; un camp piloté sans humain est autonome (sans chat). Il faut un joueur, non observateur, pour héberger le pont.

**Test A/B** (DLAI+LLM face à DLAI seul) : 2 IA contre 2 IA, option « équipe 1 » (un seul camp piloté), 3 parties en alternant le camp piloté et la carte ; lancer `tools/audit.py` : la section « Comparaison A/B » donne revenu de masse 10-25 min, unités finales, masse ennemie détruite et survie par IA.

Options : `--no-alerts`, `--alert-min N`, `--alert-cooldown S`, `--review MIN` (0 = jamais), `--parallele N` (appels automatiques simultanés, défaut 2).
Le modèle voit ses délais et leviers en cours (« Tes leviers : … »). Un refus du jeu est dit dans le chat.

Attention : le minimum naval de [WAFL] DarkLegacyAI Coop Patch change aussi `M28PersNavy`.

## Build et paquet (CI GitHub, depuis la v7)
Chaque push lance `.github/workflows/package.yml` : tests du pont, compilation Linux et Windows,
test de bout en bout hors jeu (`tools/e2e.sh`), puis une archive téléchargeable dans l'onglet
Actions du run : `WAFL_LLMCommander_<VERSION>-SNAPSHOT.aaaammjj+SHA` (mod, binaires, lanceur ;
`<VERSION>` = fichier `VERSION`). Un tag `v<VERSION>` publie une Release sans le suffixe SNAPSHOT,
en pré-version si la version contient un suffixe (`-preview`).

## Lancement automatique avec le jeu (Windows, et Linux sans bash)
Le pont sait lancer le jeu lui-même : `--jeu` en **dernier**, après ses propres options. Il démarre en
arrière-plan, lance le jeu avec ses arguments intacts et s'arrête quand le jeu se ferme. Dans le client
FAF, même champ que sous Linux (format de la ligne de commande du jeu, `"%s"` par défaut) :
```
"C:\Jeux\wafl-llm\bin\wafl-llm-bridge-windows-….exe" --mode ecoute --jeu "%s"
```
Pour l'hôte : `--mode llm --provider … --model … --api-key-env NOM` à la place de `--mode ecoute` ; la
clé reste dans une variable d'environnement de l'utilisateur Windows (Paramètres › Système › Variables
d'environnement), jamais dans cette ligne. Journal : `%LOCALAPPDATA%\wafl-llm\bridge.log`.
Logs du jeu cherchés par défaut dans `%APPDATA%\Forged Alliance Forever\logs`, sinon
`C:\ProgramData\FAForever\logs` (`--logs` pour un autre dossier). Si le pont ne démarre pas, le jeu
se lance quand même.

## Lancement automatique avec le jeu (Linux)
`bin/wafl-llm-run.sh` démarre le pont, lance le jeu, puis arrête le pont à la sortie. Dans le client
FAF, Options de ligne de commande : `bash "/chemin/bin/wafl-llm-run.sh" "/chemin/faf-optimize.sh" %s`
(ou `bash "/chemin/bin/wafl-llm-run.sh" %s`). Le `bash` devant est nécessaire avec l'archive de la CI,
qui ne garde pas les droits d'exécution (le lanceur rend le pont exécutable tout seul). Configuration : copier `bin/env.example` dans
`~/.config/wafl-llm/env` (clé, modèle, options ; `chmod 600`). Journal : `~/.local/state/wafl-llm/bridge.log`.
Replays et observateurs : le mod n'envoie rien et le pont n'appelle jamais le LLM.
Limite : si la commande du jeu rend la main avant la fin de la partie (lanceur qui se détache),
le pont s'arrête trop tôt.

## Synthèse vocale (v13, option `--tts`) — EN PAUSE
Depuis le 02/12/2026, les builds de la CI n'ont plus la voix (qualité jugée insuffisante). Pour
l'essayer quand même : `cargo build --release --features tts`. Le texte ci-dessous décrit cette build.

Les messages des IA alliées sont lus à voix haute, hors ligne, par [Piper](https://github.com/rhasspy/piper)
(programme séparé, non embarqué). Installation, Linux ou Git Bash sous Windows :
`bash bin/install-voix.sh` (Piper et 4 voix françaises dans `~/.local/share/wafl-llm/`).
- **Voix fixe par personnage M28** (`aiBrain['M28ChatPers']`, transmis par le mod) : Fletcher, Hall,
  Celene, Rhiza, Vendetta, Amalia, Kael, Gari, Dostya, Hex5, Brackman, QAI, Thel-Uuthow, Oum-Eoshi.
  Genre, vitesse et hauteur dans `bridge/src/tts.rs`. QAI : voix quasi humaine, très monotone, sans
  effet. Seraphim : français seul, grave et lent, légère réverbération, pas de voix de fond.
  Autre IA : voix tirée de son nom, stable d'une partie à l'autre.
- Le LLM reçoit aussi le ton du personnage (Fletcher gouailleur, Kael glaciale…).
- Ne sont pas lus : les lignes du jeu « (… envoyés à …) » et les répliques enregistrées « [Fletcher] … »,
  déjà doublées par le jeu.
- `--mode ecoute` : pour un joueur qui n'est pas l'hôte (AzKite). Pas de LLM ni de clé, rien n'est
  envoyé au jeu ; seulement la voix.
- Essai sans partie : `wafl-llm-bridge --tts --tts-test QAI "Votre défaite est calculée."`
- Surcharge par IA dans `~/.config/wafl-llm/voix.toml` :
  ```toml
  [Fletcher]
  modele = "fr_FR-gilles-low"
  vitesse = 1.0
  hauteur = -2
  ```
- Lecture : `pw-play`, `paplay` ou `aplay` sous Linux ; lecteur intégré de Windows.

## Installation
1. Copier `WAFL_LLMCommander` dans le dossier `mods/` (et supprimer l'ancien `WAFL_LLMBridge` s'il existe) (AzKite aussi : c'est un mod sim,
   à activer au lobby). Il charge après tous les mods WAFL. Il n'est pas dans
   `wafl_order.py` : l'y ajouter obligerait à republier les autres.
2. Lancer le pont **chez un seul joueur** :
   - test sans LLM : `./wafl-llm-bridge-linux` (mode écho) ;
   - avec un LLM, deux familles d'API (`--provider`) :
     - `openai` (défaut) : toute API compatible OpenAI `/chat/completions` (OpenAI, Ollama,
       llama.cpp, vLLM, LM Studio, OpenRouter…). Exemple local avec Ollama :
       `./wafl-llm-bridge-linux --mode llm --base-url http://localhost:11434/v1 --model qwen3:8b`
     - `anthropic` : API Messages, par exemple
       `ANTHROPIC_API_KEY=... ./wafl-llm-bridge-linux --mode llm --provider anthropic`
       (modèle par défaut `claude-haiku-5-5`, effort `low`).
   - Clé : lue dans `--api-key-env` (défaut `OPENAI_API_KEY` / `ANTHROPIC_API_KEY`),
     facultative pour un serveur local. `--effort` n'est envoyé que s'il est donné
     (`reasoning_effort` côté OpenAI).
   - OpenRouter (gratuit) : `--base-url https://openrouter.ai/api/v1 --api-key-env OPENROUTER_API_KEY
     --model particle-ai/particle-1:free` (meilleur du banc du 01/12 : premier mot 0,3 s, faits justes).
     Pour un modèle qui raisonne (Nemotron, ERNIE), ajouter
     `--extra-body '{"reasoning":{"enabled":false}}'`, sinon il peut tout dépenser en réflexion
     et répondre vide.
   - **Réflexion dynamique** (v12) : le pont active la réflexion, effort minimal (OpenAI/OpenRouter ; Anthropic : adaptive, effort low), pour un seul point sur 3 (le premier de chaque IA, puis un sur trois) parmi les
     points stratégiques (personne n'attend la réponse ; plafond porté à 2000 jetons), et la coupe
     ailleurs quand l'API le permet (OpenRouter : `reasoning.effort`, qui remplace `--extra-body`
     pour cet appel ; Anthropic : `thinking` adaptatif ou coupé). Aucune option à régler.
   - **Garde-fous de coût** (modèle payant) : `--budget 0.50` (en $, pour toute la durée du pont),
     `--max-requests N`, `--cooldown 5` (secondes entre deux questions d'un joueur),
     `--max-tokens 600` (défaut). Le coût vient du serveur (OpenRouter le donne) ou de
     `--price-in` / `--price-out` ($ par million de jetons). Budget atteint : l'IA répond
     « (j'ai épuisé mon budget de réflexion pour cette session) » sans appeler le LLM.
     Verrou absolu côté fournisseur : crédit prépayé sans recharge automatique, et une clé
     dédiée au pont avec sa propre limite.
   - Options : `--logs`, `--mods` si les chemins par défaut ne sont pas les bons, `--all-chat`.
3. Dans le chat de la partie : `ia ping`, puis `ia <message>` (ou le pseudo de l'IA).

## À vérifier en vraie partie (le test décisif)
- Le jeu voit-il un fichier créé dans `inbox/` après son lancement ? Si non, le pont
  affiche « ⚠ le jeu n'a pas lu b000001.lua », et la ligne `poll` du log indique
  combien de fichiers le jeu voit. Dans ce cas, passer au plan B : DLL ou frappe simulée.
- Le délai du log : le pont affiche « lot N lu par le jeu en X ms » et l'aller-retour du ping.

## Audit d'une partie (sans LLM, gratuit)
Après une partie, chez toi :
```bash
python3 tools/audit.py ~/.faforever/logs/game_NNN.log --bridge ~/.local/state/wafl-llm/bridge.log -o audit-NNN.xml
python3 tools/audit.py ~/.faforever/logs/game_NNN.log --bridge ~/.local/state/wafl-llm/bridge.log --format text

**Rapports de force (mesure seule, issue #66)** : le sim journalise toutes les 15 s, dans le champ `power` de l'état, la puissance des groupes de l'équipe et celle de l'ennemi connu (classes sol, air, anti-air : n, PV, DPS soutenu, salve d'ouverture, portée), la confiance `c` (part de la force ennemie vue) et, si Supply est actif, la réserve et le facteur de cadence. Aucune décision ne l'utilise encore. `python3 tools/power_calibrate.py game_*.log` compare effectifs, loi linéaire, quadratique, mélange et simulation d'Euler au bilan des pertes à 3 min (corrélation de rang, signe juste).
```
Le script croise le log du jeu et la partie du journal du pont qui le concerne :
- **cohérence** : dons annoncés mais non partis, leviers inexistants (repli, construction…), chiffres
  cités introuvables dans l'état, demandes de joueurs sans réponse en 30 s ;
- **tactique** : ennemis dans la zone d'un ordre avant, 60 s et 120 s après ; menaces près d'une base
  (≥ 8 ennemis) et réaction de l'IA (ordre, alerte ou aucune) ;
- **tactique** : ennemis vus dans la zone visée à 0/60/120 s, pertes de chaque camp 3 min avant et après chaque ordre, creux de plus de 8 min sans ordre, frappes vers une zone à 1 ennemi vu ou moins ;
- **stratégie** : forces par catégorie (nous, ennemis vus, ennemis réels) à chaque changement de
  production ou de posture et 3 min après ; part des forces ennemies réellement vues ;
- **coût et performances** : appels au LLM par type, RAS, coût, refus 429, vitesse du jeu par
  tranche de 5 min, heap, plantage mémoire probable.

Sortie XML par défaut, conforme à `tools/audit-1.1.xsd` (espace de noms
`urn:wafl:llmcommander:audit:1`, attribut `schemaVersion`). Vérification :
`xmllint --noout --schema tools/audit-1.1.xsd audit-NNN.xml`. Un ajout facultatif au rapport passe
le schéma en 1.x ; un changement incompatible, en 2.0 avec un nouvel espace de noms.

## Tests faits (état au 07/12/2026)
- `cargo test` et `tools/e2e.sh` verts en CI sur la branche de release (0.1.0-preview).
- Premiers tests (01/12) :
  - Le Lua du mod se charge (interpréteur 5.4, bouchons FA), et l'encodeur JSON est vérifié.
- Bout à bout hors jeu (`fake_game.py` + binaire Linux) : ping → pong, réponses écho,
  messages non adressés ignorés, ACK et lots séquentiels.
- Mode `llm` testé avec `mock_llm.py` pour les deux fournisseurs : réponse découpée en phrases
  au fil du flux, chaque phrase dite dans le chat dès qu'elle est complète.
- Une vraie API et le jeu réel ont été testés en parties depuis le 01/12 ; la 0.1.0-preview elle-même **n'est pas encore validée en partie**.

## Suite prévue
Voir la section « À venir » de `CHANGELOG.md`.
