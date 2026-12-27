"""One-shot DeepSeek OCR evaluation. Only --upload sends a file."""
import argparse
from http.client import HTTPSConnection, HTTPException
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import subprocess
from tempfile import TemporaryDirectory
from time import monotonic
from xml.etree import ElementTree

PURPOSES = ("rich_layout_recognition", "text_recognition")
KEY_FILE = Path.home() / ".config/mdr/deepseek_api_key"


def sample(directory: Path):
    """Generate a deterministic typeset fixture and its target Markdown."""
    from PIL import Image, ImageDraw, ImageFont

    font_file = subprocess.check_output(
        ["fc-match", "-f", "%{file}", "Noto Sans CJK SC:lang=zh-cn"], text=True)
    font = ImageFont.truetype(font_file, 40)
    page = Image.new("RGB", (1500, 1000), "white")
    draw = ImageDraw.Draw(page)
    title = "等差数列与观测记录"
    body = "第 1 天观测到 12 颗星，此后每天多观测到 3 颗。\n前 n 天的累计观测次数可以用下式计算。"
    draw.text((90, 65), title, fill="black", font=font.font_variant(size=64))
    draw.multiline_text((90, 210), body, fill="black", font=font, spacing=20)
    math = font.font_variant(size=54)
    draw.text((495, 440), "S    =", anchor="mm", fill="black", font=math)
    draw.text((496, 460), "n", anchor="mm", fill="black", font=font.font_variant(size=32))
    draw.text((800, 395), "n(3n + 21)", anchor="mm", fill="black", font=math)
    draw.line((610, 440, 990, 440), fill="black", width=3)
    draw.text((800, 490), "2", anchor="mm", fill="black", font=math)
    rows = [("天数", "当天", "累计"), ("1", "12", "12"), ("2", "15", "27"), ("3", "18", "45")]
    for i, row in enumerate(rows):
        for j, value in enumerate(row):
            x, y = 120 + j * 420, 585 + i * 85
            draw.rectangle((x, y, x + 420, y + 85), outline="black", width=2)
            draw.text((x + 210, y + 42), value, anchor="mm", font=font, fill="black")
    table = ["| " + " | ".join(row) + " |" for row in rows]
    table.insert(1, "| --- | --- | --- |")
    reference = [f"# {title}", body, r"$$S_n = \frac{n(3n + 21)}{2}$$", "\n".join(table)]
    directory.mkdir(parents=True, exist_ok=True)
    page.save(directory / "sample.png")
    (directory / "expected.md").write_text("\n\n".join(reference) + "\n", encoding="utf-8")
    print(directory / "sample.png", directory / "expected.md")


def upload(path: Path, purpose: str):
    size = path.stat().st_size
    if not path.is_file() or not 0 < size <= 100 * 1024**2:
        raise ValueError("请选择 1 字节至 100 MiB 的文件")
    key = os.getenv("DEEPSEEK_API_KEY", "").strip()
    if not key and KEY_FILE.is_file():
        key = KEY_FILE.read_text(encoding="utf-8").strip()
    if not key or not key.isascii() or not key.isprintable():
        raise ValueError(f"请设置 DEEPSEEK_API_KEY 或将密钥写入 {KEY_FILE}")
    boundary = secrets.token_hex(24)
    suffix = path.suffix if re.fullmatch(r"\.[a-zA-Z0-9]+", path.suffix) else ""
    header = (
        f'--{boundary}\r\nContent-Disposition: form-data; name="purpose"\r\n\r\n{purpose}\r\n'
        f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="input{suffix}"\r\n'
        'Content-Type: application/octet-stream\r\n\r\n'
    ).encode()
    footer = f"\r\n--{boundary}--\r\n".encode()
    conn = HTTPSConnection("api.deepseek.com", timeout=200)
    try:
        with path.open("rb") as stream:
            conn.request("POST", "/v1/tools/ocr", header, {
                "Authorization": f"Bearer {key}",
                "Content-Type": f"multipart/form-data; boundary={boundary}",
                "Content-Length": str(len(header) + size + len(footer)),
            })
            conn.send(stream)
            conn.send(footer)
        response = conn.getresponse()
        if response.status != 200:
            raise ValueError(f"DeepSeek OCR HTTP {response.status} {response.reason}")
        return json.loads(response.read())
    finally:
        conn.close()


def markdown_table(source: str) -> str:
    """Convert rectangular HTML tables, retaining complex tables verbatim."""
    try:
        table = ElementTree.fromstring(source)
    except ElementTree.ParseError:
        return source
    if table.tag != "table" or any(node.tag not in {"table", "thead", "tbody", "tfoot", "tr", "td", "th"}
                                   for node in table.iter()):
        return source
    rows = []
    for row in table.iter("tr"):
        cells = []
        for cell in row:
            if cell.tag not in {"td", "th"} or "rowspan" in cell.attrib or "colspan" in cell.attrib:
                return source
            value = " ".join((cell.text or "").splitlines()).strip()
            cells.append(value.replace("|", r"\|"))
        if not cells or (rows and len(cells) != len(rows[0])):
            return source
        rows.append(cells)
    if not rows:
        return source
    rows.insert(1, ["---"] * len(rows[0]))
    return "\n".join("| " + " | ".join(row) + " |" for row in rows)


