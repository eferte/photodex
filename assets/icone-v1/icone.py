"""Dessine l'icône de Photodex : assets/photodex.ico et assets/photodex.png.
Lancer depuis la racine du dépôt : python scripts/icone.py"""
from PIL import Image, ImageDraw, ImageFilter

SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]
TOP, BOTTOM = (38, 204, 184), (44, 92, 226)
SKY_TOP, SKY_BOTTOM = (255, 122, 89), (255, 214, 120)
SUN = (255, 248, 214)
FAR, NEAR = (62, 104, 190), (30, 52, 120)


def gradient(side, top, bottom, diagonal=False):
    ramp = Image.linear_gradient("L").resize((side, side))
    if diagonal:
        ramp = ramp.rotate(-35, resample=Image.BICUBIC, expand=False, fillcolor=None)
        ramp = Image.linear_gradient("L").resize((side * 2, side * 2)).rotate(-35, resample=Image.BICUBIC).crop(
            (side // 2, side // 2, side // 2 + side, side // 2 + side)
        )
    return Image.composite(Image.new("RGB", (side, side), bottom), Image.new("RGB", (side, side), top), ramp)


def rounded(side, box, radius):
    mask = Image.new("L", (side, side), 0)
    ImageDraw.Draw(mask).rounded_rectangle([round(v * side) for v in box], round(radius * side), fill=255)
    return mask


def landscape(side, box):
    """Coucher de soleil et deux montagnes, dans `box`."""
    x0, y0, x1, y1 = box
    w, h = x1 - x0, y1 - y0
    picture = gradient(side, SKY_TOP, SKY_BOTTOM).resize((side, round(h * side)))
    scene = Image.new("RGB", (side, side), SKY_BOTTOM)
    scene.paste(picture, (0, round(y0 * side)))
    draw = ImageDraw.Draw(scene)
    at = lambda x, y: ((x0 + x * w) * side, (y0 + y * h) * side)
    sun = at(0.70, 0.36)
    r = 0.13 * w * side
    draw.ellipse([sun[0] - r, sun[1] - r, sun[0] + r, sun[1] + r], fill=SUN)
    draw.polygon([at(0.30, 1.0), at(0.66, 0.48), at(1.02, 1.0)], fill=FAR)
    draw.polygon([at(-0.02, 1.0), at(0.34, 0.34), at(0.70, 1.0)], fill=NEAR)
    return scene


def icon(size):
    side = size * (8 if size <= 64 else 4)
    simple = size <= 32
    image = gradient(side, TOP, BOTTOM, diagonal=True).convert("RGBA")
    image.putalpha(rounded(side, (0.03, 0.03, 0.97, 0.97), 0.22))

    if simple:
        card, frame, radius = (0.14, 0.21, 0.86, 0.79), 0.065, 0.07
    else:
        card, frame, radius = (0.19, 0.28, 0.83, 0.78), 0.04, 0.055
        back = Image.new("RGBA", (side, side), (0, 0, 0, 0))
        back.paste((255, 255, 255, 150), mask=rounded(side, (0.17, 0.22, 0.79, 0.70), radius))
        image.alpha_composite(back.rotate(11, resample=Image.BICUBIC, center=(side * 0.48, side * 0.46)))
        shadow = Image.new("RGBA", (side, side), (0, 0, 0, 0))
        shadow.paste((10, 20, 60, 110), mask=rounded(side, [card[0], card[1] + 0.025, card[2], card[3] + 0.025], radius))
        image.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(side * 0.02)))

    white = Image.new("RGBA", (side, side), (255, 255, 255, 255))
    image.paste(white, mask=rounded(side, card, radius))
    inner = (card[0] + frame, card[1] + frame, card[2] - frame, card[3] - frame)
    image.paste(landscape(side, inner), mask=rounded(side, inner, radius * 0.45))
    return image.resize((size, size), Image.LANCZOS)


icons = {size: icon(size) for size in SIZES}
icons[256].save("assets/photodex.ico", sizes=[(s, s) for s in SIZES], append_images=[icons[s] for s in SIZES if s != 256])
icons[256].save("assets/photodex.png")
