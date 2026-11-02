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
- decor.pdf    灰底代码框/摘要框 + 同位深色水印 + 错位浅水印 + 章级页眉
               ——装饰过滤两判据 + 噪音桶口径的行为测试用
- junk.pdf     微型圆点/页码条/文字条带位图 + 40×40pt 真插图 + 中灰实心
               文字框 + 浅底描边空壳——嵌入图高度/实心文字框/空壳判据的行为
               测试用（2026-11-01 增）
- overlay.pdf  0.25pt 细边框壳提示框 + 近全浅色卡底位图+发丝线圆圈叠加
               + 紧贴题注的表格——区域与正文互斥四口径（边框环/图像块
               降级/行让位/文字剔除）的行为测试用（2026-11-02 增）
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
from reportlab.lib import colors
from reportlab.lib.pagesizes import A4
from reportlab.lib.units import mm
from reportlab.lib.utils import ImageReader
from reportlab.lib.styles import ParagraphStyle
from reportlab.lib.enums import TA_LEFT
from reportlab.platypus import (BaseDocTemplate, PageTemplate, Frame, Paragraph,
                                Spacer, Preformatted, Image, Table, TableStyle,
                                PageBreak, NextPageTemplate)
from reportlab.platypus.flowables import Flowable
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


def draw_diamond(canvas, cx, cy, r, gray):
    canvas.saveState()
    canvas.setFillGray(gray)
    p = canvas.beginPath()
    p.moveTo(cx, cy - r)
    p.lineTo(cx + r, cy)
    p.lineTo(cx, cy + r)
    p.lineTo(cx - r, cy)
    p.close()
    canvas.drawPath(p, fill=1, stroke=0)
    canvas.restoreState()


def decor_on_page(canvas, doc):
    # 装饰夹具页：章级页眉（噪音桶口径的靶子）+ 每页页码（全书口径照常）
    # + 深色同位水印（重复判据）+ 逐页错位浅水印（亮度判据，规避重复判据）
    # 页眉用文字区分章（One/Two）——normalize 只折叠数字，两章页眉必须
    # 归一成不同模式，才能钉住"桶判据独立起作用"；按页号选文案（cur_chap
    # 在 build 前定值，onPage 全程拿到最终章号，靠不住）
    head = ("Chapter One Running Head", "Chapter Two Running Head")[
        0 if canvas.getPageNumber() <= 4 else 1
    ]
    canvas.saveState()
    canvas.setFont("Helvetica", 9)
    canvas.drawRightString(W - 25 * mm, H - 15 * mm, head)
    canvas.drawCentredString(W / 2, 12 * mm, "— %d —" % canvas.getPageNumber())
    draw_diamond(canvas, W - 40 * mm, 40 * mm, 12 * mm, 0.4)
    draw_diamond(canvas, 40 * mm + (canvas.getPageNumber() % 4) * 30, H - 40 * mm,
                 12 * mm, 0.94)
    canvas.restoreState()


