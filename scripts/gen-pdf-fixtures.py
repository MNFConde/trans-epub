#!/usr/bin/env python3
"""生成 pdf 前端 fixture PDF 语料（crates/trans-epub-core/tests/fixtures/pdf/）。

确定性：rl_config.invariant = 1（同环境重跑字节一致）；产物一次性入库钉字节，
日常测试不重新生成。golden 样书（golden.pdf）刻意不含表格/矢量区域——
区域截图是重渲染字节，跨平台一致性由行为测试盖、不进 golden（预案见
10-contracts.md「pdf 前端」确定性条）。

书单：
- golden.pdf   书签两章 + 三级标题 + 断词/连字 + 代码块 + URI/GoTo 链接
               + 嵌入图 + 页眉页脚（3 页，噪音剔除生效）——golden 字节回归用
- stress.pdf   golden.pdf 全量面 + 表格（放弃语义重建）——行为测试用
- zh.pdf       CJK 无空格纪律 + CJK 代码块
- cols.pdf     双栏页（XY-cut 阅读顺序）
- scan.pdf     纯图扫描样（4 页——页眉先被噪音剔除，正文字符归零 → 致命轨）
- nobm.pdf     无书签样书（只有正文段落）——空 outline 单章回退用
- 额外拷贝 golden.pdf 两份到 multi/ ——probe 的"恰好一个 .pdf 才命中"负例

字体：连字样张需 TTF 含 U+FB01/FB02；候选按 Windows/Linux 常见路径探测。
运行：uv run --no-project --with reportlab python scripts/gen-pdf-fixtures.py
（裸 uv 环境无 reportlab，实测需 --with 注入）
"""
import os
import shutil
import struct
import zlib

from reportlab import rl_config
from reportlab.lib.pagesizes import A4
from reportlab.lib.units import mm
from reportlab.lib.styles import ParagraphStyle
from reportlab.lib.enums import TA_LEFT
from reportlab.platypus import (BaseDocTemplate, PageTemplate, Frame, Paragraph,
                                Spacer, Preformatted, Image, Table, TableStyle,
                                PageBreak, NextPageTemplate)
from reportlab.pdfbase import pdfmetrics
from reportlab.pdfbase.ttfonts import TTFont
from reportlab.pdfbase.pdfmetrics import registerFontFamily
from reportlab.pdfbase.cidfonts import UnicodeCIDFont

rl_config.invariant = 1

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)),
                   "..", "crates", "trans-epub-core", "tests", "fixtures", "pdf")
W, H = A4

# 连字字体候选（Times New Roman / DejaVu 均含 U+FB01-FB02）
for cand in [r"C:\Windows\Fonts\times.ttf",
             "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf",
             "/usr/share/fonts/truetype/freefont/FreeSerif.ttf"]:
    if os.path.exists(cand):
        pdfmetrics.registerFont(TTFont("SerifLig", cand))
        break
else:
    raise SystemExit("no serif TTF with ligatures found")

for cand in [r"C:\Windows\Fonts\consola.ttf",
             "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"]:
    if os.path.exists(cand):
        pdfmetrics.registerFont(TTFont("MonoX", cand))
        break
else:
    raise SystemExit("no mono TTF found")

pdfmetrics.registerFont(UnicodeCIDFont("STSong-Light"))
CJKX = None
for cand in [r"C:\Windows\Fonts\simhei.ttf",
             "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
             "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc"]:
    if os.path.exists(cand):
        pdfmetrics.registerFont(TTFont("CJKX", cand))
        CJKX = "CJKX"
        break


def on_page(canvas, doc):
    # 每页页眉 + 页脚页码——噪音剔除的靶子
    canvas.saveState()
    canvas.setFont("Helvetica", 9)
    canvas.drawString(25 * mm, H - 15 * mm, "TransEpub Fixture Header")
    canvas.drawRightString(W - 25 * mm, H - 15 * mm, "Chapter %d" % doc.cur_chap)
    canvas.drawCentredString(W / 2, 12 * mm, "— %d —" % canvas.getPageNumber())
    canvas.restoreState()


