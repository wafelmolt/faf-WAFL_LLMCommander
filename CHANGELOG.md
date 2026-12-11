# Changelog — [WAFL] LLM Commander

🇫🇷 [Version française](CHANGELOG.fr.md)

All changes to the `WAFL_LLMCommander` mod and the `wafl-llm-bridge` bridge.
Format inspired by [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Since 0.1.0-preview, the version is the one in the `VERSION` file (semver); before that, vN (`version` in `mod_info.lua`, `vN` suffix of the uid).
Archives not yet validated in a game are named `-SNAPSHOT.yyyymmdd+SHA`.

> Identifiers, lobby options, tool names, log lines and in-game keywords (`ordre`, `frapper`, `defendre`, `point stratégique`…) are kept in French, as they appear in the code and logs.

## [0.3.0-preview] — unreleased (not validated in a game)
- Chat: at game start the bridge announces which model pilots each AI (« <AI> (équipe N) est pilotée par <model> »), in the « all » chat. New `announce` action. The bridge log line `[llm] <AI> réfléchit…` now carries the model name. Not tested in a game.
- Floating label above each piloted AI's ACU: provider icon + model name, drawn by every client's UI for the ACUs it can see (`lua/ui/ModelTags.lua`, `hook/lua/UserSync.lua`; the sim sends the ACU id in `Sync.WAFL_ModelTags` from the `announce` action). The AI nickname is never modified. Not tested in a game.
- Lobby: provider icon next to the selected model (16x16 `.dds` in `textures/llm/`, from Lobe Icons, Remix Icon or own monograms; status per icon in `docs/icon-licenses.md`, generator `tools/gen_icons.py`). The bridge picks the icon from the model name or API address, or `icon =` in `models.toml`.
- Lobby: the « llm » column now cycles (left click next, right click previous) between « none » and the models of the pool, instead of an on/off toggle; `WAFL_LLM` becomes a model id string (`true` still read as the default model). Bridge: model pool from repeated `--model` or `~/.config/wafl-llm/models.toml` (`--models FILE`; per-model `provider`, `base_url`, `key_env`, `effort`, `label`; `--model` overrides the file); each AI is asked with its own model (first entry = default). The bridge writes `inbox/models.lua` at start so the lobby lists the models without typing (to check in a game). Design: `docs/design-llm-per-slot.md`.
- Lobby: new « llm » column on each AI slot (host clicks to toggle, stored as player option `WAFL_LLM`); lobby option `WAFL_LLM_Piloted` = `slots` pilots only the ticked AIs. New `lua/ui/LobbyColumn.lua`, installed from `lobbyoptions.lua` because the game does not apply lobby hooks (to check in a game).

## [0.2.0-preview] "Colossus" — 11/12/2026
- **Highlights of 0.2 "Colossus"**: much lighter and more stable. The engine's `LOG()` was keeping ~300 bytes of memory per character of mixed punctuation (the real cause of the 32-bit 4 GB crashes in 4-AI games); the state is now written as letters only (base 52, #73) and as deltas with a packet header (#79), with a dynamic state period announced by the sim (#75). Memory slope measured at ~25 MB/min (60-100 before) and 4-AI games now run to the end (0:54 and 1:23 of game time, plateau ~3.2-3.3 GB) instead of crashing at 0:19-0:42. Also: piloting of enemy AIs from a lobby option (`WAFL_LLM_Piloted`, real alliances), team decisions, the ACU value and force-ratio measurements (#66/#67 step 1), the Lua 5.0 load test in CI, and the bridge published with the mod in every Release.
- Fix: team grouping now follows the engine's real alliances (read on both sides) instead of assuming teams; lobby option `WAFL_LLM_Piloted` accepts `team1`…`team8` and pilots a single real team (never a mix of two); the bridge logs each army's lobby team and real allies at start. Test: 2 teams of 2 AIs.
- **`acu_cmd` carries the M28 order tags**: when the Coop Patch provides `oUnit.WAFL_OrderLog` (hook `AI/M28Orders.lua`, DarkLegacyAIPatch PR #5), the new `ord` field lists the orders M28 attempted since the previous 2 s sample as `kind:description@file:line` (`*n` = repeats). Diagnostic only: ACUs alternate overcharge and move-to-base orders, with or without LLM Commander (games 28248271, 28248547).
- CI: every Release now ships the mod and the bridge together as two zips (`WAFL_LLMCommander_<VERSION>…-mod.zip`, `wafl-llm-bridge_<VERSION>….zip` with Linux/Windows binaries, `env.example`, `wafl-llm-run.sh`) plus `SHA256SUMS.txt`. Every push to `release/*` rewrites one rolling pre-release `snapshot-<VERSION>` (replaces `bridge-<VERSION>`), identified by `SNAPSHOT.<date>+<SHA>` in its title and file names and by the commit SHA in its body.
- Load order: Evolving Unit Cap and EvolvingCap DLAI Compat removed from the `after` list (merged into Supply Network v23 and SupplyNetwork DLAI Compat v22). No functional change.
- `tools/audit.py`: the `creux_ordres` finding (8 min without an applied order) now reports the ACU death tick and the number of orders the game refused inside the gap; a gap after the army's ACU died is level `info` (suffered, not a pilot failure). Game 28244998: 0 HTTP 429, 0 refused batches, 144 LLM calls; the gaps of armies 1 and 3 followed their ACU deaths (armies 3 and 1 at 50:04 and 52:22) and `no force available` refusals.
- **State packets: deltas, optional LZ, packet header (issue #76).** The sim no longer writes the full state every period. New line format `WAFLLLM Y<type><scheme><seq:2 letters><base 52 letters>`: type `F` (full state) or `D` (delta), scheme `R` (raw JSON) or `L` (byte LZ77, then base 52; kept only when shorter, tried only above 200 bytes), sequence number modulo 2704. A full state is sent at start, every 12 packets, and on request; `armies` and `intel` are keyed by army number. A delta is a patch from the last sent state: objects merge (`~` lists removed keys), same-length lists are patched per element (`~a`), anything else is replaced. The bridge (`bridge/src/packet.rs`, called from `follow.rs`) rebuilds the full state and hands the rest of the code the same `state` line as before; on a sequence gap (or a delta with no base) it ignores deltas and queues a `state` action in the inbox, which makes the sim send a full state (in `--mode ecoute` the next periodic full state fills the gap). Older `Z…` and `{…}` lines are still read. `tools/wafl_decode.py` rebuilds states too (so `audit.py` keeps working). Tests: `packet.rs` (patch, sequence wrap, gap, a real LZ packet written by the sim under Lua 5.0), `tools/test_state_packets.lua` + `.py` (run in CI). Measured offline on the state lines of game 28244128 (268 states): 28.7 KB per line before, 6.5 KB per delta and 13.5 KB per full state now, i.e. 7.7 MB → 1.9 MB of log (−75 %). Not measured yet: the memory slope of a 4-AI `full` game, and the Lua CPU cost of Diff/LZ.
- **Dynamic state period (issue #75).** The sim announces `state_period` (game seconds, `STATE_PERIOD * STATE_EVERY`) and `trend_secs` (window of the intel trends) in `sim_hello`; the bridge reads them (and updates on every new `sim_hello`) instead of assuming 10 s. Peak reaction = `FEAT_SUSTAIN_SECS` (20 game seconds) instead of 2 states; the peak habit decay is `1 - exp(-period / 245 s)` (= the old 0.96/0.04 at 10 s); the alert text states the real window and a per-minute rate. Sim: trend window = ~15 s of game time (`TREND_SCANS` derived from the period), `CLOSING` threshold scales with the period. Bridge tests run with 5, 10 and 15 s periods. The period is a lobby option (`WAFL_LLM_StatePeriod`: 10 default, 5 or 15 s). Fallback 10 s only for a sim that does not announce it. E2E fixture adapted to the 10 s cadence.
- **`ia ping` always answered.** When the pinging player has no army on an AI team (observer, host without army), the AI reply was muted as internal team chat, so the ping looked unanswered (game 28244998). The ping action now carries the army and the sim posts `pong` in the all chat; the bridge no longer queues a team-only say for it.
- **Two distributions.** CI now builds a classic archive (debug code removed at build time by `tools/strip_debug.py`: `WAFL_LLM_Bisect` option, bench sets, memory probe, `IntelStage`) and a debug archive (`…+SHA.debug`, everything compiled in). Same binaries, same uid. Markers in Lua: `--#DEBUG-BEGIN/END`, trailing `--#DEBUG`, `--#CLASSIC <code>`. `WAFL_LLM_Debug` (AI chat) is kept in both.
- **Memory bisection (test)**: new lobby option `WAFL_LLM_Bisect` (`full` by default = unchanged behavior; `state` = state sent to the bridge + probe, without levers or ACU snapshots; `probe` = probe only). Measurement of game 28241314 (4 piloted AIs, no player, crash at 19 min, 3,859 MB): retained sim Lua heap `ret` only 180 → 208 MB (+28 MB for 212 → 866 units), garbage ≤ 14 MB, small mod tables (`known` ≤ 495, `own` ≤ 395, `khist` 52, `blobs` ≤ 2) while the 32-bit addresses climb by ~100 MB/min: the sim's Lua-side memory is not the cause, the overhead is in the engine. Three 4-AI games (full / state / probe) locate the periodic part responsible.
- **Bisection, result of the `probe` and `state` games**: `probe` ~17 MB/min (= a game without LLMC), `state` 58 → 99 MB/min (= `full`): the cost comes from the state sent to the bridge (`EmitState`), not from the levers or ACU tracking; the emitted text weighs only 1.4 MB over 10 min. New mode `WAFL_LLM_Bisect = etapes` (stages): like `state`, with enemy intel enabled in 4-game-minute steps (0-4: summary and production only; 4-8: + `GetUnitsAroundPoint` enemy sweep; 8-12: + unit and zone memorization; then everything). The `mem` probe adds `stage` and `t` (game seconds).
- **Bisection, result of `etapes` (28241681)**: slope 28-43 MB/min at stages 1 to 3 (summary, sweep, memorization: the « memorization » bet is ruled out), then 55 → 93-100 MB/min from stage 4 (from ~12 min of game time): the cost is in the part of `TeamIntel` after memorization (levers, blobs, points of interest, forces, markers, power). `etapes` is refined: 3 min per step from 2 to 17 min, stage 4 = + `LeverState` and blobs, 5 = + `Poi`, 6 = + `Forces`, 7 = + blob markers, 8 = + `PowerIntel` and `ShareOut`.
- **Probable fix for the memory climb: category combinations built only once** (hypothesis, to validate in game). `etapes` bisection of games 28241681 and 28241939: slope ~30 MB/min up to the blobs, then 60-100 MB/min from the points of interest, growing with the number of units, while the Lua heap stays at 180-250 MB. A category combination (`categories.A * categories.B`, `+`, `-`) builds, inside the engine, a set of thousands of unit blueprints (Dark Legacy has many), outside the Lua heap: Lua's garbage collector does not see this memory and frees it late. `LLMSim.lua` rebuilt dozens of them per snapshot and per AI (`POI_CATS`, combat groups, free forces, counts, scouts…). They now go through `Memo(key, construction)`: a single construction per key. No behavior change. To measure: slope of `fa-mem.log` in a 4-AI game, `full` mode.
- **`WAFL_LLM_Bisect = bench` benchmark, 2 versions.** 1st (28243317): one isolated engine call per 2 min window, ~5,000 calls/s (`GetListOfUnits`, `GetUnitsAroundPoint`, `GetPosition`, `GetBlueprint`, `GetHealth`, `EntityCategoryContains`, category combination, `LOG` of 4 × 12 KB): no window above the baseline, slope ~17 MB/min everywhere, game heap 864 MB at 20 min: none of these calls makes memory climb. 2nd version: one real sim function per 90 s window, called 6 times every 0.5 s (a few dozen times the normal rate): `Poi`, `Forces`, `Blobs`, `PowerIntel`, `TeamIntel`, `EmitState`, summary + production, then an empty call. Nothing sent to the bridge, no decision; the `mem` probe records the window index (`bench`).
- **`bench` v2 benchmark (28243384): `EmitState` costs about 9 MB of engine memory per call.** `Poi`, `Forces`, `Blobs`, `PowerIntel` called in isolation and in bursts do not make memory climb (slope ~17 MB/min, like the baseline); `TeamIntel` burst: +154 MB/min; then the `EmitState` window (2 to 3 calls/s, i.e. ~20× the normal rate): +1,427 MB in one minute, crash at 10 min 36 of game time. At the normal rate (1 call / 5 s) that makes ~100 MB/min: the slope observed in `full`. The cost is therefore in `EmitState` outside `TeamIntel`: `ArmySummary`, `RecentProduction`, or the encoding/writing of the state. Bench v3: `EmitState` split into `BuildState` (construction) and `Json.Emit` (writing); 90 s windows in the order `encode` and `emit` (real state already built, replayed), `summary`, `build`, `state`.
- **Selectable benchmarks.** `WAFL_LLM_Bisect` accepts `bench1` (isolated engine calls), `bench2` (sim functions) and `bench3` (EmitState split; `bench` remains an alias of `bench3`). `bench4`: same state line written by `LOG` with altered characters (see bench3 result). The test sets remain in `LLMSim.lua` (`BENCH_SETS`) for the debug distribution.
- **`bench3` benchmark (28243455): the cost is in `LOG()` of the state line.** `encode` window (encoding only, ~12/s): flat (+11 MB/min); `emit` window (encoding + `LOG` of a 7.7 KB line, ~12/s): +947 MB of address space in half a minute, crash afterwards. About 3 MB of engine memory per 7.7 KB line, while 12 KB of `x` (bench1) cost nothing: the engine does not like this content. `bench4` benchmark to isolate the culprit character.
- **`bench4` benchmark (28243492): the content matters, neither quotes nor braces alone.** `LOG` of 4 lines/s of 7.7 KB: repeated `x` +69 MB/min, unique `x` +79, state line without quotes +721, without braces/brackets +704 (the raw one, 5th window, never reached: end of game). Baseline ~10 MB/min. `bench5`: 2 KB lines per character class (alphanumeric, spaces, punctuation, digits, letters) and `SPEW`/`WARN`.
- **`bench5` benchmark (28243525): the cost follows content variety, not size.** 4 lines/s of 2 KB, in MB/min (baseline ~12): `x` ≈0, digits only (212 chars) ≈0, letters only (927 chars) +21, `SPEW` ≈0 (filtered?), mixed alphanumeric +80, with spaces +70, punctuation only (861 chars) +139, `WARN` +141, raw +185. `bench6` benchmark (request from Wafèlmolt): same 1,500-byte source encoded in hex, base 16 letters, 26, 36, 52, 58, 62, 64, plus raw.
- **`bench6` benchmark (28243636): letters only cost ~5× less than raw JSON.** MB/min per 360 KB/min of source, baseline ~12 removed: 16 letters +22, base 52 +22, base 26 +47, raw +115, base 64 +138, hex +204, base 58 +211, base 62 +219, base 36 +225 (any alphabet mixing digits and letters is worse than raw).
- **Sim lines written in letters only.** `Json.Emit` writes `WAFLLLM Z<base 52>` (3 bytes → 5 letters, zero padding removed) instead of `WAFLLLM {json}`, to stop feeding the engine's `LOG` memory. The bridge (`follow.rs`, tests) and `tools/audit.py` (`tools/wafl_decode.py`) read both formats; the E2E checks the new one. To validate with a `full` game (expected slope well under the previous 60-100 MB/min).
- **`full` game 28243987 (22 min, 4 AIs, letters only): slope ~25 MB/min** (60-100 before, ~15 without LLMC), 0 decoding errors. Remaining: the state (6.4 MB of log, ~10 MB/min) → one state every 10 s instead of 5 s (`STATE_EVERY = 2`; levers and ACU snapshots stay at 5 s). Bridge side: alert text « since the last state (10 s) », peak habit decay of 0.96 (instead of 0.98) to keep ~5 min. Still to do: compensate the cadence delta in the bridge calculations (issue).
- **Sim memory probe** (measurement only, no decision changed; finding: 28240761, 4 piloted AIs without a player, 3,980 MB of 32-bit addresses at 28 min, Lua heap 1,164 MB, versus 2,490 MB and 800 MB in 28240963 without LLMC; same 4 M28 AIs, observer, cap 750: the only mod difference is LLMC, but the Lua heap only explains about 360 MB of the ~1,500 MB gap): `LLMSim.lua` logs `k:'mem'` every 60 s: `heap` (Lua KB, `gcinfo()`: Lua 5.4's `collectgarbage('count')` does not exist in Lua 5.0), `units` (living units, all armies), size of each of the mod's memoizations (`known`, `own`, `built`, `acu`, `khist`, `blobs`, `intel`, `profiles`, `gift`, `mark`, `scout`). With the `WAFL_LLM_Debug` option on, a full garbage collection precedes a 2nd measurement `ret` (retained heap excluding garbage). To read on the next game: if `ret` and the sizes stay flat while `fa-mem.log` climbs, the mod is not at fault on the Lua side.
- **Audit: bridge journal cut per game** (`bridge.log` is cumulative across games and was copied whole): `tools/audit.py` only reads the section of the audited game (from `[pont] === partie : …game_N.log ===` to the next `===` line: another game, bridge stop or restart; before, the bridge stop and following games of the same session polluted the last section). New option `--bridge-out FILE`: writes the excerpt (launch header + settings + the game's section), to send instead of the whole history; without `--bridge`, reads `~/.local/state/wafl-llm/bridge.log`. XML format unchanged: schema 1.1 kept.
- **Fix: `LLMSim.lua` no longer loaded** (game game_28240501, archive SNAPSHOT.20261208+9fb8a4e: `llmsim.lua(902): 'then' expected near '%'`, so no state sent to the bridge). The FA engine uses Lua 5.0, with no `%` operator: `PowerIntel` (#69) now uses `q - math.floor(q / n) * n` (valid in Lua 5.0 as in 5.4, the out-of-game test bench has no `math.mod`). Out-of-game tests (lupa, Lua 5.4) could not detect it. No other arithmetic `%` in `mod/`.
- **Lua 5.0 load test** (the FA engine is a modified Lua 5.0, not lupa's 5.4; PR #69 passed its tests but `LLMSim.lua` did not load in game because of `%`, fixed in PR #70): `tools/check_lua50.sh` compiles Lua 5.0 (lua/lua repository, tag v5.0) and runs `loadfile` on all the mod's `.lua` files; CI step before the other tests. Limit: syntax only, the lupa (5.4) tests remain to be ported.
- **Balance-of-power measurement** (issue #66, step 1 validated by Wafèlmolt on 08/12: measurements only, NO decision modified): new `lua/sim/LLMPower.lua` (pure functions, `tools/test_power.py`, 21 Lua tests via lupa) and `power` field in the state of each piloted AI, one measurement every 3 snapshots (15 s). Three classes per side: ground (HP + mobile shield, ground DPS), air (aircraft armed against ground), aa (all units armed against air); for each, n, real HP (research included, health applied), sustained DPS (damage × salvo ÷ cycle, excluding death, nuclear and countermeasures), `o` = salvo of the longest-range ground weapon, `r` its range. Ratios under the linear law (N h d = H D / N) and the quadratic law (√(H D)), geometric mix weighted by the confidence `c` (share of enemy force seen, `VisShare`): linear if little information, quadratic otherwise; `est` = estimated enemy force (seen ÷ c, capped ×10), `r` = ratio against the estimate, `rv` against what is seen alone; per-zone detail. Supply (if active): factor α = cadence according to the reserve (table from `SupplyConfig.Levels`, fallback copy), ACU excluded from the measurement (see #67), average battery and dry units of both sides, enemy relays seen; no attrition M(t). Limits: research damage bonuses not taken into account; enemy HP read from the engine (real max, health at last contact). `tools/power_calibrate.py` replays game logs and compares each predictor (headcounts, linear, quadratic, mix, 1 s Euler simulation over 180 s) with the loss balance at 3 min (Spearman rho, correct sign). Baseline measured on game_28239085: headcounts alone predict nothing (rho −0.02, correct sign 50% over 830 windows). The `power` field is not yet in the audit XSD (to add if the measurement proves useful).
- **ACU value: measurements only** (issue #67, step 1 validated by Wafèlmolt on 08/12; NO decision modified). Mass cost is not enough (Legacy ACU can be very unbalanced, some upgrades have no linear cost/power relation): the sim logs (`LLMSim.lua`, section « ACU value measurement », snapshot every 5 s): 1) `k:'acu'` per ACU (creation, each upgrade change, then every 60 s): list of upgrades with mass cost and CLASS (`ACU_CLASSES` table: dps, survival, mobility, eco, build, intel, strategic, unknown, with a tactical value coefficient per mass, initial values to calibrate), total cost, tactical value, HP, sustained weapon DPS from the blueprints (excluding anti-air, death, manual fire; upgrade bonuses applied by buff are not in it), power `s` = root(max HP × DPS), blueprint and `legacy` flag (heuristic: identifier starting with `g`); 2) `k:'acu_death'` on each ACU death (`OnKilled` callback, fallback by snapshot), 12 s later to let it explode: mass destroyed by the ACU's army during the window, its normal rate (last 60 s), explosion estimate = destroyed − normal rate, loss value (`ACU_BASE_MASS` 4000 + upgrade cost, × `ACU_VICTORY_MULT` 3 if the `Victory` lobby option is `demoralization`), net balance, HP at last snapshot, enemies within 40 and their mass, active ACU push. Combat power (`s`, tactical value) stays separate from loss value (victory condition). `tools/audit.py` / `audit-1.1.xsd` (optional additions, schema 1.1 not yet frozen): `acus` element (snapshots and deaths), findings `acu_perte_deficitaire` and `acu_amelioration_inconnue`, dedicated lines in the text format. To do after measurements over 2 to 3 games: calibrate the coefficients and the base, plug in the S model of issue #66, then (later) net-of-losses feats. Tested out of game (Lua stubs + audit on a synthetic log, XSD validation); the `OnKilled` callback and real upgrade names are to verify in game (an `acu_death` with `how:"releve"` signals the callback did not run).
- **Live loss balance and objective diversity** (audit 1.1 of game 28239085: MCS500 left 11 min without an order from 23:44 to 35:25, 26,661 mass lost against 13,554 destroyed; 14 orders out of 22 targeted zone C): the bridge computes in « Constats calculés par le pont » (findings computed by the bridge; new `bridge/src/trade.rs`, 4 tests): 1) the balance over a rolling 3 min of the AI's team, mass destroyed (engine counter `kmass`) against mass lost (= `kmass` of the opposing armies), with the numeric ratio; UNFAVORABLE LOSSES (PERTES DÉFAVORABLES) from 1,500 lost and more than 1.5 lost per 1 destroyed, with advice to fall back (`defendre`) or change objective; otherwise a simple balance line if at least 1,500 mass was exchanged; 2) OBJECTIVES TOO UNIFORM (OBJECTIFS TROP UNIFORMES) when at least 6 orders applied in the last 15 min, 60% or more of which target the same objective (zone, blob or base): advice to target a base, an experimental or a missile launcher among the enemy key points. The balance is the team's (the engine does not give losses per army). To measure in game: does the AI fall back or change target? Check the thresholds on game 28239085.
- **Team decision** (audit game_28239085: the AIs of one team receive the same intel and decided in duplicate — normal focus from all 4 AIs between t=4821 and 4971, 4 strikes on zone C between t=8750 and 8942; `role` and `consigne` tools: 0 calls): the autonomous strategic point is no longer launched per AI but **per team** (tools mode, at least 2 living piloted AIs with an M28/DLAI pilot). A single LLM call, decided by the AI whose timer comes up, describes the team (section « ÉQUIPE D'IA À PILOTER »: role, forces, levers of each AI) and distributes the orders. All action tools receive an optional `ia` parameter (nickname of the executing AI); the bridge checks each order against the constraints of the targeted AI (pilot, free force, order delay, free scout). The `role` tool is requested first; a bridge default split as fallback if it is not called. `consigne` is removed in a team point (the direct `ia` order replaces it without a second call); it remains for requests and alerts. **Guard, with no delay** (performance condition): an autonomous strike (strategic point, alert) toward a target already struck by another AI of the team, decided in a different request, is refused if that strike is losing (at least 500 mass destroyed by both sides since its departure, `JOIN_EVIDENCE`, and mass killed by the side < mass killed by the opponent), or if it neither engaged in combat nor progressed (push < 30%, `JOIN_PUSH`). Reinforcing a strike that is winning (K/D ≥ 1) or advancing is allowed. Reinforcements of the same team decision always pass: that is how a coordinated attack is organized (one team point designates the same target to several AIs). Never for a player. **Geographic push**: the sim exports `levers.strike_push` (progress in % of the centroid of the AI's ground combat units toward the target since its last `frapper` order, `ForceCentroid`/`StrikePush` in `LLMSim.lua`). Expected cost: ~1 strategic-point call for N AIs instead of N. A lone AI in its team: behavior unchanged. To measure in game: number of `[llm] … (point d'équipe)` calls, `role` calls, duplicate strikes (audit), « sans combat mesuré » / « perd » refusals (`[levier]` log).
- **Air gap → `focus air` conditioned on lethality** (game_28239085: team 2+4 with 2-10 aircraft against 16-30 real ones for the enemy, no `focus air` set): the bridge adds the finding « ÉCART AÉRIEN » (air gap; from 8 min, aircraft seen × `AIR_INTEL_MARGIN` 1.5 ≥ 8 and ≥ 2× ours). If enemy air is lethal (≥ 4 team aircraft lost in 5 min, new sim counter `built.air_lost5`) it advises `focus air`; otherwise it says NOT to set it (the enemy has aircraft but does nothing with them). The sim now accepts `focus air` on proven lethality (≥ 4 losses in 5 min, `AIR_LOST_MIN`) in addition to ≥ 6 aircraft seen near the bases (which underestimated air). Estimated enemy air = seen ÷ seen share of air (`share.air` from the sim, PR #62, floor 0.1); `AIR_INTEL_MARGIN` 1.5 only as a fallback without `share`. To measure in game: `focus air` set when the gap is large.
- **Observer host (experimental)**: lobby option `WAFL_LLM_ObserverHost` (default off). On: an observer slot (focus -1) reads the inbox and sends its batches through SimCallback, with no consent window; the bridge announces it (`ui_hello.observer_host`). The FAF dispatcher and `Callbacks.WAFL_LLM` require no army, but the engine's delivery of an observer's SimCallback is NOT verified: real test required (an `ack` must come back in the log; otherwise the engine ignores the observer).
- **Less systematic reasoning** (measurement below: ~4-5 s per point with reasoning versus ~1 s without): one autonomous strategic point in 3 reasons per AI (`REVIEW_THINK_EVERY`, the first reasons), the others answer without reasoning (label `[llm] … (point stratégique)`); OpenAI/OpenRouter reasoning effort `low` → `minimal`.
- **Latency measurement**: the bridge's `[llm] fini` line adds `, fournisseur <upstream host / served model>` (`provider` and `model` fields of the OpenRouter stream); the audit (`tools/audit.py`, schema 1.1, optional additions) gives per call type (with or without reasoning) the median and max of the first text, the estimated prompt tokens and the billed input tokens, plus the `fournisseur` attribute; new call type `fait` (feats, previously classified « request »).
- **`ordre` tool removed without a free force** (game_28237596: 5 strikes out of 7 refused « aucune force disponible », the 60 s pause only applied after the refusal): the sim exposes `levers.free_force` = finished ground combat units (excluding ACU, engineers) with no enemy seen within 90, like DLAI's `LaunchFist`; the bridge removes the `ordre` tool below 4 units (DLAI requires 4 to defend, 6 to strike/hold) and states it in « Tes leviers » (between 4 and 5: defend only). The fallback after a refusal (60 s) remains. To measure in game: « aucune force disponible » refusals expected at ~0.
- **« Weak economy » and « engineers lost » findings** (game_28237596: mass income at 34% of the enemy AIs' average, 55 engineers lost out of 61, `eco` lever set only at 3 h 22 of game time): the bridge computes in the state sent to the LLM a section « Constats calculés par le pont ». WEAK ECONOMY (ÉCONOMIE FAIBLE): from 8 min of game time, the AI's mass income < 50% of the average of living enemy AIs (only the percentage is given) → `eco` lever advice. ENGINEERS LOST (INGÉNIEURS PERDUS): at least 5 losses in the last 5 minutes, or ≥ 10 losses and ≥ 60% of engineers built → `defendre` advice on the base (and `eco` if the economy is already weak). The sim now counts, per piloted army, engineers built and lost (`built.eng_total`, `eng_lost`, `eng_lost5`). To measure in game: does the AI set `eco` earlier?
- **Offensive guard** (game_28237596, t=6657: RUSH posture with 16 land units against 53 to 117 real ones; PR #34's offensive doctrine too strong): the sim (`OffenseGuard`, `LLMSim.lua`) refuses the `rush` posture and the `frapper` order when the AI's mobile forces (excluding engineers, ACU, SACU) are below half of the estimated enemies. Estimate = mobile enemies seen for less than 30 s × 2.0 (intel error margin: land ~20% seen, so the count is a minimum). Constants `RUSH_MIN_RATIO` (0.5) and `INTEL_MARGIN` (2.0). No enemy seen: no refusal. The refusal is announced to the AI (« forces trop faibles : N unités contre M ennemis vus »). Above the threshold, everything remains allowed: the punitive spirit is kept. Tune the constants after in-game measurement.
- **Partial intel compensated** (audit game_28239085: seen share 27-46% land, 11-50% air; RUSH at t=5443 with 89 land against 134 real of which 36 seen, t=12459 with 274 against 316): the sim measures per AI the share of enemy mobile units (land, air, sea) known to the team (seen within the last 30 s by any team member, AI or human: union of the team's vision, `TeamVisible` ÷ real total, smoothed, ignored under 10 units). `OffenseGuard` estimates enemy forces = seen ÷ seen share per category (floor 0.1; experimentals counted as is) instead of the fixed ×2 margin (`INTEL_MARGIN`, kept as a fallback while the share is not measured). The intel state carries `share`; the bridge adds to the prompt « Renseignement partiel : on ne voit que … » and « Forces ennemies ESTIMÉES (vu ÷ part vue) … Compare tes forces à ces estimations ». To measure in game: adjusted rush refusals, does the AI stop repeating « our forces exceed what we see »?
- **`eclaireur ZONE` lever** (scout; tool, player request and strategic point; refused on alert, on signal, and for a vanilla AI): sends a free scouting unit (SCOUT category, air first, the closest to the zone) to the center of the zone through a simple sim move order (no call to M28/DLAI, which can then take the unit back). Guards: one dispatch per zone every 90 s, one order every 8 s per AI, the unit is not sent again before its estimated arrival, « move » signal placed on the map. The sim counts free scouts (`levers.scouts`): at 0, the bridge removes the tool and states it in « Tes leviers ». Game game_28237069: land intel 18%, « ia fouille côté NE » (search the NE side) had no effect. Instructions: we no longer write « pas d'éclaireur » (no scout). `tools/audit.py` no longer reports the scout as a missing lever. To measure in game: M28 may cancel the order by reassigning the unit.
- `tools/audit.py` / schema `tools/audit-1.1.xsd` (replaces 1.0, optional additions, same namespace): for each order, mass losses of each side in the 3 min after and before (`pertesNous`, `pertesAdversaire`, `…Avant`; one side's losses = mass killed by the other, `kmass` counter); `creux` (gap) element = more than 8 min without an applied order (finding `creux_ordres`); `faible` attribute and finding `frappe_zone_faible` for a strike toward a zone where at most 1 mobile enemy is seen. Tested on game_28237069.
- **Piloting enemy AIs** (request from Wafèlmolt, 07/12):
  - ~~`--ennemis` option~~ **removed** (08/12) in favor of the lobby option `WAFL_LLM_Piloted` (« LLM Commander : IA pilotées »: allies by default, none, team1, team2, all), read by the sim, announced in the state (`piloted`, and `piloted` per army); the bridge complies. The `enemies` action no longer exists. An observer slot still cannot host the bridge (SimCallback feasibility not verified). `tools/audit.py`: « A/B comparison » section (piloted yes/no per AI: mass income 10-25 min, final units, mass destroyed, survival). Old text:. Autonomy only: strategic points, alerts, feats, never a chat order. Previously, only AIs with a human ally were piloted (hybrid teams included, unable to receive chat from their human, since the bridge only reads the host's chat).
  - Isolation between teams: each chat history entry carries its visibility (team chat = author's team); AI sentences enter the history as soon as they are spoken (enemy teams' chat does not reach the host's log). Intel was already limited to the AI's team.
  - New `consigne` tool (Request/Alert/Review): an AI gives an instruction to an AI ally (strike, defend, hold, production, posture). Internal bridge channel: the ally receives it as a player message, with its levers (no gift); no chained instructions; one every 30 s per AI.
  - `WAFL_LLM_Debug` lobby option (« AI Options » section, `lua/AI/LobbyOptions/lobbyoptions.lua`, read by the sim): 100% AI teams are muted by default; in debug they speak in « all » chat and instructions are displayed. Teams with a human: unchanged (team chat). The sim announces the option in the state (`debug`).
  - Cost and saturation: `--parallele N` (default 2) limits simultaneous automatic calls; a 429 suspends automatic calls for the time to wait; the budget (`--budget`, `--max-requests`) remains shared by all AIs. A strategic point no longer waits for no alert to be leaving (several piloted AIs).
- **Request routing between allied AIs** (07/12 feedback: the first allied AI received everything): `ai_for` picks the AI whose nickname is quoted in the message; otherwise alternates between the player's living allied AIs (per-player counter). Signals (pings) follow the same rule. The « closest AI » criterion is not retained: the sent state carries no army position, only the start zone.
- Removal of the « prototype » mention: mod name `[WAFL] LLM Commander`, description, `mod_info.lua` comment, `bridge/Cargo.toml` and README. uid and version unchanged.

## [0.1.0-preview] — 07/12/2026 — first pre-release (formerly v14)
The mod moves from vN numbering to semantic versioning: `version = 0.1` in `mod_info.lua`, uid `…7f2e9d3cv0-1-0`, `VERSION` file = `0.1.0-preview`, label `v0.1.0-preview`, Release as a pre-release (decision by Wafèlmolt, 07/12). Contains everything below and the v14 history further down.

- **Pilot type detection for each AI** (audits 28235007 and 28235146: levers refused in a loop, and a false « normal caution » answer to « replie l'acu » (pull the ACU back) while the `acu` lever was refused): at startup the sim detects `m28` (`brain.M28AI`), `dlai` (`DLAIBrain.WAFL_SetPhase` and `DLAIAttack.PingOrder` present, without M28) or `vanilla`, and sends it in the levers state (`ai_kind`, traced in the log). The bridge only gives the LLM the usable tools: `dlai` loses `production`, `acu`, `eco`; `vanilla` keeps only `recherche`, `don`, `dire`. The prompt no longer mentions « DLAI pilot » for a vanilla AI: an instruction says it can do nothing else and must say so frankly. State from an older mod without `ai_kind`: treated as `m28`.
- **Strike the enemy groups seen** (game_28234580: 0 `frapper`, 9 `defend` refused out of 14): the `ordre` tool accepts `frapper` with a blob number (`frapper blob N`, `frapper bN`) or a zone, at the strategic point and in automatic alert (no longer only on a player's request). A strike decided on its own requires mobile enemies seen: tracked blob (position of the last snapshot, of the team) or zone with a centroid; otherwise explicit refusal. `defendre`/`tenir` remain refused at the strategic point, `tenir` in alert. Instructions: combat earns research points, do not stay passive against a group seen if the force is not clearly inferior; the alert prefers striking a group seen and reserves `defendre` for zones with no visible enemy.
- `tools/audit.py` fix: crash `'list' object has no attribute 'get'` when Lua encodes an empty `near` entry as a list `[null, …]` (game 28234580). Non-dict entries are ignored.
- **`recherche` lever** (tool, Request/Review/Signal): queues ONE level of a Research Mode hit-point research for the AI (`pv_acu`, `pv_terre`, `pv_air`, `pv_marine`, `pv_base` = `acu_hp`, `land_hp`, `air_hp`, `navy_hp`, `base_hp`), via `OnBuy` of RM's `modules/sim/control.lua` (keeps all RM rules: research disabled in the lobby, tiers, queue cap). One request every 90 s per AI, reserved for AIs. Request from Wafèlmolt (07/12): the ACU is powerful but fragile early in the game, research HP strengthen it. RP are paid as they come (same pool as the tiers): to measure in game.

- **Coordination of allied AIs** (game game_28234580): each AI sees the current posture and production of the other piloted allied AIs; 10 min hysteresis: an AI does not change posture within 10 min of the previous one (refused by the bridge, announced in « Tes leviers »). The `eco` lever counts too: it forces the TECH posture on the game side (observed game_28234777, 12 changes of which 5 by eco outside hysteresis).
- **Role split between allied AIs**: new `role` tool (attack | support). The first AI to speak splits, the other takes the opposite (10 min lock, 20 min validity); the state sent to the LLM contains the section « RÔLES DES IA ALLIÉES »; the strategic point pushes the attacker to regular strikes (combat earns research points). Game 28234777 (build 48ceb99): 0 `role` calls over 20 strategic points, postures always twin; the bridge therefore splits by default at the first point (attack = more combat units) and refuses a rush to the support / a turtle to the attacker. Measurement game 28234580: RP gains ≥ 48 k on the enemy side (3 AIs) against ≥ 10 k on the allied side (2 AIs + player), mass destroyed 209 k against 88 k.
- `supply_energy` event (SupplyNetwork DLAI Compat): added to the concerned AI's history when energy is lacking for its supply network.
Roadmap validated on 03/12/2026 (from 0.1.0-preview):
- **Vector search** for the knowledge base, if full text is not enough in game
  (model proposed by Wafèlmolt: lightonai/modernbert-embed-large, French support and weights to verify).
- **DuckDB** to store game states (trends, audit), later.
- **v1.0 stable**: label and Release after a successful real game.
- Pending: speech synthesis (paid services to evaluate), fallback (repli) lever.

## [v14, history merged into 0.1.0-preview] — 02-03/12/2026 — Key points, threat watch, feats, knowledge base, data collection
Successive v14-SNAPSHOT archives, same mod version as long as it is not validated in a game.
### Fixed and added (feedback game_28232936, 07/12: « allied AI weak and passive »)
Diagnosis: `FinDePartie/28232936/DIAGNOSTIC.md` (piloted AI's economy crushed by DLAI, turtle chosen by DLAI then renewed, ACU never more than 107 from its base, phantom blobs).
- **`eco` lever** (tool, Request/Review/Signal): economy priority for N min (≤ 10): DLAI TECH phase + « tech » production orientation and `WAFL_EcoUntil` flag read by the Coop Patch (no fist on ally signal during that time). Groups existing settings: effect to measure in game (mass income compared in the audit).
- **`acu` lever** (advance / normal, N min): the ACU is the mobile relay of the military units (early as well as late game) and remains the most powerful combat unit with DarkLegacy and LegacyACU; advancing it within range of its groups does not depend on the calm zone (review by Wafèlmolt). `WAFL_ACUPushUntil` flag read by the Coop Patch (M28ACU: flee on threat ≥ 3× the ally instead of 1×, upgrade threshold at 1, flee on low HP unchanged). Fixes the ACU immobile for 9 min at 100% HP. **Graded** engagement (review by Wafèlmolt: no binary indicator): a continuous risk 0..1 (danger on the ACU, approaching blob or ACU, HP, fragility before 15 min: low starting HP, explosion of an enemy ACU) sets the Coop Patch's flee margin (`WAFL_ACUPushRatio`) from 3.0 × the allied threat with no risk to 1.0 (normal caution) at maximum risk, without refusal. The Coop Patch also puts HP/shield/regeneration upgrades feasible before 20 min first.
- **State exposed to the LLM**: current DLAI phase (`dlai_phase`) and since when, imposed by it or chosen by DLAI's diagnosis; `acu_push_s`, `eco_s`. A turtle can renew itself if its reason persists (instruction from Wafèlmolt): it is not forbidden.
- **Phantom blobs**: only units seen less than 10 s ago count (30 s before: a group a player had just destroyed stayed flagged); grouping by point-to-point density (DBSCAN type: neighbors within 30, at least 4 neighbors) instead of chained cells: a column splits when its density drops and rejoins when it rises. Dynamic numeric threshold `BlobMinUnits` (review by Wafèlmolt): 20 baseline, grows with the mass income of the richest side and with the enemy / ally ratio of production capacity (mass income and factories, each counted 1 + 0.5 per adjacent mass storage, since DarkLegacy boosts these factories; bounded 12 to 80). Median measured on the game: 78 units per blob.
- **Defend/hold order refused without an enemy**: at least 1 mobile enemy seen within 100 of the target, otherwise the DLAI pilot defends alone (2 guards of 40 s given to an empty zone in game_28232936).
- **Conditioned air production**: refused unless at least 6 enemy aircraft are seen within 150 of a team base (8 aircraft built in 15 min of « focus air » against barely lethal air). The strategic-point prompt refers to `eco` when mass is at 0%.
- **Audit**: player pauses no longer count as slow play (false « 0.36x »: 6.5 min of pause); new findings `economie_faible` (mass income < 50% of the enemy AIs', 10-25 min), `ingenieurs_perdus` (≥ 60% lost) and `tech_bloquee` (0 T2/T3 against enemies with ≥ 10), read from the end-of-game JsonStats.
- Conditional mex gifts and refusal of ally signals at ratio < 1:4: Coop Patch (other thread), not included here. Logistics Center unchanged (also serves as a relay, decision by Wafèlmolt).

### Added (issue #37, 07/12)
- **Blob approach vectors**: the danger of a unit of a tracked blob (≥ 2 snapshots, ≥ 1.5 u/s) comes from the blob's vector: heading toward the point, minimum passing distance (CPA ≤ range + blob radius + 20) and arrival time ≤ 60 s. A blob that skirts, moves away or masses is a **risk**, no longer a danger. Isolated units and untracked blobs: per-unit test unchanged.
- **Simultaneous projections with probabilities**: each marching blob receives `proj` = up to 3 team objectives (ACU, Center, SML, SACU, exp., bases, outposts; objectives within < 60 merged) with probability (Gaussian on the passing distance, uncertainty = radius + 12% of the distance, ×1.5 if tracked < 3 snapshots, attenuated by arrival time), arrival, passing distance, and `proj_other` (« elsewhere »). The prompt gives them to the LLM as an estimate, never as certainty. Objectives of players who refused collection removed (`redact_state`).
- PR #34 review comments: already handled by PR #36 (40 s texts).

### Fixed (feedback game_28215468, 06/12)
- **Shortened order guard**: defend/hold keeps the attack group 40 s in place once arrived (instead of 150 s), via an optional 4th argument of `PingOrder` supplied by the Coop Patch (DarkLegacyAI Coop Patch v10-SNAPSHOT.20261206). Without this patch DLAI keeps 150 s. Human players' pings unchanged (150 s). A 2nd order during a guard replaces the previous one.
- **Allied AI too cautious**: each defend/hold order parked DLAI's attack group for 150 s (63 orders, 0 strikes over the game, turtle posture 4× against rush 1×). Offensive doctrine in the prompt (counter-attack after a successful defense, strike exposed targets, turtle only against clear superiority), alert = defend only if an ACU or a Center is in high/critical danger, and the « group already on guard for N more s » state is exposed to the LLM.
- **Danger ≠ risk**: an enemy is only a danger if it is seen now AND closing in (≥ 3 units of distance gained between two snapshots), or already within firing range. Enemies that could merely arrive within 60 s (unseen, immobile, moving away) are a **risk**, listed separately and not to be presented as an imminent attack.
- **Free reasoning** (~400 output tokens per call): the LLM answers only through tool calls.
- **« Aucune force disponible » order**: the `ordre` tool is removed for 60 s after this refusal.
- **Repeated advice**: an automatic sentence close (≥ 60% shared words) to a sentence spoken in the last 3 minutes is cut.

### Added
- **Enemy blobs**: the sim spots large gatherings of enemy mobile units (≥ 20 units or ≥ 15,000 mass, linked 40-wide cells), tracks them from one snapshot to the next (centroid, speed, zone targeted within 30 s) and one AI per team marks them on the map (4 heaviest, silent red marker following the centroid whenever it moves by 40). The prompt lists them (« EN MARCHE vers zone S » (marching toward zone S) or « immobile, se masse » (immobile, massing)).
- **Key points** passed to the LLM: ACU (and destroyed ACUs), SACU, experimentals, anti-missile defenses,
  nuclear missile launchers, Logistics Center, threatened relays, bases and forward outposts of the team, with
  **exact position**, zone, health, supply and **danger index** (known enemies within firing
  range, by type, in mass; those that could be within 60 s, with their delay). Ranges and
  speeds read from the blueprints.
- **Known enemy targets**, kept under the fog: bases (factories), missile launchers, anti-missile
  defenses, strategic artillery, experimentals and ACUs seen recently.
- **Player urgency**: « ia !! … », « … !! », « urgent » or « urgence » bypasses the delay between
  two questions; the AI answers in one sentence and acts immediately.
- **Threat watch** (computed by the bridge, no LLM): a key point that goes into danger (ACU from
  « medium », the others from « HIGH », enemy approach included) triggers an Alert signal, a marker
  on its exact position and an alert from the allied AI.
- **Arbitration**: the AI's combat groups by zone (mass, average supply, dry units) and,
  when several key points are threatened, a stake / threat / nearest group table, ACU first
  then Logistics Center. A dry group (Supply Network: cadence 0.10, speed 0.05) can neither
  join nor fall back: the LLM chooses where to intervene and what it leaves.
- **Feats**: the AI reacts in one sentence, with no lever, to the team's and its own achievements:
  30 s spike of enemy mass destroyed (at least 2,000 and three times the army's habit, sustained
  over two consecutive states), or an enemy strategic target seen destroyed (ACU, experimental, missile launcher,
  anti-missile defense, strategic artillery). Anti-spam: one reaction per spike, then 3 min of silence
  for the AI that reacted (30 s after an enemy ACU). `--no-feats` turns them off.
- **Knowledge base** (SQLite FTS5 in the bridge, accent-free full text, bm25 ranking):
  glossary of FAF and our mods' abbreviations, rules of the WAFL mods and the pack, unit sheets drawn
  from the blueprints loaded in the game (game + mods: name, faction, roles, cost, HP, range, speed).
  Nothing in the starting context: for each player message, the bridge adds at most 2 entries
  from the glossary or the rules and 3 unit sheets, only if a term of the message hits their title or
  keywords. DuckDB ruled out for this need (fts extension downloaded on first use, 64 MB bridge,
  11 min compilation).
- **Extractors released**: when the Coop Patch releases an extractor or a hydrocarbon plant to
  balance the team, the AI announces it to the player (zone, position, reservation duration), places a marker
  on the spot and a Move signal. Interface: `WAFL_LLM_Event('mex_release', {...})` on the sim side.
- **Data collection**: at the start of the game, each player accepts or refuses in a window that
  their data goes to the generative AI (LLM) for which the host is responsible. « Remember my choice » checkbox
  kept in the game preferences, asked again if the text changes. A player's refusal: their
  messages and signals are ignored and their army is removed from the sent state. Host refusal: the bridge
  stays inactive. Nobody is excluded from the game.
- **`--jeu GAME [ARGS…]`**: the bridge launches the game itself and stops when the game closes. A single
  line in the FAF client, no bash: it is the Windows launcher (also works on Linux).
  Log in `%LOCALAPPDATA%\wafl-llm\bridge.log` (Windows) or `~/.local/state/wafl-llm/`.
- Audit: style check (comments on its own rules, 3rd person, answers in English).
### Changed
- Chat (game 28212625): in tools mode, the AI only speaks through the `dire` tool; its free text is its reasoning, logged but never spoken (fallback: an answer to a player written without `dire` is spoken anyway). Lever refusals no longer go to the chat, only to the log.
- Combat orders: reserve of 3 consecutive orders (multiple orders, correcting a mistake), one order returned every 20 s, instead of one order every 30 s. The `ordre` tool is removed from the prompt while no order is available.
- Released extractors: the same location is announced only once in 15 min, and at most one announcement every 90 s per player (the others are counted in the next one). New `mex_gift` event from the Coop Patch (extractor converted, already built, to the player, with tier and storages): announced and marked for 30 s, without reservation.
- Lighter context (game 28212625, replayed out of game: end-of-game prompt ≈8,400 → ≈4,500 estimated tokens): similar key points (same type, player and zone) grouped on one line, 14 groups at most; enemy targets grouped, 10 at most; arbitration limited to the 5 highest-priority points (it listed 40). An alert or a signal only receives ACUs, Centers, SACUs and experimentals; a feat receives neither enemy zones nor arbitration.
- Grouped alerts: at most one LLM call per minute and per AI; alerts in between keep their signal and marker and are taken up in the next call (forgotten after 2 min).
- Tokens: each call logs the size of each prompt block (`[jetons] prompt ≈… : état, chat, base, consignes, outils, système`) and the billed input and output tokens.
- Instructions: a player's order or agreement is executed without asking again; confirmation only against an
  AI's advice; first person, without commenting on its rules; always in French; possessives
  (« tes RP » = the AI's); useful information in the first sentence (the rest may be cut).
- **Speech synthesis put on hold**: local voices judged insufficient (Piper, Kyutai, Chatterbox,
  Kokoro). The archive's bridge is compiled without it: `--tts`, `--tts-test` and `--mode ecoute` are
  refused, the M28 character's tone is no longer given to the LLM. Code kept: `cargo build --features tts`.
- CI: GitHub caches (apt, pip, Rust), a single CI per PR, maximum timeouts.
### Fixed
- Blobs: looping Lua error « attempt to perform arithmetic on field `vx` (a nil value) » (game of 03/12); blob speed computed without `^` and at 0 until it has been tracked over two snapshots.
- Knowledge base (game 28212625): Dark Legacy's Russian texts (692 names and descriptions) are translated with the XLIFF files of the WAFL_DarkSideI18n mod (single source of translations), embedded in the bridge (`bridge/kb/i18n/`, updated by `tools/sync_i18n.sh`, or by CI if the `I18N_TOKEN` secret exists); a more recent `xliff/fr.xlf` in the installed mod folder replaces them; the mod does not need to be in the modset (145 entries, 100% of the game's texts covered); without this mod, a text still in Cyrillic is discarded (title = Latin name, otherwise the id); no more title duplicates (variants of the same unit); at most 2 unit sheets per message instead of 3.
- Game logs on Windows: the bridge looked in `~/.faforever/logs` (Linux path); it now looks in
  `%APPDATA%\Forged Alliance Forever\logs`, otherwise `C:\ProgramData\FAForever\logs`.
### Tests
- e2e: game launched by `--jeu`; released extractor; host agreement then refusal; threat watch,
  arbitration table, player urgency, feat (enemy experimental destroyed), knowledge base excerpts.

## [v13] — 02/12/2026 — Speech synthesis
### Added
- **`--tts`**: messages from allied AIs are read aloud, offline, by Piper (separate program,
  installed by `bin/install-voix.sh` with 4 French voices).
- **A fixed voice per M28 character** (14 characters, genders verified): the mod passes the bridge the
  character drawn by M28 (`M28ChatPers`). QAI: near-human voice with a flat tone, no robotic effect.
  Seraphim: French translation only, deep and slow, light reverb, no background voice.
  Other AI: voice derived from its name, stable. Per-AI override in `~/.config/wafl-llm/voix.toml`.
- **Character tone given to the LLM**, so the text fits the voice.
- **`--mode ecoute`**: for a player who is not the host. No LLM or key, nothing is sent to the game.
- **`--tts-test CHARACTER [TEXT]`**: try a voice without a game.
### Tests
- e2e with fake Piper and fake player: QAI voice chosen, game lines not read, tone in the prompt.

## [v12] — 02/12/2026 — Levers as tool calls, dynamic reasoning
### Added
- **Tool calls** (function calling, OpenAI and Anthropic API): `ordre`, `don`, `production` and
  `posture`, with JSON schema. Only the tools allowed in the context are offered (alert: defend
  or hold; strategic point and signal: production and posture). Each call is converted into a tag
  and checked like it; an unknown tool or incomplete arguments are refused and noted.
- **Dynamic reasoning**: enabled, low effort, for strategic points (2000-token cap),
  disabled for dialogue, alerts and signals, which must stay fast. No option to set.
- `--leviers balises`: old mode, for a model without tools.
### Changed
- `--max-tokens` goes from 300 to 600 by default.
### Tests
- Fake LLM: streamed tool calls (OpenAI and Anthropic formats); e2e in both lever modes.

## [Tools] — 02/12/2026 — Game quality audit
- `tools/audit.py`: cross-references the game log and the bridge journal, with no LLM call. Consistency (gifts
  announced but not sent, nonexistent levers, missing figures, unanswered requests), tactics
  (orders, threats and reaction), strategy (forces at each decision), share of enemy forces seen,
  cost, game speed and heap. XML output by default, schema `tools/audit-1.0.xsd`; `--format text`.
- Replayed on the 5 test games: it finds the gift promises and the invented scouts, and
  the three memory crashes (heap ≥ 1.47 GB).

## [v11] — 02/12/2026 — Gift consistency, player signals
Following the analysis of game game_28209120.
### Added
- **Player signals**: an Attack, Alert or Move signal placed by a human is relayed
  to the bridge (hook on `SimPing.SpawnPing`). The allied AI comments on it in one sentence (what it knows about the
  zone, nearby base) and can only adjust its production or posture: DarkLegacyAI already executes
  the signal, no order is given twice. One comment per player every 30 s.
- **Gift explained**: the game message gives the real amount and what limited it
  (« 175 mass sent to X out of 300 requested: I keep half of my stockpile »).
- **Marker trace**: each marker placed by the mod writes a silent `lever` line in the
  log, so they are no longer confused with M28's.
### Fixed
- A sentence announcing a gift is only spoken if a gift leaves in the same answer; otherwise the bridge
  removes it. The strategic point, alerts and signals can no longer promise a gift.
- Amounts quoted by the model in a gift announcement are erased (the game displays the true one).
- The model no longer offers to do an action itself without a lever (scout, fallback, construction).
### Tests
- End-to-end test: human signal, gift promise without tag.

## [v10] — 02/12/2026 — Recent production, research gift
### Added
- The AI's production over the last 2 minutes (finished units by type).
- `[[donner recherche N PSEUDO]]`: gift of research points (Research Mode, `control.lua` hook).
- Research point stockpile displayed for our side; gift cap passed to the model.
### Fixed (game game_28206918)
- Automatic lines from the DLAI pilot (« [Fletcher] … ») marked as the AI's own, which no longer
  disowns them.
- Real gift amount announced in the chat.
- « production normale » ignored when no orientation is active.
- Enemy economy displayed « unknown »: every estimate was 15 to 100 times too low.
- At most one marker per zone and per minute.
- Empty messages ignored; inbox batches deleted once applied.

## [v9] — 01/12/2026 — Enemy economy recalibrated
- The estimate from unit blueprints ignored Infinite Mass Extractors, research and
  upgrades: it is recalibrated on the real/theoretical ratio of our own buildings.
- Per-side totals displayed « against ≥ N », with no misleading force ratio.

## [v8] — 01/12/2026 — Alignment with reality
- Gift to a named player (« donner masse 500 AzKite »), no longer only to the requester.
- Chat history with game time and the author's side (ENEMY flagged); figures in
  AI messages masked (stale).
- Delay between two gifts passed to the model.
- « Name: » removed at the start of sentences; engine lines labeled « (jeu) »; « ai » prefix accepted.
- Rules: current figures only; a drop in enemies seen is not a loss.

## [v7] — 01/12/2026 — [WAFL] LLM Commander
- Mod renamed `WAFL_LLMCommander` (same uid prefix).
- Replays and observers: the bridge only acts in a live game.
- `launcher/wafl-llm-run.sh` launcher: starts the bridge with the game and stops it on exit
  (configuration in `~/.config/wafl-llm/env`).
- GitHub Actions CI: tests, Linux and Windows binaries, end-to-end test, SNAPSHOT archive as an
  artifact (a single zip), Release on tag.

## [v6] — 01/12/2026 — Signals and markers on the map
- Game signal (Alert, Move, Attack) for each order; text marker on each quoted zone;
  signal and « Threat » marker on an alert; marker for a production or posture change.
- At most two sentences per answer; strategic point silent unless something changes.
- Zones computed on units seen less than 30 s ago: end of flicker.

## [v5] — 01/12/2026 — AI levers
- Orders to the DarkLegacyAI attack group (`[[defendre|tenir|frapper ZONE]]`), resource gifts,
  production orientation (M28 personality flags), posture (`WAFL_SetPhase` hook).
- Permissions according to context: player request, automatic alert, strategic point (3 min).

## [v4] — 01/12/2026 — The enemy is only known by observation
- Enemy units counted on discovery, forgotten after 3 min; minimum economy from the
  buildings spotted. The model no longer receives the enemy's real figures.

## [v3] — 01/12/2026 — Enemies spotted by zone
- Summary every 5 s; enemies seen by 3×3 zone (vision, radar, sonar, omni) with trend; threats
  near bases; economic alerts; sentences sent as they come.

## [v2] — 01/12/2026 — Inbox reading
- The inbox is read via `DiskFindFiles` (`DiskGetFileInfo` does not see a file created during a game).
  First real test successful (Haiku via OpenRouter, ~0.9 s to first text).

## [v1] — 01/12/2026 — Prototype
- Mod: chat and state log, `inbox/bNNNNNN.lua` batches applied by SimCallback (synchronous,
  replayed in replays), a single master bridge.
- Rust bridge (Linux and Windows): log following, acknowledgements, continuous streamed answers;
  OpenAI-compatible or Anthropic API; cost safeguards (budget, max requests, per-player delay,
  daily quota); new attempts on 429.
- Tools: model comparison bench (`tools/bench_llm.py`), fake game and fake LLM for tests.
