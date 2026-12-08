# Draws assets/icon.png: python assets/make_icon.py assets/icon.png <preview32.png>
import sys
from PIL import Image, ImageDraw, ImageFilter
S = 2048; OUT = 512
img = Image.new("RGBA", (S, S), (0, 0, 0, 0))

# Purple rounded square with a vertical gradient.
grad = Image.new("RGBA", (S, S))
top, bot = (124, 77, 196), (58, 30, 110)
gd = ImageDraw.Draw(grad)
for y in range(S):
    t = y / (S - 1)
    gd.line([(0, y), (S, y)], fill=tuple(int(a + (b - a) * t) for a, b in zip(top, bot)) + (255,))
mask = Image.new("L", (S, S), 0)
m = 64
ImageDraw.Draw(mask).rounded_rectangle([m, m, S - m, S - m], radius=400, fill=255)
img.paste(grad, (0, 0), mask)

def z(x, y, w, h, t):
    d = t * 1.5
    return [(x, y), (x + w, y), (x + w, y + t), (x + d, y + h - t), (x + w, y + h - t),
            (x + w, y + h), (x, y + h), (x, y + h - t), (x + w - d, y + t), (x, y + t)]

# Three Zs, small to large, top left to bottom right.
zs = [(270, 270, 300, 0.105), (680, 680, 420, 0.11), (1210, 1210, 560, 0.115)]
shadow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
sd = ImageDraw.Draw(shadow)
for x, y, s, k in zs:
    sd.polygon([(px + 24, py + 30) for px, py in z(x, y, s, s, s * k * 2.2)], fill=(20, 8, 45, 150))
shadow = shadow.filter(ImageFilter.GaussianBlur(18))
img = Image.alpha_composite(img, Image.composite(shadow, Image.new("RGBA", (S, S)), mask))

d = ImageDraw.Draw(img)
for x, y, s, k in zs:
    d.polygon(z(x, y, s, s, s * k * 2.2), fill=(246, 196, 64, 255))

img.resize((OUT, OUT), Image.LANCZOS).save(sys.argv[1])
img.resize((32, 32), Image.LANCZOS).resize((128, 128), Image.NEAREST).save(sys.argv[2])
