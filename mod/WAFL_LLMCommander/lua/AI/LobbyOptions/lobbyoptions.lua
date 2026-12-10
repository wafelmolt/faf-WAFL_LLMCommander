LOG("WAFL_LLM lobby: lobbyoptions.lua charge (diag PR #91)")
-- Colonne « LLM » du lobby : voir lua/ui/LobbyColumn.lua (le hook de lobby.lua n'est pas applique par le jeu).
do
    local ok, err = pcall(function() import('/mods/WAFL_LLMCommander/lua/ui/LobbyColumn.lua').Install() end)
    if not ok then WARN('WAFL_LLM lobby: ' .. tostring(err)) end
end
-- [WAFL] LLM Commander - options de lobby (section "AI Options").
-- Lue par le sim (ScenarioInfo.Options.WAFL_LLM_Debug) : identique chez tous les joueurs.
AIOpts = {
    {
        default = 1,
        label = "LLM Commander : mode debug (chat des IA)",
        help = "off = les équipes 100 % IA pilotées par LLM Commander restent muettes. on = elles parlent dans le chat « tous », échanges entre IA compris. Sans effet sur les équipes qui comptent un humain.",
        key = 'WAFL_LLM_Debug',
        value_text = "%s",
        value_help = "Mode debug LLM Commander : %s",
        values = {
            'off', 'on',
        },
    },
    {
        default = 1,
        label = "LLM Commander : IA pilotées",
        help = "Quelles IA sont pilotées par LLM Commander : alliées d'un humain (défaut), aucune, l'équipe N du lobby (1 à 8) ou toutes. « slots » : seules les IA cochées dans la colonne « LLM » de la liste des joueurs du lobby. Une seule équipe réelle (alliance du moteur) est pilotée, jamais un mélange. Un camp piloté sans humain est autonome (points stratégiques, alertes, hauts faits), sans chat. Test A/B : ne piloter qu'un camp. Il faut un joueur pour héberger le pont (ou un observateur, si l'option expérimentale « hôte observateur » est on).",
        key = 'WAFL_LLM_Piloted',
        value_text = "%s",
        value_help = "IA pilotées par LLM Commander : %s",
        values = {
            'allies', 'none', 'team1', 'team2', 'team3', 'team4', 'team5', 'team6', 'team7', 'team8', 'slots', 'all',
        },
    },
    {
        default = 1,
        label = "LLM Commander : hôte observateur (expérimental)",
        help = "off = un observateur ne peut pas héberger le pont. on = un poste observateur peut l'héberger (partie 100 % IA, test A/B). Expérimental : à vérifier que le moteur livre ses ordres au sim.",
        key = 'WAFL_LLM_ObserverHost',
        value_text = "%s",
        value_help = "Hôte observateur LLM Commander : %s",
        values = {
            'off', 'on',
        },
    },
    --#DEBUG-BEGIN
    {
        default = 1,
        label = "LLM Commander : période de l'état (s)",
        help = "Secondes de jeu entre deux envois de l'état au pont : 10 (défaut), 5 ou 15. Plus court = pont plus réactif mais plus de mémoire consommée par le journal du moteur (limite 4 Go du jeu) ; plus long = l'inverse. Le sim annonce la valeur au pont, qui adapte ses calculs.",
        key = 'WAFL_LLM_StatePeriod',
        value_text = "%s",
        value_help = "Période de l'état LLM Commander : %s s",
        values = {
            '10', '5', '15',
        },
    },
    {
        default = 1,
        label = "LLM Commander : bissection mémoire (test)",
        help = "full = tout actif (défaut). state = état envoyé au pont + sonde mémoire, sans leviers ni suivi des ACU. probe = sonde mémoire seule. bench1 = banc d'appels moteur isolés, bench2 = banc de fonctions du sim, bench3 (= bench) = banc d'EmitState découpé, bench4, bench5 et bench6 = bancs du LOG d'une ligne d'état (contenu, classes de caractères, alphabets d'encodage) (un test différent par fenêtre à partir de 2 min, rien n'est envoyé au pont). etapes = comme state, avec le renseignement ennemi activé par paliers de 3 min de jeu à partir de 2 min (leviers+blobs, puis points d'intérêt, forces, marqueurs, puissance). Sert à trouver quelle partie du mod fait monter la mémoire du jeu ; en dehors de ce test, laisser sur full.",
        key = 'WAFL_LLM_Bisect',
        value_text = "%s",
        value_help = "Bissection mémoire LLM Commander : %s",
        values = {
            'full', 'state', 'probe', 'etapes', 'bench', 'bench1', 'bench2', 'bench3', 'bench4', 'bench5', 'bench6',
        },
    },
    --#DEBUG-END
}
