from PIL import Image
from pathlib import Path
pages = [Image.open(f"brand/board/pages/page-{i:02d}.png").convert("RGB") for i in range(1, 7)]
tw, th, gap, pad = 620, 388, 20, 28
W = pad * 2 + tw * 2 + gap
H = pad * 2 + th * 3 + gap * 2
out = Image.new("RGB", (W, H), "#E9E8E3")
for i, im in enumerate(pages):
    r, c = divmod(i, 2)
    im = im.resize((tw, th), Image.LANCZOS)
    out.paste(im, (pad + c * (tw + gap), pad + r * (th + gap)))
out.save("brand/board/overview.png")
print(out.size)
