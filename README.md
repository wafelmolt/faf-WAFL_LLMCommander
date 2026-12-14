# [WAFL] LLM Commander — 0.2.0-preview

🇫🇷 [Version française](README.fr.md)

Bridge between a FAF game and an LLM. An allied AI answers in chat and drives its levers
(group orders, gifts, production, posture, ACU, economy, research, roles) through tool calls.
Current version: `VERSION` file (`0.2.0-preview` "Colossus", pre-release;
`version = 0.2` in `mod_info.lua`). History: [`CHANGELOG.md`](CHANGELOG.md).

> Note: the in-game keywords the AI and players use (`ordre`, `don`, `production`, `posture`, `acu`, `eco`,
> `recherche`, `role`, `dire`, `[[defendre ZONE]]`, `ia ping`…) are kept in French, as they are in the code.
> The knowledge base files `bridge/kb/*.md` are data read by the AI and stay in French.

## Repository contents
> **Contributors and AI agents: read [`docs/CODEMAP.md`](docs/CODEMAP.md) first** (generated code map: files, signatures, data flow, where to change what, pitfalls). Regenerate with `python3 tools/codemap.py`; CI fails if it is stale.

- `mod/WAFL_LLMCommander/`: the mod (sim + UI), signed Wafèlmolt. Copy it into `mods/`.
- `bridge/`: bridge program in Rust (`cargo build --release`; Windows: `--target x86_64-pc-windows-gnu`).
- `tools/check_lua50.sh`: checks that every `.lua` file of the mod loads under Lua 5.0 (the game's version), compiled from lua/lua.
- `tools/fake_game.py`: out-of-game test bench (the mod's real Lua + a fake engine, needs `pip install lupa`).
- `tools/mock_llm.py`: local fake LLM server (OpenAI or Anthropic stream) to test without a key.

## How it works
- **Game → bridge**: the mod writes `WAFLLLM Z<letters>` lines into the game log (the JSON is encoded in base 52, letters only, because the engine's `LOG` keeps much more memory for punctuation; `tools/wafl_decode.py` decodes a log, and the old `WAFLLLM {json}` format is still read):
  `ui_hello`, `sim_hello`, `chat`, `state` (every `state_period` seconds of game time, announced in `sim_hello` together with `trend_secs`, with `intel`), `sent`, `ack`, `pong`,
  `poll` (diagnostic every 15 s), `master`, `ignored`, `err`.
- **Bridge → game**: the bridge writes `inbox/bNNNNNN.lua` (`Batch = { seq, actions = {...} }`).
  The UI lists the inbox every 0.3 s (`DiskFindFiles`: `DiskGetFileInfo` does not see files created after launch), reads `b<next>.lua`
  (`doscript`) and sends it through `SimCallback{Func='WAFL_LLM'}`. It therefore reaches all
  players on the same tick, with no desync.
- **Actions**: `say` (the AI speaks through `SimSyncUtils.SyncAIChat`), `ping`, `state`.
- **Backpressure**: only one unread batch at a time; the next one leaves as soon as the game has read the previous one (`sent`).
  Pending messages are grouped into the next batch (16 actions at most).
- **Master bridge**: the first player whose bridge sends a batch is retained by the sim,
  and the batches of other players are ignored.
- **Captured chat**: wrapper around `ChatController.OnReceive`, which also receives
  AI messages (`ai = true`). Deduplicated by `msg.Id`.

## What the AI knows (state, mod v4)
- Per army: income, stockpiles (and fill %), spending, units by type, start area.
- Totals per side and reports **precomputed** by the bridge (small models get additions wrong).
- Economic alerts for our side, computed by the bridge: mass overflowing, mass or energy running dry.
- **Spotted enemies** by the AI's team: 3x3 map (NW … SE), units by type and by zone,
  trend since the previous snapshot, and threats near each allied base (20% of the map).
  Only what the team sees (vision, radar, sonar, omni via `GetBlip`): no fog-of-war cheating.
- **Enemies estimated by observation** (v4): each spotted enemy unit is noted when discovered
  and removed when its destruction is seen (seen at the previous snapshot, or a wreck near one of our units);
  a mobile unit not seen for 3 min is forgotten. Enemy economy = minimum derived from the production
  of the spotted buildings. The bridge never gives the model the real enemy economy or headcounts
  (they stay in the log for analysis).

## Key points and danger (0.1.0-preview)
At each summary (`state_period`, 10 s), the mod computes, for the team of each allied AI: ACU, SACU, experimentals,
anti-missile defenses, missile launchers, Logistics Center, threatened relays, bases and forward outposts, with their
exact position, health and a danger index (none, low, medium, high, critical): known enemies within
firing range (max weapon range from the blueprint) and those that could be within 60 s (blueprint
speed). Enemy targets (bases, missile launchers, strategic artillery, experimentals, ACU) stay
in memory under the fog at their last seen position. Read-only computation: no effect on the
game, no desync risk.

## Urgency, threat watch and arbitration (0.1.0-preview)

- **Urgency**: « ia !! défends ma base », « … !! », « urgent » or « urgence » bypasses the delay between
  two questions; the AI answers in one sentence and acts immediately.
- **Watch** (bridge, no LLM): at each state, the bridge compares the danger of each key point with the previous one.
  An ACU that goes to « medium » danger, or another key point to « HIGH », triggers an Alert ping,
  a marker on its position and an alert from the allied AI (one per key point every
  `--alert-cooldown` seconds).
- **Arbitration**: the state given to the LLM lists its combat groups by zone (mass, average supply,
  dry units) and, if several key points are threatened, a stake / threat / nearest group table,
  ACU first, then Logistics Center. Supply is read from Supply Network (`SNReserve`) when it
  is active.

## Feats (0.1.0-preview)

For each army of the team, the bridge tracks the enemy mass destroyed (engine statistic
`Enemies_MassValue_Destroyed`). A 30 s spike (at least 2,000, and three times the army's usual rate over
~5 min), sustained over two consecutive states, makes the allied AI react in one sentence: it congratulates the player,
or soberly rejoices if it is the AI itself. An enemy strategic target seen destroyed (ACU, experimental,
missile launcher, anti-missile defense, strategic artillery) also triggers a reaction. One
reaction per spike, then 3 min of silence for the AI (30 s after an ACU). `--no-feats` disables everything.

## Knowledge base (0.1.0-preview)

A small SQLite database (FTS5, in memory) inside the bridge:
- `bridge/kb/glossaire.md`: FAF and our mods' abbreviations (ACU, SMD, mex, snipe, RP…);
- `bridge/kb/regles.md`: rules of our mods (Logistics Center, supply, dry units, Research
  Mode, research station, extractor sharing, AI levers);
- unit sheets: at launch, the sim sends a summary of every loaded unit blueprint
  (game and mods, `bp` lines), reindexed at each game.

File format: one `## Title` section per entry, first line = keywords, then the text. They are
compiled into the bridge (edit, then recompile). For each player message, the bridge searches
the message terms in titles and keywords, and adds to the prompt at most 2 glossary or rules entries
and 3 unit sheets. The bridge log lists them (`[base] … extract(s)`).

## Data collection (0.1.0-preview)

At the start of each game, a window asks each player whether they agree that their nickname, messages
and army state are sent to the generative AI (LLM) for which the host is responsible. The choice goes
through the sim (same tick everywhere) and the host's bridge reads it in the log.

- **Accept**: the player is handled normally.
- **Refuse**: their messages and signals are ignored, and their army, bases and key points
  are removed from the state sent to the LLM. They stay in the game.
- **Host refusal** (the player running the bridge): the bridge stays inactive for the whole game.
- As long as a player has not answered, they are handled as if they had refused.
- « Remember my choice » keeps the answer in the game preferences. It is asked again when
  `VERSION` changes in `lua/ui/Consent.lua` (increase it whenever the text or the data change).

## Signals and markers (mod v6, request from Wafèlmolt of 01/12)
To follow the AI without reading the chat, and to check that its decisions match the game:
- each « zone X » quoted by the AI places a **text marker** (30 s) on the zone, with what is known there
  about the enemy (« N: 21 land 4 sea (+3) »); one zone per AI every 30 s;
- an immediate action emits the game **signal** at the targeted point: Alert (defend), Move (hold),
  Attack (strike), through FAF's standard `AISendPing` function, visible to allies only;
- an automatic alert places an Alert signal and a « Threat » marker on the targeted base, without
  waiting for the LLM; a production or posture change places a marker on the AI's base.
- Markers: never « engi » nor « smd » (M28 reads them as requests).
Short answers: one sentence (two at most are spoken in chat, the rest is cut); the strategic
point only speaks if it changes something.

## AI levers (tools since v12; state 0.1.0-preview)
Since v12, the levers are given to the model as **tool calls** (function calling, OpenAI API
as well as Anthropic): `ordre`, `don`, `production`, `posture`, `acu`, `eco`, `recherche`, `role`, `dire`,
with a JSON schema. The model only receives the tools allowed in the context (alert: `ordre`
defend/strike; strategic point: `ordre` strike, `production`, `posture`, `acu`, `eco`,
`recherche`, `role`; signal: the same without `ordre`), cannot invent any, and each call is
converted into a tag then checked like one. `--leviers balises` goes back to the old mode, for a model that does not handle tools:
the AI adds tags to its answer; the bridge removes them from the chat, checks that they are allowed, and
sends them to the mod (SimCallback: identical for everyone, and in replays).
- `[[defendre ZONE]]`, `[[tenir ZONE]]`, `[[frapper ZONE]]`, `[[defendre base]]`: DarkLegacyAI attack
  group (`DLAIAttack.PingOrder`, like the Attack/Move/Alert signals). One order / 30 s.
  A strike targets the center of the enemies seen in the zone.
- `[[donner masse|energie|recherche N PSEUDO]]`: gift to an allied human player, by default the one speaking
  (at most half of the stockpile, one gift / 45 s per player and resource).
- `[[production terre|air|mer|tech|rush|defense|normale MIN]]`: M28 personality flags
  (`M28PersLand`…), original values restored on expiry (10 min at most).
- `[[posture rush|tech|tortue|contre MIN]]`: DarkLegacyAI adaptive phase, held for the duration
  (`WAFL_SetPhase` hook on `DLAIBrain.lua`), then DLAI takes over again.

New levers in 0.1.0-preview (details in `CHANGELOG.md`):
- `ordre frapper` accepts a blob number (`frapper blob N`) or a zone; a strike decided on its own
  requires mobile enemies seen. Combat earns research points: a passive AI falls behind.
- `acu` (advance / normal, N min): the ACU advances to the front; engagement is graded by a continuous
  risk (danger, HP, early game), without refusal. Requires the DLAI Coop Patch.
- `eco` (N min): priority to the economy (TECH phase + tech production). It counts as a posture change.
- `recherche` (`pv_acu`, `pv_terre`, `pv_air`, `pv_marine`, `pv_base`): queues a Research Mode HP
  research level; one request per 90 s and per AI.
- `role` (attack / support): role split between piloted allied AIs, the first to speak
  decides and the other takes the opposite; split assigned automatically at the first strategic point, posture contrary to
  the role refused.
- Coordination: each AI sees the posture and production of the other allied AIs; 10 min hysteresis
  between two posture changes (refused by the bridge, announced in « Tes leviers »).
- Pilot type detected at startup (`m28`, `dlai`, `vanilla`): the bridge only offers the LLM the
  usable tools (`dlai` loses `production`, `acu`, `eco`; `vanilla` keeps only `recherche`, `don`, `dire`).

When the AI can act (Wafèlmolt's choice, 01/12):
- **on request** from a human player: all levers;
- **automatic alert** (≥ 8 mobile enemies near an allied base, rising; one per base / 2 min):
  it warns, and can only defend or strike;
- **strategic point** every 3 min: it can change its production and posture on its own,
  announcing it; otherwise it answers « RAS » and says nothing.
- **player signal** (mod v11): an Attack, Alert or Move signal from a human is relayed
  to the bridge (hook on `SimPing.SpawnPing`); DLAI already executes it, the allied AI comments on it in one sentence
  and can only adjust its production or posture. One comment per player / 30 s.

Consistency (mod v11): a sentence announcing a gift is only spoken if a gift leaves in the same answer
(otherwise the bridge removes it), and without an amount: the game displays the real amount and what limited it
(« 175 mass sent to X out of 300 requested: I keep half of my stockpile »). Our markers
write a `lever` line (`"quiet":true`) in the log, to tell them apart from M28's.
**Piloted AIs**: lobby option « LLM Commander : IA pilotées » (AI Options section, identical for everyone): allies of humans (default), none, team 1, team 2, all. The sim announces the option in the state and the bridge complies; a piloted side without humans is autonomous (no chat). A non-observer player is needed to host the bridge.

**A/B test** (DLAI+LLM against DLAI alone): 2 AIs vs 2 AIs, option « team 1 » (a single piloted side), 3 games alternating the piloted side and the map; run `tools/audit.py`: the « A/B comparison » section gives mass income 10-25 min, final units, enemy mass destroyed and survival per AI.

Options: `--no-alerts`, `--alert-min N`, `--alert-cooldown S`, `--review MIN` (0 = never), `--parallele N` (simultaneous automatic calls, default 2).
The model sees its current delays and levers (« Tes leviers : … »). A refusal by the game is said in chat.

Warning: the naval minimum of [WAFL] DarkLegacyAI Coop Patch also changes `M28PersNavy`.

## Build and package (GitHub CI, since v7)
Each push runs `.github/workflows/package.yml`: bridge tests, Linux and Windows compilation,
end-to-end test out of game (`tools/e2e.sh`), then a downloadable archive in the run's
Actions tab: `WAFL_LLMCommander_<VERSION>-SNAPSHOT.yyyymmdd+SHA` (mod, binaries, launcher;
`<VERSION>` = `VERSION` file). A `v<VERSION>` tag publishes a Release without the SNAPSHOT suffix,
as a pre-release if the version contains a suffix (`-preview`).

## Automatic launch with the game (Windows, and Linux without bash)
The bridge can launch the game itself: `--jeu` **last**, after its own options. It starts in the
background, launches the game with its arguments intact and stops when the game closes. In the FAF
client, same field as on Linux (game command line format, `"%s"` by default):
```
"C:\Jeux\wafl-llm\bin\wafl-llm-bridge-windows-….exe" --mode ecoute --jeu "%s"
```
For the host: `--mode llm --provider … --model … --api-key-env NAME` instead of `--mode ecoute`; the
key stays in a Windows user environment variable (Settings › System › Environment
variables), never in this line. Log: `%LOCALAPPDATA%\wafl-llm\bridge.log`.
Game logs are searched by default in `%APPDATA%\Forged Alliance Forever\logs`, otherwise
`C:\ProgramData\FAForever\logs` (`--logs` for another folder). If the bridge does not start, the game
launches anyway.

## Automatic launch with the game (Linux)
`bin/wafl-llm-run.sh` starts the bridge, launches the game, then stops the bridge on exit. In the FAF
client, command line options: `bash "/path/bin/wafl-llm-run.sh" "/path/faf-optimize.sh" %s`
(or `bash "/path/bin/wafl-llm-run.sh" %s`). The leading `bash` is needed with the CI archive,
which does not keep execute permissions (the launcher makes the bridge executable by itself). Configuration: copy `bin/env.example` to
`~/.config/wafl-llm/env` (key, model, options; `chmod 600`). Log: `~/.local/state/wafl-llm/bridge.log`.
Replays and observers: the mod sends nothing and the bridge never calls the LLM.
Limit: if the game command returns before the game ends (a launcher that detaches),
the bridge stops too early.

## Speech synthesis (v13, `--tts` option) — ON HOLD
Since 02/12/2026, CI builds no longer have voice (quality judged insufficient). To
try it anyway: `cargo build --release --features tts`. The text below describes that build.

Messages from allied AIs are read aloud, offline, by [Piper](https://github.com/rhasspy/piper)
(separate program, not bundled). Installation, Linux or Git Bash on Windows:
`bash bin/install-voix.sh` (Piper and 4 French voices in `~/.local/share/wafl-llm/`).
- **Fixed voice per M28 character** (`aiBrain['M28ChatPers']`, passed on by the mod): Fletcher, Hall,
  Celene, Rhiza, Vendetta, Amalia, Kael, Gari, Dostya, Hex5, Brackman, QAI, Thel-Uuthow, Oum-Eoshi.
  Gender, speed and pitch in `bridge/src/tts.rs`. QAI: near-human voice, very monotone, no
  effect. Seraphim: French only, deep and slow, light reverb, no background voice.
  Other AI: voice derived from its name, stable from one game to the next.
- The LLM also receives the character's tone (Fletcher cocky, Kael icy…).
- Not read: the game's « (… sent to …) » lines and the recorded lines « [Fletcher] … »,
  already voiced by the game.
- `--mode ecoute`: for a player who is not the host (AzKite). No LLM or key, nothing is
  sent to the game; voice only.
- Test without a game: `wafl-llm-bridge --tts --tts-test QAI "Votre défaite est calculée."`
- Per-AI override in `~/.config/wafl-llm/voix.toml`:
  ```toml
  [Fletcher]
  modele = "fr_FR-gilles-low"
  vitesse = 1.0
  hauteur = -2
  ```
- Playback: `pw-play`, `paplay` or `aplay` on Linux; Windows built-in player.

## Installation
1. Copy `WAFL_LLMCommander` into the `mods/` folder (and delete the old `WAFL_LLMBridge` if it exists) (AzKite too: it is a sim mod,
   to enable in the lobby). It loads after all WAFL mods. It is not in
   `wafl_order.py`: adding it there would force republishing the others.
2. Run the bridge **on a single player's machine**:
   - test without an LLM: `./wafl-llm-bridge-linux` (echo mode);
   - with an LLM, two API families (`--provider`):
     - `openai` (default): any OpenAI-compatible `/chat/completions` API (OpenAI, Ollama,
       llama.cpp, vLLM, LM Studio, OpenRouter…). Local example with Ollama:
       `./wafl-llm-bridge-linux --mode llm --base-url http://localhost:11434/v1 --model qwen3:8b`
     - `anthropic`: Messages API, for example
       `ANTHROPIC_API_KEY=... ./wafl-llm-bridge-linux --mode llm --provider anthropic`
       (default model `claude-haiku-5-5`, effort `low`).
   - Key: read from `--api-key-env` (default `OPENAI_API_KEY` / `ANTHROPIC_API_KEY`),
     optional for a local server. `--effort` is only sent if given
     (`reasoning_effort` on the OpenAI side).
   - OpenRouter (free): `--base-url https://openrouter.ai/api/v1 --api-key-env OPENROUTER_API_KEY
     --model particle-ai/particle-1:free` (best of the 01/12 bench: first word 0.3 s, correct facts).
     For a reasoning model (Nemotron, ERNIE), add
     `--extra-body '{"reasoning":{"enabled":false}}'`, otherwise it may spend everything on thinking
     and answer empty.
   - **Dynamic reasoning** (v12): the bridge enables reasoning, minimal effort (OpenAI/OpenRouter; Anthropic: adaptive, effort low), for only one strategic point in 3 (the first of each AI, then one in three)
     (nobody waits for the answer; cap raised to 2000 tokens), and turns it off
     elsewhere when the API allows it (OpenRouter: `reasoning.effort`, which replaces `--extra-body`
     for that call; Anthropic: adaptive or disabled `thinking`). No option to set.
   - **Cost safeguards** (paid model): `--budget 0.50` (in $, for the whole bridge lifetime),
     `--max-requests N`, `--cooldown 5` (seconds between two questions from one player),
     `--max-tokens 600` (default). The cost comes from the server (OpenRouter provides it) or from
     `--price-in` / `--price-out` ($ per million tokens). Budget reached: the AI answers
     « (j'ai épuisé mon budget de réflexion pour cette session) » without calling the LLM.
     Absolute lock on the provider side: prepaid credit without automatic top-up, and a
     key dedicated to the bridge with its own limit.
   - Options: `--logs`, `--mods` if the default paths are not right, `--all-chat`.
3. In the game chat: `ia ping`, then `ia <message>` (or the AI's nickname).

## To verify in a real game (the decisive test)
- Does the game see a file created in `inbox/` after it launched? If not, the bridge
  prints « ⚠ le jeu n'a pas lu b000001.lua », and the `poll` log line shows
  how many files the game sees. In that case, switch to plan B: DLL or simulated keystrokes.
- Log latency: the bridge prints « lot N lu par le jeu en X ms » and the ping round trip.

## Auditing a game (no LLM, free)
After a game, at home:
```bash
python3 tools/audit.py ~/.faforever/logs/game_NNN.log --bridge ~/.local/state/wafl-llm/bridge.log -o audit-NNN.xml
python3 tools/audit.py ~/.faforever/logs/game_NNN.log --bridge ~/.local/state/wafl-llm/bridge.log --format text

**Balance of power (measurement only, issue #66)**: the sim logs every 15 s, in the `power` field of the state, the power of the team's groups and that of the known enemy (ground, air, anti-air classes: n, HP, sustained DPS, opening salvo, range), the confidence `c` (share of enemy force seen) and, if Supply is active, the reserve and the cadence factor. No decision uses it yet. `python3 tools/power_calibrate.py game_*.log` compares headcounts, linear law, quadratic law, mixture and Euler simulation against the loss balance at 3 min (rank correlation, correct sign).
```
The script cross-references the game log and the part of the bridge journal that concerns it:
- **consistency**: gifts announced but not sent, nonexistent levers (fallback, construction…), quoted figures
  not found in the state, player requests without an answer within 30 s;
- **tactics**: enemies in the zone of an order before, 60 s and 120 s after; threats near a base
  (≥ 8 enemies) and the AI's reaction (order, alert or none);
- **tactics**: enemies seen in the targeted zone at 0/60/120 s, losses of each side 3 min before and after each order, gaps of more than 8 min without an order, strikes toward a zone with 1 enemy seen or fewer;
- **strategy**: forces by category (us, enemies seen, real enemies) at each change of
  production or posture and 3 min later; share of enemy forces actually seen;
- **cost and performance**: LLM calls by type, RAS, cost, 429 refusals, game speed per
  5 min slice, heap, probable memory crash.

XML output by default, conforming to `tools/audit-1.1.xsd` (namespace
`urn:wafl:llmcommander:audit:1`, attribute `schemaVersion`). Check:
`xmllint --noout --schema tools/audit-1.1.xsd audit-NNN.xml`. An optional addition to the report keeps
the schema at 1.x; an incompatible change goes to 2.0 with a new namespace.

### Audit as a `wafl-reporting` plugin (WASM, issue #153)
`audit/` is the same audit in Rust (XML only, same output as `tools/audit.py` byte for byte, tested on three reference games), built as `wafl_llmc_audit.wasm` and published with every release as `wafl-llmc-audit-plugin_<version>.zip` (`wafl_llmc_audit.wasm` + `wafl_llmc_audit.errors.json`). It is a middleware plugin (ABI 1.0, see `contract/plugin-abi/CONTRACT.md` in faf-WAFL_Reporting): it reads `game_<id>.log` and `bridge.log` and adds `audit-<id>.xml`; a game without any `WAFLLLM` line gets no audit. Reporting never downloads it: put both files in the Reporting plugins folder and enable it (`--plugins wafl_llmc_audit` or `WAFL_ENABLE_PLUGINS=wafl_llmc_audit`). The generation date comes from the host (`now`), a plugin has no clock. Build and test: `cd audit && cargo test --release && cargo build --release --target wasm32-unknown-unknown`. Check against the contract: `wafl-reporting plugin-check wafl_llmc_audit.wasm --vectors audit/vectors`. `tools/audit.py` stays until the Rust port is validated on more games.

## Tests done (state as of 07/12/2026)
- `cargo test` and `tools/e2e.sh` green in CI on the release branch (0.1.0-preview).
- First tests (01/12):
  - The mod's Lua loads (5.4 interpreter, FA stubs), and the JSON encoder is verified.
- End to end out of game (`fake_game.py` + Linux binary): ping → pong, echo answers,
  unaddressed messages ignored, ACKs and sequential batches.
- `llm` mode tested with `mock_llm.py` for both providers: answer split into sentences
  as the stream flows, each sentence spoken in chat as soon as it is complete.
- A real API and the real game have been tested in games since 01/12.

## Planned next
See the « À venir » (Upcoming) section of `CHANGELOG.md`.

## License
MIT, see `LICENSE`. Copyright (c) 2026 Wafèlmolt.
