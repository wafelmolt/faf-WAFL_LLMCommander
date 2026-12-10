# Per-slot LLM selector, model pool, provider icons (exploration, issue #88)

Status: design only. No behaviour change in this PR. Stacked on PR #86.

## Findings

### 1. Model list reaches the lobby without typing (feasible)
- The bridge is started by the side launcher (`--jeu`) *before* the game, so it runs before the lobby opens.
- The UI already reads bridge files from the mod folder with `DiskFindFiles` + `doscript` (`Bridge.lua`, inbox). The lobby can do the same.
- Plan: at startup the bridge writes `mod/WAFL_LLMCommander/inbox/models.lua`:
  `Models = { { id = 'a', label = 'Haiku 5.5', icon = 'anthropic' }, ... }`.
  The lobby reads it once on `CreateSlotsUI`. No file, or no bridge on the host PC: list is empty and the column falls back to the PR #86 on/off toggle.
- Caveat: the list is read on the host PC only; only the host clicks. The chosen value is a short id string stored in the player option and broadcast to everybody. The PC running the bridge maps id → provider.
- Caveat: `DiskGetFileInfo` does not see files created after launch (noted in `Bridge.lua`); `DiskFindFiles` does. Use the latter.

### 2. Pool in the bridge (feasible, moderate)
- Today: one `llm::Provider` in `Config.llm` (`--model`).
- Plan: repeatable `--model ID` (or `--pool FILE`, TOML next to `voix.toml`) → `Vec<(id, Provider)>`; each army's `ask_llm` picks the provider from the army's `WAFL_LLM` id (sent in `sim_hello` / army info), default = first entry.
- Config sources (decided): both a `models.toml` (`~/.config/wafl-llm/`, next to `voix.toml`) and repeated `--model`; `--model` overrides the TOML.
- Credentials (decided): each entry has its own `base_url` and `key_env` (name of the environment variable holding that model's key, read at startup); unset values fall back to the global `--base-url` / provider default key variable. Keys never go in the TOML.
- Rate limits: one request queue per provider, to be checked (free tiers answer 429 ~1 in 4).

### 3. Rolling selector (feasible, small)
- Replace the boolean `WAFL_LLM` by a string: `''`/absent = none, else a model id. Keep `true` accepted as "first model" for compatibility with PR #86 saves.
- Click cycles none → model 1 → … → model N → none (left click next, right click previous).
- Sim side (`TalksToHumans`, mode `slots`): piloted iff the value is a non-empty string or `true`; forward the id in the army info for the bridge.

### 4. Provider icons
- No API returns a provider logo (OpenAI-compatible `/models` has none), and the game cannot download images: icons must be bundled.
- Source proposed: Lobe Icons (https://lobehub.com/icons). Code is MIT, but the logos are trademarks of their owners: needs a per-logo review before bundling. **Not verified here** (the repository is outside this session's GitHub scope).
- Plan: ~8 providers (Anthropic, OpenAI, Google, Meta, Mistral, DeepSeek, Qwen, generic) rasterised to 16x16 `.dds` (DXT5) under `mod/WAFL_LLMCommander/textures/llm/`; lobby shows a `Bitmap` next to the text. Unknown provider → generic icon. FA lobby already loads mod `.dds` by path (ModsManager icons).

## Open questions
1. Icons: bundle only providers whose licence is checked, with a generic fallback?

## Suggested order
A. Selector + string option + bridge pool (items 2-3), icon-less. B. Icons. Each its own PR.
