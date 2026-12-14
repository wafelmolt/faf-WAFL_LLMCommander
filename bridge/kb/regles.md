# Règles de nos mods (WAFL) et des mods du pack
Chaque section « ## » est une entrée de la base. La 1re ligne donne les synonymes.

## Centre logistique
centre, centre logistique, cap, evolving unit cap
Bâtiment unique par joueur (6x6), cible stratégique essentielle sans substitut. Ses améliorations (10 paliers) relèvent le cap d'unités du joueur, du quart du cap du lobby jusqu'au cap complet. Détruit : retour au cap de départ et reconstruction depuis le palier 1. Il coûte un entretien d'énergie qui grandit avec le palier ; en pénurie d'énergie il passe hors ligne et le cap retombe. Les générateurs adjacents réduisent l'entretien, les stockages de masse adjacents accélèrent son amélioration. Il est aussi la racine du réseau de ravitaillement.

## Réseau de ravitaillement
supply, supply network, ravitaillement, réserve, relais, réseau
Chaque unité mobile de combat a une réserve de ravitaillement (0 à 100 %). Elle se remplit dans une zone ravitaillée et se vide hors zone, plus vite en mouvement et au combat. Sources : le Centre logistique (racine), les usines et l'ACU (racines locales qui ne relaient pas) et les relais logistiques reliés en chaîne au Centre. Couper un relais coupe tout ce qui est derrière lui. Exemptés : bâtiments, ingénieurs et ACU (l'ACU garde une autonomie complète). Les SACU fonctionnent sur batterie comme les autres unités.

## Unités à sec
à sec, épuisé, épuisée, sans ravitaillement, réserve vide, batterie vide
Les pénalités sont progressives, sans falaise. La cadence reste proche de 100 % jusqu'à 50 % de réserve, puis chute (0,5 à 35 %, 0,19 à 20 %) jusqu'à un plancher de 0,16 (riposte minimale). La vitesse baisse doucement jusqu'à 0,486 à 10 %, puis linéairement jusqu'à 0,1 à 1 %, et 0 à 0 %. Sous 20 %, la batterie se vide plus lentement (×5 à 1 %). Seuils de décision : critique = 12 % (se retirer maintenant, il reste ~2 % à drain réduit avant la chute de vitesse), à sec = moins de 5 % (vitesse < 0,27) : l'unité ne peut ni rejoindre un front ni se replier seule. Une mauvaise gestion du ravitaillement rend une armée presque inutile.

## Relais logistique
relais, relais logistique, nœud logistique, noeud logistique, dépôt
Relais T1, T2, T3 améliorable sur place : plus haut palier = plus grand rayon et plus gros débit. Il doit être relié au Centre (directement ou par d'autres relais) et alimenté en énergie : en pénurie, il passe hors ligne. Le Nœud logistique (T4) est un grand dépôt. Les relais comptent dans le cap.

## ACU et SACU face au ravitaillement
batterie, acu autonome, sacu batterie
L'ACU garde une autonomie complète. Les SACU fonctionnent sur batterie : batterie vide, ils subissent les pénalités. L'ACU et les SACU ravitaillent leurs voisins avec un débit réduit quand leur batterie baisse (même formule que le drain ; plancher ×0,5 pour les SACU).

## Research Mode
research mode, rm, recherche, rp, paliers, déblocage
Mod de DarkSide : les unités et les paliers technologiques (T2, T3, expérimental) se débloquent avec des points de recherche (RP). Une unité d'une autre faction, ou non recherchée par son propriétaire, peut être supprimée ou bloquée si on la lui donne.

## Station de recherche
station, station de recherche, labo, laboratoire
Bâtiment WAFL qui convertit de l'énergie en points de recherche. T1 améliorable en T2. Un bouton (fiole) active ou coupe la conversion.

## Dark Legacy
dark legacy, dl, darklegacy
Mod de DarkSide qui ajoute de nombreuses unités et rééquilibre le jeu. Les améliorations de tourelles y sont lentes ; les défenses antimissiles aussi.

## Partage des extracteurs
extracteur libéré, équilibre, mex share, réservation
Le Coop Patch libère des extracteurs ou centrales à hydrocarbure des IA alliées pour un joueur humain en retard : l'IA récupère son bâtiment et réserve l'emplacement 4 minutes au joueur, qui doit y construire le sien.

## Leviers de l'IA
leviers, ordres, que peux-tu faire, aide
L'IA alliée peut : envoyer son groupe d'attaque défendre, tenir ou frapper une zone ; donner de la masse, de l'énergie ou des points de recherche ; orienter sa production (terre, air, mer, tech, rush, défense) ; changer de posture (rush, tech, tortue, contre). Elle ne peut ni éclairer, ni replier une unité précise, ni construire à la demande.

## Urgence
urgence, urgent, !!
Écrire « ia !! … » ou « urgent » : l'IA répond tout de suite, en une phrase, et agit sans délai.
