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