def foot_on_page(canvas, doc):
    # 页脚位置系列夹具页（2026-11-02 增）：recto（奇数页）右下"节名 | 页码"
    # 三个独立文本对象（间距拉大，让 stext 分成三行——Go 机翻书的实形），
    # 节名每 4 页一换；verso（偶数页）左下章名。文本两路都不达线，只有
    # "全书同奇偶最外沿行组"位置系列能剔
    n = canvas.getPageNumber()
    canvas.saveState()
    canvas.setFont("Helvetica", 9)
    if n % 2 == 1:
        sec = ("Section Alpha", "Section Beta", "Section Gamma")[(n - 1) // 4]
        canvas.drawRightString(W - 25 * mm, 12 * mm, "%d" % n)
        canvas.drawRightString(W - 45 * mm, 12 * mm, "|")
        canvas.drawRightString(W - 62 * mm, 12 * mm, sec)
    else:
        canvas.drawString(25 * mm, 12 * mm, "Chapter One")
    canvas.restoreState()


class BookDoc(BaseDocTemplate):
    def __init__(self, name, pagesize=A4, page_decorator=on_page):
        stem = name[:-4] if name.endswith(".pdf") else name
        os.makedirs(os.path.join(OUT, stem), exist_ok=True)
        super().__init__(os.path.join(OUT, stem, stem + ".pdf"), pagesize=pagesize)
        self.cur_chap = 1
        frame = Frame(25 * mm, 20 * mm, W - 50 * mm, H - 40 * mm, id="main")
        self.addPageTemplates([PageTemplate(id="p", frames=[frame], onPage=page_decorator)])
        colw = (W - 55 * mm) / 2
        f1 = Frame(25 * mm, 20 * mm, colw, H - 40 * mm, id="c1")
        f2 = Frame(25 * mm + colw + 5 * mm, 20 * mm, colw, H - 40 * mm, id="c2")
        self.addPageTemplates([PageTemplate(id="two", frames=[f1, f2], onPage=page_decorator)])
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


def build_decor():
    # 装饰夹具：灰底代码框/摘要框（亮度判据）+ 每页同位深色水印（重复判据）
    # + 逐页错位浅水印（亮度判据）+ 章级页眉（噪音桶口径，章内 4/4 页、
    # 全书 4/8 页不达 60%——只有桶判据能剔）
    doc = BookDoc("decor.pdf", page_decorator=decor_on_page)
    gray_box = TableStyle([("BACKGROUND", (0, 0), (-1, -1), (0.93, 0.93, 0.93))])
    code_box = Table(
        [[Preformatted('let book = trans_epub::convert("docs/")?;\nbook.write("out.epub")?;',
                       CODE)]],
        colWidths=[120 * mm], style=gray_box, hAlign="LEFT")
    summary_box = Table(
        [[Paragraph("Gray summary box text must stay selectable text, "
                    "not a boxed screenshot.", BODY)]],
        colWidths=[120 * mm], style=gray_box, hAlign="LEFT")
    story = [
        Paragraph("Decor Chapter One", H1),
        code_box,
        Spacer(1, 6),
        summary_box,
        PageBreak(),
        Paragraph("Page two pads chapter one so the bucket evidence reaches "
                  "the per-chapter threshold.", BODY),
        PageBreak(),
        Paragraph("Page three keeps padding chapter one.", BODY),
        PageBreak(),
        Paragraph("Page four closes chapter one.", BODY),
        PageBreak(),
    ]
    doc.cur_chap = 2
    story += [
        Paragraph("Decor Chapter Two", H1),
        Paragraph("Chapter two has its own running head, so each chapter "
                  "bucket must strip its own pattern.", BODY),
        PageBreak(),
        Paragraph("Chapter two page two.", BODY),
        PageBreak(),
        Paragraph("Chapter two page three.", BODY),
        PageBreak(),
        Paragraph("Chapter two page four.", BODY),
    ]
    doc.build(story)


def build_foot():
    # 页脚位置系列夹具（2026-11-02 增）：12 页单章——recto 节名各 2 页（< 3）、
    # verso 章名 6/12 页（< 全书阈值 8）、页码单独成行 6 次（< 8）：文本
    # 两路全不达线；同奇偶各 6 页 ≥ max(3, ceil(3.6)) → 位置系列剔。
    # 机翻书扁平书签小桶漏节脚（Go 第一章 7 处）的复刻
    doc = BookDoc("foot.pdf", page_decorator=foot_on_page)
    story = [Paragraph("Foot Chapter", H1)]
    for i in range(12):
        story.append(Paragraph("Page %d body text stays in the flow while the running "
                               "foot is stripped by position." % (i + 1), BODY))
        if i < 11:
            story.append(PageBreak())
    doc.build(story)


def build_mt():
    # 机翻重排夹具（2026-11-02 增）：译文回填原文本框把小节标题字号拉平到
    # 正文号（10.5，粗体）——字号聚类只剩 20pt 章题一档；粗体独立短行按
    # 上行距（≥2×段落阈）判 h2（字号档数 1 + 1），不看下行距（机翻把标题叠进
    # 下一段是常态）。反例同页：粗体题注（Figure 前缀）、与上段正常行距相接的
    # 粗体 NOTE 标签（定义项形态）都不是标题
    mt_head = ParagraphStyle("mthead", fontName="Helvetica-Bold", fontSize=10.5, leading=15,
                             spaceBefore=10, spaceAfter=6)
    mt_label = ParagraphStyle("mtlabel", fontName="Helvetica-Bold", fontSize=10.5, leading=15,
                              spaceBefore=0, spaceAfter=0)
    tight = ParagraphStyle("tight", parent=BODY, spaceBefore=0)
    doc = BookDoc("mt.pdf")
    story = [
        Paragraph("Machine Translated Chapter", H1),
        Paragraph("Body paragraph one explains why the headings lost their size "
                  "when the translation tool refilled the original text boxes.", BODY),
        Paragraph("Deadlock", mt_head),
        Paragraph("A deadlock is a situation where all concurrent processes are "
                  "waiting on one another forever.", BODY),
        Paragraph("Figure 1-1 Timing demonstration of a deadlock", mt_head),
        Paragraph("The figure caption above is bold and spaced like a heading but "
                  "starts with a caption prefix, so it stays in the paragraph flow.", BODY),
        Paragraph("Livelock", mt_head),
        Paragraph("Livelocks are programs that are actively performing concurrent "
                  "operations without moving the program state forward.", BODY),
        Paragraph("NOTE", mt_label),
        Paragraph("This label is bold but glued to its text at normal leading, so "
                  "it is a definition term, not a heading.", tight),
        Paragraph("Determining Concurrency Safety", mt_head),
        Paragraph("Closing body paragraph keeps the chapter complete.", BODY),
    ]
    doc.build(story)


def build_junk():
    # 非内容图形夹具（2026-11-01 增）：嵌入图高度判据（16×16 圆点/24×16
    # 页码条/288×24 文字条带剔，40×40 真插图留——防过杀钉子）+ 中灰实心
    # 文字框（实心文字框判据：填实但非浅色，专走字符覆盖口径）+ 浅底深
    # 描边空壳（空壳判据）
    doc = BookDoc("junk.pdf")
    hint_box = Table(
        [[Paragraph("Hint box body text is real text and must stay in the "
                    "flow instead of a boxed screenshot.", BODY)]],
        colWidths=[90 * mm],
        style=TableStyle([("BACKGROUND", (0, 0), (-1, -1),
                           colors.Color(0.62, 0.62, 0.66))]),
        hAlign="LEFT")
    shell = Table(
        [[""]],
        colWidths=[90 * mm], rowHeights=[14 * mm],
        style=TableStyle([
            ("BACKGROUND", (0, 0), (-1, -1), (0.95, 0.96, 0.97)),
            ("BOX", (0, 0), (-1, -1), 0.8, colors.Color(0.45, 0.45, 0.55)),
        ]),
        hAlign="LEFT")
    story = [
        Paragraph("Junk Graphics Specimen", H1),
        Image(bullet_png, 16, 16),
        Spacer(1, 4),
        Image(folio_png, 24, 16),
        Spacer(1, 4),
        Image(strip_png, 288, 24),
        Spacer(1, 8),
        Paragraph("A legitimate small figure follows and must survive the "
                  "height filter because it is taller than three text lines.", BODY),
        Image(small_png, 40, 40),
        Spacer(1, 8),
        hint_box,
        Spacer(1, 24),
        shell,
        PageBreak(),
        Paragraph("Second page pads the book so extraction and noise "
                  "stripping have stable evidence to work on.", BODY),
        PageBreak(),
        Paragraph("Third page closes the junk specimen book.", BODY),
    ]
    doc.build(story)


class CardWithCircles(Flowable):
    """SA 卡底复刻（2026-11-02）：近全浅色位图卡（stext 图像块 → fill_image）
    + 0.45pt 发丝线圆圈/连线叠加（stroke_path）——图像块降级后圆圈必须
    以区域截图完整呈现。"""

    def __init__(self, png, w, h):
        super().__init__()
        self.png = png
        self.width = w
        self.height = h

    def wrap(self, availWidth, availHeight):
        return (self.width, self.height)

    def draw(self):
        c = self.canv
        # ImageReader 而非路径串：reportlab 按路径串做 XObject 名摘要，
        # 不同 cwd/盘符写法会让同内容夹具字节漂移；按像素数据摘要才确定
        c.drawImage(ImageReader(self.png), 0, 0, width=self.width, height=self.height)
        c.saveState()
        c.setLineWidth(0.45)
        c.setStrokeColor(colors.Color(0.2, 0.2, 0.2))
        r = 9
        ax, ay = self.width * 0.28, self.height * 0.72
        bx, by = self.width * 0.72, self.height * 0.72
        cx, cy = self.width * 0.5, self.height * 0.28
        for (x, y) in [(ax, ay), (bx, by), (cx, cy)]:
            c.circle(x, y, r, stroke=1, fill=0)
        c.line(ax + r, ay, bx - r, by)
        c.line(ax + r * 0.7, ay - r * 0.7, cx - r * 0.7, cy + r * 0.7)
        c.restoreState()


def build_overlay():
    # 互斥口径夹具（2026-11-02 增）：①0.25pt 细边框壳提示框（Go 讽刺框
    # 复刻——painted 只有边框圈，实心底判据②③够不到，判据⑤剔壳、文字
    # 照常出正文）②近全浅色卡底位图 + 发丝线圆圈叠加（SA 卡底签名——
    # 图像块降级不提空卡资产、圆圈区域截图完整）③紧贴题注的表格（OSTEP
    # 复刻——行让位 + 区域文字剔除：题注在正文、表行不双份）
    doc = BookDoc("overlay.pdf")
    shell = Table(
        [[Paragraph("Aside body text lives in a hairline border shell and "
                    "must stay in the flow, not become a boxed screenshot.",
                    BODY)]],
        colWidths=[80 * mm],
        style=TableStyle([
            ("BOX", (0, 0), (-1, -1), 0.25, colors.Color(0.3, 0.5, 0.8)),
        ]),
        hAlign="LEFT")
    story = [
        Paragraph("Overlay Specimen", H1),
        shell,
        Spacer(1, 24),
        CardWithCircles(card_png, 60 * mm, 78 * mm),
        Spacer(1, 24),
        Paragraph("Table 9.9  Tracking states", BODY),
        Spacer(1, 3),
        Table([["tick", "procA", "procB"],
               ["one", "zk-run", "zk-ready"],
               ["two", "yk-wait", "yk-done"]],
              style=TableStyle([("GRID", (0, 0), (-1, -1), 0.5, "black")]),
              colWidths=[18 * mm, 30 * mm, 30 * mm],
              hAlign="LEFT"),
        PageBreak(),
        Paragraph("Second page pads the book so extraction and noise "
                  "stripping have stable evidence to work on.", BODY),
        PageBreak(),
        Paragraph("Third page closes the overlay specimen book.", BODY),
        PageBreak(),
        Paragraph("Bridge Chapter", H1),
        BridgedShell(),
    ]
    doc.build(story)


class BridgedShell(Flowable):
    """水印桥接复刻（2026-11-02 三缺口轮）：0.25pt 细边框壳（内含一行）+ 浅灰
    斜向色带（机翻水印章的形态，gray 0.94 < 250 入 painted 格）从壳底斜穿
    到下方两行满宽正文——组件 bbox 被撑到吞进两行。期望：核心 = 壳框，两行
    正文留在流（允许同时出现在截图里），壳内行只在截图。"""

    def __init__(self):
        super().__init__()
        self.width = 430
        self.height = 130

    def wrap(self, availWidth, availHeight):
        return (self.width, self.height)

    def draw(self):
        c = self.canv
        c.saveState()
        c.setLineWidth(0.25)
        c.setStrokeColor(colors.Color(0.3, 0.5, 0.8))
        c.rect(0, 80, 360, 45, stroke=1, fill=0)
        c.setFillGray(0)
        c.setFont("Helvetica", 10)
        c.drawString(6, 98, "Shell interior line stays only in the screenshot")
        # 两行正文：宽度须 ≥ 50% 页宽（正文形态线 297.5pt）且止于色带左侧
        #（x<330），色带走文字右侧空白——穿过文字会被字符掩膜切断、桥不起来
        c.setFont("Helvetica", 11)
        for y, text in ((46, "The first body line below the shell must stay in the flow, always."),
                        (28, "The second body line below the shell is prose too and must stay.")):
            w = pdfmetrics.stringWidth(text, "Helvetica", 11)
            assert 298 <= w <= 326, (text, w)
            c.drawString(0, y, text)
        # 斜向浅灰色带：从壳底右段 (330..342, 84) 斜到右下 (430..442, 2)，宽 ~8pt
        c.setFillGray(0.94)
        p = c.beginPath()
        p.moveTo(330, 84)
        p.lineTo(342, 84)
        p.lineTo(442, 2)
        p.lineTo(430, 2)
        p.close()
        c.drawPath(p, fill=1, stroke=0)
        c.restoreState()


if __name__ == "__main__":
    os.makedirs(OUT, exist_ok=True)
    import tempfile
    tmpdir = tempfile.mkdtemp(prefix="trans-epub-pdf-gen-")
    block_png = os.path.join(tmpdir, "block.png")
    page_png = os.path.join(tmpdir, "page.png")
    bullet_png = os.path.join(tmpdir, "bullet.png")
    folio_png = os.path.join(tmpdir, "folio.png")
    strip_png = os.path.join(tmpdir, "strip.png")
    small_png = os.path.join(tmpdir, "small.png")
    card_png = os.path.join(tmpdir, "card.png")
    simple_png(block_png, 320, 160, (200, 120, 40))
    simple_png(page_png, 600, 800, (240, 240, 240))
    simple_png(bullet_png, 32, 32, (60, 60, 70))
    simple_png(folio_png, 48, 32, (90, 90, 100))
    simple_png(strip_png, 576, 48, (40, 40, 48))
    simple_png(small_png, 80, 80, (120, 160, 90))
    simple_png(card_png, 160, 210, (222, 224, 228))
    build_golden()
    build_stress()
    build_zh()
    build_garbled()
    build_cols()
    build_scan()
    build_nobm()
    build_decor()
    build_foot()
    build_mt()
    build_junk()
    build_overlay()
    multi = os.path.join(OUT, "multi")
    os.makedirs(multi, exist_ok=True)
    shutil.copy(os.path.join(OUT, "golden", "golden.pdf"), os.path.join(multi, "a.pdf"))
    shutil.copy(os.path.join(OUT, "golden", "golden.pdf"), os.path.join(multi, "b.pdf"))
    print("fixtures written to", OUT)
