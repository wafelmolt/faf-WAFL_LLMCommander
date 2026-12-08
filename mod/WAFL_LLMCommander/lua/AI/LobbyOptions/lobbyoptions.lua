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
        help = "Quelles IA sont pilotées par LLM Commander : alliées d'un humain (défaut), aucune, équipe 1, équipe 2 ou toutes. Un camp piloté sans humain est autonome (points stratégiques, alertes, hauts faits), sans chat. Test A/B : ne piloter qu'un camp. Il faut un joueur pour héberger le pont (ou un observateur, si l'option expérimentale « hôte observateur » est on).",
        key = 'WAFL_LLM_Piloted',
        value_text = "%s",
        value_help = "IA pilotées par LLM Commander : %s",
        values = {
            'allies', 'none', 'team1', 'team2', 'all',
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
}