class BookDoc(BaseDocTemplate):
    def __init__(self, name, pagesize=A4):
        stem = name[:-4] if name.endswith(".pdf") else name
        os.makedirs(os.path.join(OUT, stem), exist_ok=True)
        super().__init__(os.path.join(OUT, stem, stem + ".pdf"), pagesize=pagesize)
        self.cur_chap = 1
        frame = Frame(25 * mm, 20 * mm, W - 50 * mm, H - 40 * mm, id="main")
        self.addPageTemplates([PageTemplate(id="p", frames=[frame], onPage=on_page)])
        colw = (W - 55 * mm) / 2
        f1 = Frame(25 * mm, 20 * mm, colw, H - 40 * mm, id="c1")
        f2 = Frame(25 * mm + colw + 5 * mm, 20 * mm, colw, H - 40 * mm, id="c2")
        self.addPageTemplates([PageTemplate(id="two", frames=[f1, f2], onPage=on_page)])
        self._outline_seq = 0

    def afterFlowable(self, flowable):
        # h1/h2 → PDF 书签；XYZ 目标携带 top，GoTo 链接可解析到页内锚点
        if isinstance(flowable, Paragraph) and flowable.style.name in ("h1", "h2", "h3"):
            level = {"h1": 0, "h2": 1, "h3": 2}[flowable.style.name]
            if level <= 1:
                self._outline_seq += 1
                key = "sec%d" % self._outline_seq
                self.canv.bookmarkPage(key, fit="XYZ", left=0,
                                       top=self.frame._y + 14, zoom=0)
                self.canv.addOutlineEntry(flowable.getPlainText(), key, level=level)


BODY = ParagraphStyle("body", fontName="SerifLig", fontSize=10.5, leading=15,
                      alignment=TA_LEFT, spaceAfter=4)
H1 = ParagraphStyle("h1", fontName="Helvetica-Bold", fontSize=20, leading=24, spaceAfter=10)
H2 = ParagraphStyle("h2", fontName="Helvetica-Bold", fontSize=14, leading=18, spaceBefore=8, spaceAfter=6)
H3 = ParagraphStyle("h3", fontName="Helvetica-Bold", fontSize=11.5, leading=14, spaceBefore=6, spaceAfter=4)
CODE = ParagraphStyle("code", fontName="MonoX", fontSize=9, leading=12)
ZH = ParagraphStyle("zh", fontName="CJKX" if CJKX else "STSong-Light",
                    fontSize=10.5, leading=17, spaceAfter=4)


def simple_png(path, w, h, rgb):
    def chunk(t, d):
        c = t + d
        return struct.pack(">I", len(d)) + c + struct.pack(">I", zlib.crc32(c))
    raw = b"".join(b"\x00" + bytes(rgb) * w for _ in range(h))
    data = (b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw))
            + chunk(b"IEND", b""))
    open(path, "wb").write(data)


def chapter_one(story, table=False):
    story += [
        Paragraph("The TransEpub Sample Manual", H1),
        Paragraph(
            "This body paragraph demonstrates word hyphenation across a line break: "
            "the word docu-<br/>mentation is split with an explicit hyphen, and the "
            "following line begins with mentation. A second pair: inter-<br/>nation-"
            "<br/>alized appears as inter-nation-alized over two lines.", BODY),
        Paragraph("Ligatures ﬁne ﬂow afﬁx ﬂex show up as single glyphs.", BODY),
        Paragraph("Getting Started", H2),
        Paragraph("Install the toolchain, then run the converter on any markdown tree. "
                  "The result is a reflowable EPUB 3 book with deterministic bytes.", BODY),
        Paragraph("Cross reference: details in <a href=\"#sec2\">Getting Started</a> and the "
                  "reference table below.", BODY),
        Paragraph("Usage", H3),
        Preformatted("let book = trans_epub::convert(\"docs/\")?;\nbook.write(\"out.epub\")?;", CODE),
        Spacer(1, 6),
        Paragraph("See the <a href=\"https://github.com/MNFConde/trans-epub\">project repository</a> "
                  "for source and releases.", BODY),
    ]
    if table:
        story += [
            Paragraph("Reference Table", H2),
            Table([["Format", "Status", "Since"],
                   ["EPUB 3", "shipped", "v0.1.0"],
                   ["PDF input", "this work", "v0.2.0"]],
                  style=TableStyle([("GRID", (0, 0), (-1, -1), 0.5, "black")]),
                  hAlign="LEFT"),
            Spacer(1, 8),
        ]
    story += [
        Image(block_png, 80 * mm, 40 * mm),
        PageBreak(),
    ]


def build_golden():
    doc = BookDoc("golden.pdf")
    story = []
    chapter_one(story)
    doc.cur_chap = 2
    story += [
        Paragraph("Second Chapter", H1),
        Paragraph("The second chapter continues after the page break, exercising the "
                  "bookmark driven chapter split across pages.", BODY),
        PageBreak(),
    ]
    doc.cur_chap = 3
    story += [
        Paragraph("Appendix Reference", H1),
        Paragraph("The appendix pads the book to three pages so the repeated header, "
                  "footer and page number lines gather enough evidence for the noise "
                  "stripper to act.", BODY),
    ]
    doc.build(story)


