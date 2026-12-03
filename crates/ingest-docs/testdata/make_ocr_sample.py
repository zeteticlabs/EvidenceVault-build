"""Regenerates ocr-sample.png: fictional words for the OCR test (run once, output is committed).

Usage: python3 make_ocr_sample.py  (needs Pillow and a Helvetica or DejaVu font)
The PNG must stay 8-bit greyscale and non-interlaced: the testkit embeds its IDAT data in a
scanned-style PDF without decoding it.
"""

from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

LINES = ["Pickup moved to Saturday", "Alex Example", "March 3, 2025"]
FONTS = ["/System/Library/Fonts/Helvetica.ttc", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"]


def main() -> None:
    font_path = next(p for p in FONTS if Path(p).exists())
    font = ImageFont.truetype(font_path, 60)
    img = Image.new("L", (1000, 360), 255)
    draw = ImageDraw.Draw(img)
    y = 50
    for line in LINES:
        draw.text((60, y), line, fill=0, font=font)
        y += 95
    out = Path(__file__).with_name("ocr-sample.png")
    img.save(out, optimize=True)
    print(out, out.stat().st_size, "bytes")


if __name__ == "__main__":
    main()
