#!/usr/bin/env python3
"""Génère les icônes de fournisseur du sélecteur de lobby, 16x16 DDS non compressé, dans
mod/WAFL_LLMCommander/textures/llm/. Ordre de source : Lobe Icons (si l'usage est certain), sinon Remix Icon
(SVG blanc sur fond sombre), sinon monogramme maison. Statut de chaque icône : docs/icon-licenses.md.
Usage : pip install pillow cairosvg ; tools/gen_icons.py"""
import io
import pathlib
import cairosvg
from PIL import Image, ImageDraw, ImageFont

OUT = pathlib.Path(__file__).resolve().parent.parent / "mod/WAFL_LLMCommander/textures/llm"
SRC = pathlib.Path(__file__).resolve().parent / "icons-src"
# nom -> SVG de Remix Icon (recoloré en blanc, modification permise par sa licence §2.2) ou de Lobe Icons (tel quel)
SVG = {
    "anthropic": ("remix-anthropic.svg", True),
    "claude": ("remix-claude.svg", True),
    "gemini": ("remix-gemini.svg", True),
    "grok": ("remix-grok-ai.svg", True),
    "openai": ("remix-openai.svg", True),
    "google": ("remix-google.svg", True),
    "meta": ("remix-meta.svg", True),
    "deepseek": ("remix-deepseek.svg", True),
    "qwen": ("remix-qwen-ai.svg", True),
    "openrouter": ("lobe-openrouter-color.svg", False),   # règle OpenRouter : ni étirer, ni recolorer
}
# nom : (lettre, couleur de fond) : monogrammes, quand aucune source SVG n'est autorisée
ICONS = {
    "mistral": ("Mi", (250, 82, 15)),
    "ollama": ("Ol", (90, 90, 90)),
    "generic": ("?", (110, 110, 110)),
}
S = 16
font = ImageFont.load_default(size=11)
OUT.mkdir(parents=True, exist_ok=True)
for name, (svg, white) in SVG.items():
    text = (SRC / svg).read_text()
    if white:
        text = text.replace("currentColor", "#ffffff")
    png = cairosvg.svg2png(bytestring=text.encode(), output_width=S - 2, output_height=S - 2)
    im = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    im.alpha_composite(Image.open(io.BytesIO(png)).convert("RGBA"), (1, 1))
    im.save(OUT / f"{name}.dds")
for name, (txt, bg) in ICONS.items():
    im = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    d.rounded_rectangle((0, 0, S - 1, S - 1), radius=3, fill=bg + (255,))
    d.text((S / 2, S / 2), txt, font=font, fill=(255, 255, 255, 255), anchor="mm")
    im.save(OUT / f"{name}.dds")
print(f"{len(SVG) + len(ICONS)} icônes dans {OUT}")
