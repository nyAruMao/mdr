# DeepSeek OCR 转换实验

脚本可独立运行，不导入 mdr。下面的命令从仓库根目录执行。上传和基本转换只使用 Python 3.10+ 标准库，生成样张和测试还需要 Pillow。阅读结果时可选用任意 Markdown 阅读器。

[官方 OCR 接口](https://api-docs.deepseek.com/zh-cn/guides/ocr/)接受图片和 PDF 等文件。阅读器本身不会上传文件。脚本只有 `--upload` 会将指定文件发给 DeepSeek，可能产生费用。脚本读取环境变量 `DEEPSEEK_API_KEY`，也可以把密钥单独放在 `~/.config/mdr/deepseek_api_key`，建议权限为 `600`。

```sh
# 本地生成中文、分式和表格样张及对照文本，使用 fontconfig 和中文字体
python3 experiments/ocr/deepseek_ocr.py --make-sample ocr-output
# 向官方接口提交一次，默认使用 rich_layout_recognition
python3 experiments/ocr/deepseek_ocr.py --upload ocr-output/sample.png --reference ocr-output/expected.md
# 从本地响应重新导出和评分
python3 experiments/ocr/deepseek_ocr.py --from-json ocr-output/response.json --reference ocr-output/expected.md
```

原始响应保存在 `response.json`，转换结果写入 `result.md`。脚本按版面标签区分标题、正文、公式和表格，规范化简单公式中的上下标与数字间空格。矩形 HTML 表格以首行作表头转成 Markdown，合并单元格等复杂结构保留原文。字符错误率按转换后、忽略空白的 Markdown 编辑距离计算，公式或表格的等价写法也会计入差异，需结合渲染结果复核。

若某页截断，脚本会报告页码并以状态码 2 退出。重复执行会覆盖同名输出，可用 `--out 目录` 分开存放。对照测试另一种模式可加 `--purpose text_recognition --out ocr-output/text`。

带图 PDF 使用 Poppler 的 `pdftohtml` 和 `pdftoppm`。脚本用 OCR 的图片坐标匹配 PDF 内嵌原图。匹配不到时按该区域裁取页面，保存到输出目录下的 `images/`，并在 Markdown 里插入相对路径和图注。移动文稿时一并带上这个目录。只有被 OCR 标记为图片的区域会被提取。

```sh
# 首次上传 PDF 并提取图文
python3 experiments/ocr/deepseek_ocr.py --upload article.pdf --out ocr-output/article
# 本地重跑时提供同一份 PDF，避免再次上传。省略 --pdf 时只保留图片占位
python3 experiments/ocr/deepseek_ocr.py --from-json ocr-output/article/response.json --pdf article.pdf --out ocr-output/article
```

## 离线测试

在已安装 Pillow 的环境运行 `python3 -m unittest discover -s experiments/ocr`。缺少 Poppler 时跳过 PDF 配图测试。测试不会访问在线服务。
