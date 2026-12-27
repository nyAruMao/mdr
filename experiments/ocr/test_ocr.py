from contextlib import redirect_stdout
from io import StringIO
import json
import os
from pathlib import Path
import shutil
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from PIL import Image

import deepseek_ocr as ocr


class OCRTests(unittest.TestCase):
    def test_image_without_pdf_and_invalid_boxes(self):
        text = "<｜ref｜>image<｜/ref｜><｜box｜>[[0,0,10,10]]<｜/box｜>"
        self.assertEqual(ocr.markdown_page(text), "[Figure 1.1]")
        self.assertEqual(ocr.image_box("[[4,2,6,7],[1,3,5,8]]"), (1, 2, 6, 8))
        for raw in ("[]", "bad", "[[0,0,0,10]]", "[[-1,0,10,10]]", "[[1,2,3,1001]]"):
            self.assertIsNone(ocr.image_box(raw))

    @unittest.skipUnless(shutil.which("pdftohtml") and shutil.which("pdftoppm"), "requires Poppler")
    def test_pdf_native_image_and_scan_crop(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            pdf = root / "input page.pdf"
            Image.new("RGB", (300, 150), "navy").save(pdf, resolution=72)
            text = ("<｜ref｜>image<｜/ref｜><｜box｜>[[0,0,1000,1000]]<｜/box｜>\n"
                    "<｜ref｜>image_caption<｜/ref｜><｜box｜>[[0,0,10,10]]<｜/box｜> Drawing\n"
                    "<｜ref｜>image<｜/ref｜><｜box｜>[[250,250,750,750]]<｜/box｜>")
            markdown = ocr.markdown_page(text, pdf=pdf, out=root)
            native, crop = sorted((root / "images").iterdir())
            self.assertIn(f"![Drawing](images/{native.name})\n*Drawing*", markdown)
            self.assertIn(f"![Figure 1.2](images/{crop.name})", markdown)
            with Image.open(native) as original, Image.open(crop) as part:
                self.assertEqual(original.size, (300, 150))
                self.assertEqual(part.size, (1100, 550))

    def test_layout_response_to_markdown(self):
        def region(label, body):
            return f"<｜ref｜>{label}<｜/ref｜><｜box｜>[[1,2,3,4]]<｜/box｜> {body}"

        page = "\n".join([
            region("title", "观测记录"),
            region("text", "前 n 天"),
            region("equation", "\\[\nS _ {n} = \\frac {2 1}{2}\n\\]"),
            region("table", "<table><tr><td>天数</td></tr><tr><td>3</td></tr></table>"),
        ])
        self.assertEqual(ocr.markdown_page(page),
                         "# 观测记录\n\n前 n 天\n\n$$\nS_n = \\frac {21}{2}\n$$\n\n"
                         "| 天数 |\n| --- |\n| 3 |")

    def test_layout_fallbacks(self):
        for table in ('<table><tr><td colspan="2">a</td></tr></table>',
                      '<table><tr><td>incomplete', '<table><tr><td><b>test</b></td></tr></table>'):
            self.assertEqual(ocr.markdown_table(table), table)
        self.assertIn(r"\text{1 2}", ocr.display_math(r"\text{1 2}"))
        self.assertEqual(ocr.markdown_page("plain\ntext"), "plain\ntext")

    def test_multipart_and_keepalive_json(self):
        with TemporaryDirectory() as root, patch.object(ocr, "HTTPSConnection") as connect, \
                patch.dict(os.environ, DEEPSEEK_API_KEY="fake"):
            path = Path(root) / "本机文件.png"
            path.write_bytes(b"image payload")
            conn = connect.return_value
            sent = bytearray()
            conn.send.side_effect = lambda arg: sent.extend(arg if isinstance(arg, bytes) else arg.read())
            response = conn.getresponse.return_value
            response.status = 200
            response.read.return_value = b'\n\n{"page_count":1}'
            self.assertEqual(ocr.upload(path, "text_recognition"), {"page_count": 1})
            method, endpoint, start, headers = conn.request.call_args.args
            self.assertEqual((method, endpoint), ("POST", "/v1/tools/ocr"))
            self.assertEqual(headers["Authorization"], "Bearer fake")
            self.assertEqual(int(headers["Content-Length"]), len(start) + len(sent))
            self.assertIn(b'name="purpose"\r\n\r\ntext_recognition', start)
            self.assertIn(b'name="file"; filename="input.png"', start)
            self.assertTrue(sent.startswith(b"image payload\r\n"))
            response.status = 402
            with self.assertRaisesRegex(ValueError, "402"):
                ocr.upload(path, "text_recognition")

    def test_page_order_markers_and_incomplete(self):
        data = {"page_count": 2, "pages": [
            {"index": 1, "text": r"$$S_n = \frac{1}{2}$$", "finish_reason": "length"},
            {"index": 0, "text": "<｜ref｜>标题<｜/ref｜><｜box｜>[[1, 2, 3, 4]]<｜/box｜>",
             "finish_reason": "stop"},
        ]}
        text, incomplete = ocr.render(data)
        self.assertEqual(text, "标题\n\n$$S_n = \\frac{1}{2}$$\n")
        self.assertEqual(incomplete, [2])
        with self.assertRaisesRegex(ValueError, "failed"):
            ocr.render({"error": {"message": "failed"}})
        self.assertEqual(ocr.character_error("观 测\n", "观侧"), 0.5)

    def test_offline_cli(self):
        with TemporaryDirectory() as tmp, patch.object(ocr, "HTTPSConnection") as connect:
            root = Path(tmp)
            raw, ref = root / "raw.json", root / "ref.md"
            ref.write_text("你好", encoding="utf-8")
            raw.write_text(json.dumps({"page_count": 1, "pages": [
                {"index": 0, "text": "你好", "finish_reason": "stop"}]}), encoding="utf-8")
            argv = ["ocr", "--from-json", str(raw), "--reference", str(ref), "--out", tmp]
            with patch.object(sys, "argv", argv), redirect_stdout(StringIO()) as output:
                ocr.main()
            self.assertIn("0.00%", output.getvalue())
            self.assertEqual((root / "result.md").read_text(encoding="utf-8"), "你好\n")
            connect.assert_not_called()