def build_stress():
    doc = BookDoc("stress.pdf")
    story = []
    chapter_one(story, table=True)
    doc.cur_chap = 2
    story += [
        Paragraph("Second Chapter", H1),
        Paragraph("The second chapter continues after the page break, exercising the "
                  "bookmark driven chapter split across pages.", BODY),
    ]
    doc.build(story)


def build_zh():
    doc = BookDoc("zh.pdf")
    # 标题用内嵌 CJK 字体（base14 Helvetica-Bold 无 CJK 字形，会提出豆腐块）
    zh_h1 = ParagraphStyle("h1", fontName="CJKX", fontSize=20, leading=26, spaceAfter=10)
    zh_h2 = ParagraphStyle("h2", fontName="CJKX", fontSize=14, leading=20, spaceBefore=8, spaceAfter=6)
    story = [
        Paragraph("中文样书", zh_h1),
        Paragraph("中文排版没有词间空格，提取时不得按西文逻辑插入假空格。"
                  "标点后也不应凭空补格。这一段用于验证 CJK 空格纪律。", ZH),
        Paragraph("代码与正文混排", zh_h2),
        Paragraph("正文中出现 let x = 1; 这样的代码片段时按字符原样保留。", ZH),
Preformatted("fn main() {\n    println!(\"hello\");\n}", CODE),
        PageBreak(),
        Paragraph("第二章", zh_h1),
        Paragraph("第二章正文：程序打印你好，世界后退出，继续验证跨页与页眉剔除。", ZH),
    ]
    doc.build(story)


def build_cols():
    doc = BookDoc("cols.pdf")
    story = [Paragraph("Two Column Proceedings", H1),
             NextPageTemplate("two"), PageBreak()]
    for i in range(1, 30):
        story.append(Paragraph(
            "Left column item %d. The column reading order must be left-then-right on "
            "every page, not top-then-bottom across columns. " % i, BODY))
    for i in range(1, 12):
        story.append(Paragraph(
            "Right column item %d. Shorter right column content follows the left. " % i, BODY))
    doc.build(story)


def build_garbled():
    doc = BookDoc("garbled")
    story = [
        Paragraph("乱码防线样书", H1),
        Paragraph("非内嵌 CID 字体（STSong-Light）缺嵌入字体程序，提取结果按"
                  "乱码防线口径报 warning，不静默产出坏书。", 
                  ParagraphStyle("zg", fontName="STSong-Light", fontSize=10.5, leading=17)),
        PageBreak(),
        Paragraph("第二章", H1),
        Paragraph("第二页继续撑起页数，让噪音剔除先跑完再判定。", 
                  ParagraphStyle("zg2", fontName="STSong-Light", fontSize=10.5, leading=17)),
    ]
    doc.build(story)


def build_scan():
    doc = BookDoc("scan.pdf")
    story = []
    for _ in range(4):
        story.append(Image(page_png, W - 60 * mm, H - 60 * mm))
        story.append(PageBreak())
    doc.build(story)


def build_nobm():
    # 无书签样书：只有正文段落（afterFlowable 只对 h1/h2/h3 出书签），
    # outline 为空 → build_ranges_and_toc 单章回退的行为测试用
    doc = BookDoc("nobm.pdf")
    story = [
        Paragraph("This sample has no outline entries at all, so the converter "
                  "must fall back to a single chapter titled after the file stem.", BODY),
        Paragraph("A second paragraph pads the page so extraction has stable "
                  "content to reflow into the fallback chapter.", BODY),
    ]
    doc.build(story)


if __name__ == "__main__":
    os.makedirs(OUT, exist_ok=True)
    import tempfile
    tmpdir = tempfile.mkdtemp(prefix="trans-epub-pdf-gen-")
    block_png = os.path.join(tmpdir, "block.png")
    page_png = os.path.join(tmpdir, "page.png")
    simple_png(block_png, 320, 160, (200, 120, 40))
    simple_png(page_png, 600, 800, (240, 240, 240))
    build_golden()
    build_stress()
    build_zh()
    build_garbled()
    build_cols()
    build_scan()
    build_nobm()
    multi = os.path.join(OUT, "multi")
    os.makedirs(multi, exist_ok=True)
    shutil.copy(os.path.join(OUT, "golden", "golden.pdf"), os.path.join(multi, "a.pdf"))
    shutil.copy(os.path.join(OUT, "golden", "golden.pdf"), os.path.join(multi, "b.pdf"))
    print("fixtures written to", OUT)
