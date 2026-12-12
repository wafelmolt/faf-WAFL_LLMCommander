# Provider icons: licence and usage status

State file for the icons shown next to the per-slot LLM selector (`mod/WAFL_LLMCommander/textures/llm/*.dds`).
Source order, decided by the maintainer: **Lobe Icons** (only if the usage rule is identified below) → **Remix Icon** → **own monogram**.
Regenerate with `tools/gen_icons.py` (sources in `tools/icons-src/`). Checked 2026-12-10. This is a record of what was read, not legal advice.

## Sources

| Source | Licence | What it covers |
|---|---|---|
| [Lobe Icons](https://github.com/lobehub/lobe-icons) | MIT (code, `LICENSE`) | The package. No statement about the logos themselves in the repository. |
| [Remix Icon](https://github.com/Remix-Design/remixicon) | Remix Icon License v1.0 | §2.2 modification allowed (we recolour to white); §4.1 brand icons only to represent that brand; §4.2 not as our own logo, no implied endorsement; §4.3 no trademark rights granted; §9 bundling in MIT projects allowed; attribution optional. |
| Own monogram | Ours (MIT) | Letter on a coloured square, no brand asset. |

## Per icon

| Icon file | Used for | Source | Status / rule |
|---|---|---|---|
| `openrouter.dds` | OpenRouter | Lobe `openrouter-color.svg` (colour #C8FF00), unmodified | Rule identified on https://openrouter.ai/brand : do not stretch, recolour or rework the logos; the "Volt" colour is for dark backgrounds. Used as is, only scaled to 16 px. The Lobe file was not compared byte for byte with the official download: replace it with the official glyph if in doubt. |
| `anthropic.dds` | Anthropic / Claude | Remix `anthropic-fill` | Anthropic requires written permission for its names and logos beyond plain-text statements (https://code.claude.com/docs/en/legal-and-compliance). Remix licence does not grant trademark rights. **Not permission-cleared**: kept on Thibaud's ordering, drop to monogram if Anthropic objects. |
| `claude.dds` | Claude models | Remix `claude-fill` | Same Anthropic rule as `anthropic.dds` (written permission required). Not permission-cleared. |
| `gemini.dds` | Gemini | Remix `gemini-fill` | Brand rule not read. Remix §4.1 only. Not permission-cleared. |
| `grok.dds` | Grok (xAI) | Remix `grok-ai-fill` | Brand rule not read. Remix §4.1 only. Not permission-cleared. |
| `openai.dds` | OpenAI | Remix `openai-fill` | Brand rule not read. Remix §4.1 only. Not permission-cleared. |
| `google.dds` | Google, Gemma, Gemini | Remix `google-fill` | Brand rule not read. Remix §4.1 only. Not permission-cleared. |
| `meta.dds` | Meta, Llama | Remix `meta-fill` | Brand rule not read. Remix §4.1 only. Not permission-cleared. |
| `deepseek.dds` | DeepSeek | Remix `deepseek-fill` | Brand rule not read. Remix §4.1 only. Not permission-cleared. |
| `qwen.dds` | Qwen | Remix `qwen-ai-fill` | Brand rule not read. Remix §4.1 only. Not permission-cleared. |
| `mistral.dds` | Mistral | Monogram | No Remix icon; Lobe usage rule not identified. |
| `ollama.dds` | Ollama, local servers | Monogram | No Remix icon; Lobe usage rule not identified. |
| `generic.dds` | Unknown provider | Monogram | |

## Promoting an icon to Lobe

Add its brand rule (URL, quote, date) to the table above, copy the SVG to `tools/icons-src/lobe-<name>.svg`, point `SVG` in `tools/gen_icons.py` at it, rerun the script.

## Notice

Brand names and logos belong to their owners. They identify the model provider in the lobby selector only; this project is not affiliated with or endorsed by any of them.