def display_math(source: str) -> str:
    if ((source.startswith(r"\[") and source.endswith(r"\]")) or
            (source.startswith("$$") and source.endswith("$$"))):
        source = source[2:-2].strip()
    # OCR may space out every digit. Keep spaces in text-bearing TeX commands.
    if not re.search(r"\\(?:text\w*|operatorname|mbox|mathrm)\b", source):
        source = re.sub(r"(?<=\d)[ \t]+(?=\d)", "", source)
        source = re.sub(r"\s*([_^])\s*", r"\1", source)
        source = re.sub(r"(?<!\\)([_^])\{([a-zA-Z0-9])\}", r"\1\2", source)
    return "$$\n" + source + "\n$$"


REGION = re.compile(
    r"<[｜|]ref[｜|]>([^<\n]*)<[｜|]/ref[｜|]>\s*"
    r"<[｜|]box[｜|]>([^<]*)<[｜|]/box[｜|]>"
)


def image_box(raw):
    try:
        boxes = json.loads(raw)
    except ValueError:
        return None
    if not isinstance(boxes, list) or not boxes:
        return None
    for box in boxes:
        if not isinstance(box, list) or len(box) != 4 or not all(type(n) in (int, float) for n in box):
            return None
        if not (0 <= box[0] < box[2] <= 1000 and 0 <= box[1] < box[3] <= 1000):
            return None
    return tuple(fn(b[i] for b in boxes) for i, fn in enumerate((min, min, max, max)))


def overlap(a, b):
    """Intersection over union of two rectangles in the same coordinates."""
    def area(rect):
        x, y, right, bottom = rect
        return max(0, right - x) * max(0, bottom - y)

    common = area((max(a[0], b[0]), max(a[1], b[1]), min(a[2], b[2]), min(a[3], b[3])))
    return common / (area(a) + area(b) - common)


def pdf_images(pdf, out, page_number, regions):
    """Match OCR regions to native pictures, falling back to a Poppler crop for scans."""
    paths = {}
    if not regions:
        return paths
    (out / "images").mkdir(parents=True, exist_ok=True)
    pdf = str(pdf.resolve())
    pages = ["-f", str(page_number), "-l", str(page_number)]
    with TemporaryDirectory() as tmp:
        subprocess.run(["pdftohtml", "-q", "-xml", "-zoom", "1", *pages, pdf, "page.xml"],
                       cwd=tmp, check=True)
        page = ElementTree.parse(Path(tmp) / "page.xml").find("page")
        if page is None:
            raise ValueError(f"PDF 缺少第 {page_number} 页")
        width, height = float(page.get("width")), float(page.get("height"))
        pictures = []
        for image in page.findall("image"):
            x, y, w, h = (float(image.get(k)) for k in ("left", "top", "width", "height"))
            path = Path(tmp) / Path(image.get("src")).name
            if path.is_file() and path.suffix.lower() in (".png", ".jpg", ".jpeg"):
                pictures.append(((x, y, x + w, y + h), path))
        for i, (key, box) in enumerate(regions.items(), 1):
            rect = tuple(n * dimension / 1000 for n, dimension in zip(box, (width, height) * 2))
            score, original = max(((overlap(rect, b), p) for b, p in pictures), default=(0, None))
            stem = Path("images") / f"page-{page_number:03d}-{i:02d}"
            if score >= 0.75:
                dest = stem.with_suffix(original.suffix)
                shutil.copyfile(original, out / dest)
            else:
                scale = 2200 / max(width, height)
                x, y, right, bottom = (round(n * scale) for n in rect)
                dest = stem.with_suffix(".png")
                subprocess.run(["pdftoppm", *pages, "-singlefile", "-png", "-scale-to", "2200",
                                "-x", str(x), "-y", str(y), "-W", str(max(1, right - x)),
                                "-H", str(max(1, bottom - y)), pdf, str(out / stem)], check=True)
            paths[key] = dest.as_posix()
    return paths


