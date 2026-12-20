"""Dessine l'icône de Photodex : assets/photodex.ico et assets/photodex.png.
Lancer depuis la racine du dépôt : python scripts/icone.py"""
import math
from PIL import Image, ImageDraw

SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]
NAVY = (20, 24, 62)
BLADES = [(255, 200, 70), (255, 150, 70), (255, 94, 126), (214, 80, 200), (128, 84, 255), (70, 130, 255)]
RIM, OPENING = 0.435, 0.17


def icon(size):
    side = size * (8 if size <= 64 else 4)
    image = Image.new("RGBA", (side, side), (0, 0, 0, 0))
    draw = ImageDraw.Draw(image)
    at = lambda x, y: ((0.5 + x) * side, (0.5 + y) * side)
    disc = lambda x, y, r, color: draw.ellipse([*at(x - r, y - r), *at(x + r, y + r)], fill=color)
    on_rim = lambda angle: (RIM * math.cos(angle), RIM * math.sin(angle))
    disc(0, 0, 0.48, NAVY)

    count = len(BLADES)
    corners = [(OPENING * math.cos(math.radians(15 + 60 * i)), OPENING * math.sin(math.radians(15 + 60 * i))) for i in range(count)]

    def edge_end(i):
        """Angle où le côté `i` de l'ouverture, prolongé, touche le bord."""
        (x0, y0), (x1, y1) = corners[i % count], corners[(i + 1) % count]
        dx, dy = x1 - x0, y1 - y0
        a, b, c = dx * dx + dy * dy, 2 * (x0 * dx + y0 * dy), x0 * x0 + y0 * y0 - RIM * RIM
        s = (-b + math.sqrt(b * b - 4 * a * c)) / (2 * a)
        return math.atan2(y0 + s * dy, x0 + s * dx)

    for i, color in enumerate(BLADES):
        start, end = edge_end(i - 1), edge_end(i)
        if end < start:
            end += 2 * math.pi
        arc = [on_rim(start + (end - start) * k / 24) for k in range(25)]
        draw.polygon([at(*point) for point in [corners[i], *arc]], fill=color)
    gap = round((0.022 if size <= 32 else 0.012) * side)
    for i in range(count):
        draw.line([at(*corners[i]), at(*on_rim(edge_end(i)))], fill=NAVY, width=gap)
    draw.polygon([at(*corner) for corner in corners], fill=NAVY)
    disc(-0.045, -0.045, 0.035, (255, 255, 255, 235))
    return image.resize((size, size), Image.LANCZOS)


icons = {size: icon(size) for size in SIZES}
icons[256].save("assets/photodex.ico", sizes=[(s, s) for s in SIZES], append_images=[icons[s] for s in SIZES if s != 256])
icons[256].save("assets/photodex.png")
