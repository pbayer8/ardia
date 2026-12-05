import base64
import json
import sys
from pathlib import Path

source = Path(__file__).resolve().parent
root = source.parents[1]
destination = Path(sys.argv[1]) if len(sys.argv) > 1 else root / "target/time-machine-lab/index.html"


def image_uri(path, mime):
    return f"data:{mime};base64," + base64.b64encode(path.read_bytes()).decode("ascii")


textures = {path.stem: image_uri(path, "image/webp") for path in sorted((source / "scenes").glob("*.webp"))}
page = (source / "index.html").read_text()
page = page.replace('src="scenes/docked-sidebar-live.webp"', f'src="{textures["docked-sidebar-live"]}"')
css = (source / "lab.css").read_text().replace("scenes/mark.webp", textures["mark"])
page = page.replace('<link rel="stylesheet" href="lab.css">', f"<style>{css}</style>")
for file in ("scenes.js", "renderer.js", "player.js"):
    script = (source / file).read_text()
    if file == "scenes.js":
        script = "window.timeMachineTextures=" + json.dumps(textures, separators=(",", ":")) + ";\n" + script
    page = page.replace(f'<script src="{file}"></script>', f"<script>{script}</script>")
destination.parent.mkdir(parents=True, exist_ok=True)
destination.write_text(page)
print(destination.resolve())