def markdown_page(text: str, *, pdf=None, out=None, page_number=1) -> str:
    # In layout mode ref contains the region type, followed by its content
    # after the box. Some responses put the actual text inside ref instead.
    parts = REGION.split(text)
    blocks = [parts[0].strip()]
    regions = list(zip(parts[1::3], parts[2::3], parts[3::3]))
    boxes = {i: box for i, (label, raw, _) in enumerate(regions)
             if label.strip().lower() in ("image", "figure") and (box := image_box(raw))}
    paths = pdf_images(pdf, out, page_number, boxes) if pdf else {}
    figure = 0
    for i, (label, raw, content) in enumerate(regions):
        content = content.strip()
        kind = label.strip().lower()
        if kind in ("image", "figure"):
            figure += 1
            alt = f"Figure {page_number}.{figure}"
            if i + 1 < len(regions) and regions[i + 1][0].strip().lower() in ("image_caption", "figure_caption"):
                caption = " ".join(regions[i + 1][2].split())
                if caption and len(caption) <= 160:
                    alt = re.sub(r"([\\\[\]])", r"\\\1", caption)
            picture = f"![{alt}]({paths[i]})" if i in paths else f"[{alt}]"
            content = (picture + "\n\n" + content).strip()
        elif not content:
            content = label
        elif kind in ("image_caption", "figure_caption", "table_caption"):
            content = "*" + content + "*"
            if kind != "table_caption" and i - 1 in paths:
                blocks[-1] += "\n" + content
                continue
        elif kind == "title":
            content = "# " + content
        elif kind == "equation":
            content = display_math(content)
        elif kind == "table":
            content = markdown_table(content)
        elif kind not in ("text", "header", "footer"):
            content = label + "\n" + content
        blocks.append(content)
    return "\n\n".join(block for block in blocks if block)


def render(result, *, pdf=None, out=None):
    if not isinstance(result, dict) or result.get("error"):
        raise ValueError(f"OCR 请求失败 {result.get('error') if isinstance(result, dict) else ''}")
    pages = result["pages"]
    if not pages or result["page_count"] != len(pages):
        raise ValueError("OCR 返回页数异常")
    output, incomplete = [], []
    for number, page in enumerate(sorted(pages, key=lambda p: p["index"])):
        if page["index"] != number:
            raise ValueError("OCR 页码不连续")
        if page["finish_reason"] != "stop":
            incomplete.append(number + 1)
        output.append(markdown_page(page["text"], pdf=pdf, out=out, page_number=number + 1))
    return "\n\n".join(output) + "\n", incomplete


def character_error(reference: str, actual: str) -> float:
    """Whitespace-insensitive Levenshtein distance per reference character."""
    ref, got = ("".join(s.split()) for s in (reference, actual))
    if not ref or len(ref) * len(got) > 20_000_000:
        raise ValueError("请用非空短样本评估字符错误率")
    row = list(range(len(got) + 1))
    for i, a in enumerate(ref, 1):
        prev, row = row, [i]
        for j, b in enumerate(got, 1):
            row.append(min(row[-1] + 1, prev[j] + 1, prev[j-1] + (a != b)))
    return row[-1] / len(ref)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--make-sample", type=Path, metavar="DIR")
    action.add_argument("--upload", type=Path, metavar="FILE", help="send one file to api.deepseek.com")
    action.add_argument("--from-json", type=Path, metavar="FILE", help="replay a saved response offline")
    parser.add_argument("--pdf", type=Path, help="original PDF for offline image extraction with --from-json")
    parser.add_argument("--purpose", choices=PURPOSES, default=PURPOSES[0])
    parser.add_argument("--out", type=Path, default=Path("ocr-output"))
    parser.add_argument("--reference", type=Path, help="expected Markdown for a small sample")
    args = parser.parse_args()
    if args.pdf and not args.from_json:
        parser.error("--pdf requires --from-json")
    try:
        if args.make_sample:
            return sample(args.make_sample)
        reference = args.reference.read_text(encoding="utf-8") if args.reference else None
        args.out.mkdir(parents=True, exist_ok=True)
        if args.upload:
            start = monotonic()
            result = upload(args.upload, args.purpose)
            print(f"请求耗时 {monotonic() - start:.2f} s")
            (args.out / "response.json").write_text(
                json.dumps(result, ensure_ascii=False, indent=2), encoding="utf-8")
        else:
            result = json.loads(args.from_json.read_text(encoding="utf-8"))
        pdf = args.pdf
        if args.upload and args.upload.suffix.lower() == ".pdf":
            pdf = args.upload
        text, incomplete = render(result, pdf=pdf, out=args.out)
        dest = args.out / "result.md"
        dest.write_text(text, encoding="utf-8")
        print(f"{dest} · {len(result['pages'])} 页 · {len(text)} 字符")
        if reference is not None:
            print(f"Markdown 字符错误率（忽略空白） {character_error(reference, text):.2%}")
        if incomplete:
            parser.exit(2, f"识别不完整，检查以下页码 {incomplete}\n")
    except (OSError, ValueError, KeyError, TypeError, HTTPException, subprocess.CalledProcessError) as exc:
        parser.exit(1, f"OCR: {exc}\n")


if __name__ == "__main__":
    main()
