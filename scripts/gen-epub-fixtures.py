#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""epub 前端夹具生成器（毒夹具 + golden 输入样书，套路基 gen-pdf-fixtures.py）。

书单（30-frontends.md「epub 前端」fixture 表）：
  golden/book.epub    合法 EPUB3：nav（含嵌套子条目）、封面（cover-image）、
                      代码块（language-rust）、跨章链接（ch1→ch2#sec）、
                      SVG 包裹图像、脏 CSS/内联样式/epub:type/事件属性
  ep2/ncx-only/ncx-only.epub  合法 EPUB2：OPF2 + toc.ncx（无 nav）
  drm/drm/drm.epub            spine 内容文档被 AES 加密 → DRM 致命轨负例
  drm/font-obf/font-obf.epub  仅字体混淆（IDPF algo）→ 合法，跳过继续
  poison/slip/slip.epub        条目名 ../ 穿越负例
  poison/dup/dup.epub          重复条目名负例（zip 写侧无法构造，此处手拼）
  poison/toomany/toomany.epub  条目数超限（4097 > 4096）
  poison/bomb/bomb.epub        压缩炸弹：实际解压 300MiB > 256MiB 兜底限额
                              （central directory 声明改小为 100MiB 骗过准入）
  poison/truncated/truncated.epub 截断 zip 负例
  poison/no-container/no-container.epub  无 container.xml → probe NoMatch
  poison/no-opf/no-opf.epub    container.xml 指向的 OPF 缺失 → 致命轨
  poison/no-spine/no-spine.epub        OPF 无 spine → 致命轨
  poison/missing-chapter/missing-chapter.epub spine 引用不存在的章 → 单章 warning 跳过
  poison/all-missing/all-missing.epub  全部章缺失 → 致命轨
  poison/missing-asset/missing-asset.epub  正文引用不存在的图片 → Missing + warning
  poison/linear/linear.epub    linear="no" 条目 → 跳过 + 汇总 warning
  multi/{a,b}.epub            双 .epub → probe NoMatch

确定性口径：ZipInfo 固定 date_time=(1980,1,1,0,0,0)、create_system=3、
固定 compresslevel；产物**一次性入库钉字节**（zip 字节跨 zlib 版本再生
可能漂移，再生需 diff 人工审）。运行（Windows 侧 uv，与 pdf 夹具同规）：
  uv run --no-project python scripts/gen-epub-fixtures.py
一次性生成，非门禁。
"""

import os
import struct
import zipfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.normpath(os.path.join(
    HERE, "..", "crates", "trans-epub-core", "tests", "fixtures", "epub"))
DT = (1980, 1, 1, 0, 0, 0)

MIMETYPE = b"application/epub+zip"

CONTAINER = (b'<?xml version="1.0" encoding="utf-8"?>\n'
             b'<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">\n'
             b'  <rootfiles>\n'
             b'    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>\n'
             b'  </rootfiles>\n'
             b'</container>\n')

SVG = (b'<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8">'
       b'<rect width="8" height="8" fill="#0366d6"/></svg>')


def png_bytes(width=48, height=64):
    """纯红 PNG（确定性：固定 zlib level）。尺寸够大以便封面页通过
    mutool 非空白冒烟（1x1 封面渲染后整页近白，2026-12-24 CI 实证）。"""
    def chunk(typ, data):
        return (struct.pack(">I", len(data)) + typ + data
                + struct.pack(">I", zlib.crc32(typ + data) & 0xFFFFFFFF))
    row = b"\x00" + b"\xff\x00\x00" * width
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    idat = zlib.compress(row * height, 9)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr)
            + chunk(b"IDAT", idat) + chunk(b"IEND", b""))


def opf3(title, manifest_items, spine_items, authors=("Alice", "Carol")):
    """EPUB3 package 文档。manifest_items: [(id, href, mt, props)]。"""
    lines = [
        '<?xml version="1.0" encoding="utf-8"?>',
        '<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">',
        '  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">',
        '    <dc:title>%s</dc:title>' % title,
    ]
    for a in authors:
        lines.append('    <dc:creator>%s</dc:creator>' % a)
    lines += [
        '    <dc:language>en</dc:language>',
        '    <dc:description>trans-epub epub-frontend fixture</dc:description>',
        '  </metadata>',
        '  <manifest>',
    ]
    for iid, href, mt, props in manifest_items:
        p = ' properties="%s"' % props if props else ""
        lines.append('    <item id="%s" href="%s" media-type="%s"%s/>' % (iid, href, mt, p))
    lines.append('  </manifest>')
    lines.append('  <spine>')
    for idref, linear in spine_items:
        lin = "" if linear else ' linear="no"'
        lines.append('    <itemref idref="%s"%s/>' % (idref, lin))
    lines += ['  </spine>', '</package>']
    return ("\n".join(lines) + "\n").encode()


def nav_xml(toc_items):
    """EPUB3 nav。toc_items: [(href, title, children)]，children 同构。"""
    def li(items, indent):
        out = []
        for href, title, children in items:
            out.append("%s<li><a href=\"%s\">%s</a>" % (" " * indent, href, title))
            if children:
                out.append("%s  <ol>" % (" " * indent))
                out += li(children, indent + 4)
                out.append("%s  </ol>" % (" " * indent))
            out.append("%s</li>" % (" " * indent))
        return out
    body = "\n".join([
        '<?xml version="1.0" encoding="utf-8"?>',
        '<html xmlns="http://www.w3.org/1999/xhtml" '
        'xmlns:epub="http://www.idpf.org/2007/ops">',
        '<head><title>Contents</title></head>',
        '<body>',
        '  <nav epub:type="toc" id="toc">',
        '    <h1>Contents</h1>',
        '    <ol>',
    ] + li(toc_items, 6) + [
        '    </ol>',
        '  </nav>',
        '</body>',
        '</html>',
    ])
    return (body + "\n").encode()


def xhtml(body):
    return (('<?xml version="1.0" encoding="utf-8"?>\n'
             '<html xmlns="http://www.w3.org/1999/xhtml">\n'
             '<head><title>x</title></head>\n'
             '<body>\n%s\n</body>\n</html>\n') % body).encode()


def write_epub(relpath, entries):
    """entries: [(name, bytes, compress_type)]；确定性见模块 docstring。"""
    path = os.path.join(OUT, relpath)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with zipfile.ZipFile(path, "w") as z:
        for name, data, comp in entries:
            info = zipfile.ZipInfo(name, date_time=DT)
            info.compress_type = comp
            info.create_system = 3
            info.external_attr = 0o600 << 16
            z.writestr(info, data, compress_type=comp)


def patch_central_size(path, entry_name, new_uncompressed):
    """把指定条目 central directory 的 uncompressed size 改小（骗过准入层的
    声明总量校验，实际解压超限由兜底层拦下——毒例 bomb.epub 专用）。"""
    with open(path, "rb") as f:
        data = bytearray(f.read())
    needle = b"PK\x01\x02"
    i = 0
    hits = 0
    while i < len(data) - 46:
        if data[i:i + 4] == needle:
            name_len = struct.unpack_from("<H", data, i + 28)[0]
            name = data[i + 46:i + 46 + name_len].decode("utf-8", "replace")
            if name == entry_name:
                struct.pack_into("<I", data, i + 24, new_uncompressed)
                hits += 1
            i += 46 + name_len
        else:
            i += 1
    assert hits == 1, "expect exactly one central header patched: %s" % entry_name
    with open(path, "wb") as f:
        f.write(bytes(data))


def main():
    os.makedirs(OUT, exist_ok=True)
    png = png_bytes()

    # ---- golden/book.epub：合法 EPUB3 全路径样书 ----
    ch1 = xhtml(
        '  <h1 style="margin-top: 2em" epub:type="chapter">Chapter One</h1>\n'
        '  <p class="lead" onclick="evil()">Dirty <span epub:type="fiction">text</span>'
        ' with a cross link to <a href="ch2.xhtml#sec">chapter two</a>.</p>\n'
        '  <style>.lead { color: rebeccapurple }</style>\n'
        '  <script>alert(1)</script>\n'
        '  <p><img src="../Images/a.png" alt="inline" width="4" height="4"/></p>\n'
        # svg 是 body 直接子元素——EPUB XHTML 内容模型不允许 svg 嵌在 p 内
        #（epubcheck RSC-005 实证，2026-11-20）
        '  <svg width="8" height="8"><image href="../Images/c.svg"/></svg>'
    )
    ch2 = xhtml(
        '  <h1>Chapter Two</h1>\n'
        '  <h2 id="sec">Section</h2>\n'
        '  <pre><code class="language-rust">fn main() { let x = 1; }</code></pre>\n'
        '  <p>Back to <a href="ch1.xhtml">chapter one</a>.</p>'
    )
    ch3 = xhtml('  <h1>Chapter Three</h1>\n  <p>Nested toc child.</p>')
    css = b"body { color: rebeccapurple }\n"
    golden_opf = opf3(
        "Sample EPUB Book",
        [
            ("nav", "nav.xhtml", "application/xhtml+xml", "nav"),
            ("c1", "Text/ch1.xhtml", "application/xhtml+xml", ""),
            ("c2", "Text/ch2.xhtml", "application/xhtml+xml", ""),
            ("c3", "Text/ch3.xhtml", "application/xhtml+xml", ""),
            ("css", "Styles/main.css", "text/css", ""),
            ("cover", "Images/cover.png", "image/png", "cover-image"),
            ("img-a", "Images/a.png", "image/png", ""),
            ("img-c", "Images/c.svg", "image/svg+xml", ""),
        ],
        [("c1", True), ("c2", True), ("c3", True)],
    )
    golden_nav = nav_xml([
        ("Text/ch1.xhtml", "Chapter One", []),
        ("Text/ch2.xhtml", "Chapter Two", [
            ("Text/ch3.xhtml", "Chapter Three", []),
        ]),
    ])
    write_epub("golden/book.epub", [
        ("mimetype", MIMETYPE, zipfile.ZIP_STORED),
        ("META-INF/container.xml", CONTAINER, zipfile.ZIP_DEFLATED),
        ("OEBPS/content.opf", golden_opf, zipfile.ZIP_DEFLATED),
        ("OEBPS/nav.xhtml", golden_nav, zipfile.ZIP_DEFLATED),
        ("OEBPS/Text/ch1.xhtml", ch1, zipfile.ZIP_DEFLATED),
        ("OEBPS/Text/ch2.xhtml", ch2, zipfile.ZIP_DEFLATED),
        ("OEBPS/Text/ch3.xhtml", ch3, zipfile.ZIP_DEFLATED),
        ("OEBPS/Styles/main.css", css, zipfile.ZIP_DEFLATED),
        ("OEBPS/Images/cover.png", png, zipfile.ZIP_DEFLATED),
        ("OEBPS/Images/a.png", png, zipfile.ZIP_DEFLATED),
        ("OEBPS/Images/c.svg", SVG, zipfile.ZIP_DEFLATED),
    ])

    # ---- ep2/ncx-only.epub：合法 EPUB2 ----
    ep2_opf = (b'<?xml version="1.0" encoding="utf-8"?>\n'
               b'<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="uid">\n'
               b'  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">\n'
               b'    <dc:title>Legacy EPUB2</dc:title>\n'
               b'    <dc:language>en</dc:language>\n'
               b'    <meta name="cover" content="img1"/>\n'
               b'  </metadata>\n'
               b'  <manifest>\n'
               b'    <item id="ncx" href="toc.ncx" media-type="application/x-dtbncx"/>\n'
               b'    <item id="p1" href="Text/p1.htm" media-type="text/html"/>\n'
               b'    <item id="p2" href="Text/p2.htm" media-type="text/html"/>\n'
               b'    <item id="img1" href="Images/cover.png" media-type="image/png"/>\n'
               b'  </manifest>\n'
               b'  <spine toc="ncx">\n'
               b'    <itemref idref="p1"/>\n'
               b'    <itemref idref="p2"/>\n'
               b'  </spine>\n'
               b'</package>\n')
    ep2_ncx = (b'<?xml version="1.0" encoding="utf-8"?>\n'
               b'<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">\n'
               b'  <head/><docTitle><text>Legacy EPUB2</text></docTitle>\n'
               b'  <navMap>\n'
               b'    <navPoint id="n1" playOrder="1">\n'
               b'      <navLabel><text>Page One</text></navLabel>\n'
               b'      <content src="Text/p1.htm"/>\n'
               b'    </navPoint>\n'
               b'    <navPoint id="n2" playOrder="2">\n'
               b'      <navLabel><text>Page Two</text></navLabel>\n'
               b'      <content src="Text/p2.htm"/>\n'
               b'      <navPoint id="n2a" playOrder="3">\n'
               b'        <navLabel><text>Deep &amp; Nested</text></navLabel>\n'
               b'        <content src="Text/p2.htm#x"/>\n'
               b'      </navPoint>\n'
               b'    </navPoint>\n'
               b'  </navMap>\n'
               b'</ncx>\n')
    write_epub("ep2/ncx-only/ncx-only.epub", [
        ("mimetype", MIMETYPE, zipfile.ZIP_STORED),
        ("META-INF/container.xml", CONTAINER, zipfile.ZIP_DEFLATED),
        ("OEBPS/content.opf", ep2_opf, zipfile.ZIP_DEFLATED),
        ("OEBPS/toc.ncx", ep2_ncx, zipfile.ZIP_DEFLATED),
        ("OEBPS/Text/p1.htm", xhtml('<h1>Page One</h1><p>Legacy.</p>'), zipfile.ZIP_DEFLATED),
        ("OEBPS/Text/p2.htm", xhtml('<h1>Page Two</h1><h3 id="x">Deep</h3>'), zipfile.ZIP_DEFLATED),
        ("OEBPS/Images/cover.png", png, zipfile.ZIP_DEFLATED),
    ])

    # ---- drm/：加密面两态 ----
    encryption_drm = (b'<?xml version="1.0" encoding="utf-8"?>\n'
                      b'<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container"\n'
                      b'    xmlns:enc="http://www.w3.org/2001/04/xmlenc#">\n'
                      b'  <enc:EncryptedData>\n'
                      b'    <enc:EncryptionMethod Algorithm="http://www.w3.org/2001/04/xmlenc#aes256-cbc"/>\n'
                      b'    <enc:CipherData><enc:CipherReference URI="OEBPS/Text/ch1.xhtml"/></enc:CipherData>\n'
                      b'  </enc:EncryptedData>\n'
                      b'</encryption>\n')
    encryption_font = (b'<?xml version="1.0" encoding="utf-8"?>\n'
                       b'<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container"\n'
                       b'    xmlns:enc="http://www.w3.org/2001/04/xmlenc#">\n'
                       b'  <enc:EncryptedData>\n'
                       b'    <enc:EncryptionMethod Algorithm="http://www.idpf.org/2008/embedding"/>\n'
                       b'    <enc:CipherData><enc:CipherReference URI="OEBPS/Fonts/main.otf"/></enc:CipherData>\n'
                       b'  </enc:EncryptedData>\n'
                       b'</encryption>\n')
    base_book = [
        ("mimetype", MIMETYPE, zipfile.ZIP_STORED),
        ("META-INF/container.xml", CONTAINER, zipfile.ZIP_DEFLATED),
        ("OEBPS/content.opf", opf3("DRM Sample", [
            ("c1", "Text/ch1.xhtml", "application/xhtml+xml", ""),
        ], [("c1", True)]), zipfile.ZIP_DEFLATED),
        ("OEBPS/Text/ch1.xhtml", xhtml('<h1>Encrypted Book</h1><p>content</p>'), zipfile.ZIP_DEFLATED),
    ]
    write_epub("drm/drm/drm.epub", base_book + [
        ("META-INF/encryption.xml", encryption_drm, zipfile.ZIP_DEFLATED),
    ])
    write_epub("drm/font-obf/font-obf.epub", base_book + [
        ("OEBPS/Fonts/main.otf", b"\x00OTF-fake-bytes", zipfile.ZIP_DEFLATED),
        ("META-INF/encryption.xml", encryption_font, zipfile.ZIP_DEFLATED),
    ])

    # ---- poison/：畸形与违例负例 ----
    write_epub("poison/slip/slip.epub", [
        ("mimetype", MIMETYPE, zipfile.ZIP_STORED),
        ("../slip.txt", b"escape", zipfile.ZIP_DEFLATED),
    ])
    # 重复条目名：zip 7.x central directory 以名字为键 IndexMap 解析即
    # 去重——本毒例钉"名字混淆已被 crate 消化、转换继续"（转换层无感）
    path = os.path.join(OUT, "poison", "dup", "dup.epub")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    dup_opf = opf3("Dup Sample", [
        ("c1", "ch.xhtml", "application/xhtml+xml", ""),
    ], [("c1", True)])
    with zipfile.ZipFile(path, "w") as z:
        for name, data, comp in [
            ("mimetype", MIMETYPE, zipfile.ZIP_STORED),
            ("META-INF/container.xml", CONTAINER, zipfile.ZIP_DEFLATED),
            ("OEBPS/content.opf", dup_opf, zipfile.ZIP_DEFLATED),
            ("OEBPS/ch.xhtml", xhtml("<h1>Dup</h1>"), zipfile.ZIP_DEFLATED),
            ("OEBPS/a.txt", b"first", zipfile.ZIP_DEFLATED),
            ("OEBPS/a.txt", b"second", zipfile.ZIP_DEFLATED),
        ]:
            info = zipfile.ZipInfo(name, date_time=DT)
            info.compress_type = comp
            info.create_system = 3
            info.external_attr = 0o600 << 16
            z.writestr(info, data, compress_type=comp)

    entries = [("mimetype", MIMETYPE, zipfile.ZIP_STORED)]
    entries += [("e%d.txt" % i, b"x", zipfile.ZIP_DEFLATED) for i in range(4096)]
    write_epub("poison/toomany/toomany.epub", entries)  # 4097 条 > 4096

    bomb_opf = opf3("Bomb Sample", [
        ("c1", "Text/big.xhtml", "application/xhtml+xml", ""),
    ], [("c1", True)])
    bomb = os.path.join(OUT, "poison", "bomb", "bomb.epub")
    os.makedirs(os.path.dirname(bomb), exist_ok=True)
    with zipfile.ZipFile(bomb, "w") as z:
        for name, data, comp in [
            ("mimetype", MIMETYPE, zipfile.ZIP_STORED),
            ("META-INF/container.xml", CONTAINER, zipfile.ZIP_DEFLATED),
            ("OEBPS/content.opf", bomb_opf, zipfile.ZIP_DEFLATED),
        ]:
            info = zipfile.ZipInfo(name, date_time=DT)
            info.compress_type = comp
            info.create_system = 3
            info.external_attr = 0o600 << 16
            z.writestr(info, data, compress_type=comp)
        # 炸弹必须被 spine 引用才会被读取——兜底层按实际解压字节累计拦下
        info = zipfile.ZipInfo("OEBPS/Text/big.xhtml", date_time=DT)
        info.compress_type = zipfile.ZIP_DEFLATED
        info.create_system = 3
        info.external_attr = 0o600 << 16
        z.writestr(info, b"\x00" * (300 * 1024 * 1024), compresslevel=9)
    patch_central_size(bomb, "OEBPS/Text/big.xhtml", 100 * 1024 * 1024)  # 骗过准入，兜底层拦

    full = os.path.join(OUT, "golden", "book.epub")
    with open(full, "rb") as f:
        raw = f.read()
    trunc = os.path.join(OUT, "poison", "truncated", "truncated.epub")
    os.makedirs(os.path.dirname(trunc), exist_ok=True)
    with open(trunc, "wb") as f:
        f.write(raw[: int(len(raw) * 0.7)])

    write_epub("poison/no-container/no-container.epub", [
        ("mimetype", MIMETYPE, zipfile.ZIP_STORED),
        ("Text/ch1.xhtml", xhtml("<p>orphan</p>"), zipfile.ZIP_DEFLATED),
    ])
    write_epub("poison/no-opf/no-opf.epub", [
        ("mimetype", MIMETYPE, zipfile.ZIP_STORED),
        ("META-INF/container.xml", CONTAINER, zipfile.ZIP_DEFLATED),
    ])
    write_epub("poison/no-spine/no-spine.epub", [
        ("mimetype", MIMETYPE, zipfile.ZIP_STORED),
        ("META-INF/container.xml", CONTAINER, zipfile.ZIP_DEFLATED),
        ("OEBPS/content.opf", opf3("No Spine", [
            ("c1", "Text/ch1.xhtml", "application/xhtml+xml", ""),
        ], []), zipfile.ZIP_DEFLATED),
        ("OEBPS/Text/ch1.xhtml", xhtml("<p>unreachable</p>"), zipfile.ZIP_DEFLATED),
    ])
    write_epub("poison/missing-chapter/missing-chapter.epub", [
        ("mimetype", MIMETYPE, zipfile.ZIP_STORED),
        ("META-INF/container.xml", CONTAINER, zipfile.ZIP_DEFLATED),
        ("OEBPS/content.opf", opf3("Missing Chapter", [
            ("c1", "Text/ch1.xhtml", "application/xhtml+xml", ""),
            ("c2", "Text/ch2.xhtml", "application/xhtml+xml", ""),
        ], [("c1", True), ("c2", True)]), zipfile.ZIP_DEFLATED),
        ("OEBPS/Text/ch1.xhtml", xhtml("<h1>Only One</h1><p>ch2 absent</p>"), zipfile.ZIP_DEFLATED),
    ])
    write_epub("poison/all-missing/all-missing.epub", [
        ("mimetype", MIMETYPE, zipfile.ZIP_STORED),
        ("META-INF/container.xml", CONTAINER, zipfile.ZIP_DEFLATED),
        ("OEBPS/content.opf", opf3("All Missing", [
            ("c1", "Text/ch1.xhtml", "application/xhtml+xml", ""),
            ("c2", "Text/ch2.xhtml", "application/xhtml+xml", ""),
        ], [("c1", True), ("c2", True)]), zipfile.ZIP_DEFLATED),
    ])
    write_epub("poison/missing-asset/missing-asset.epub", [
        ("mimetype", MIMETYPE, zipfile.ZIP_STORED),
        ("META-INF/container.xml", CONTAINER, zipfile.ZIP_DEFLATED),
        ("OEBPS/content.opf", opf3("Missing Asset", [
            ("c1", "Text/ch1.xhtml", "application/xhtml+xml", ""),
        ], [("c1", True)]), zipfile.ZIP_DEFLATED),
        ("OEBPS/Text/ch1.xhtml",
         xhtml('<h1>One</h1><p><img src="../Images/gone.png" alt="gone"/></p>'),
         zipfile.ZIP_DEFLATED),
    ])
    write_epub("poison/linear/linear.epub", [
        ("mimetype", MIMETYPE, zipfile.ZIP_STORED),
        ("META-INF/container.xml", CONTAINER, zipfile.ZIP_DEFLATED),
        ("OEBPS/content.opf", opf3("Linear Sample", [
            ("c1", "Text/ch1.xhtml", "application/xhtml+xml", ""),
            ("c2", "Text/ch2.xhtml", "application/xhtml+xml", ""),
        ], [("c1", True), ("c2", False)]), zipfile.ZIP_DEFLATED),
        ("OEBPS/Text/ch1.xhtml", xhtml("<h1>Main Flow</h1><p>kept</p>"), zipfile.ZIP_DEFLATED),
        ("OEBPS/Text/ch2.xhtml", xhtml("<h1>Auxiliary</h1><p>skipped</p>"), zipfile.ZIP_DEFLATED),
    ])

    # ---- multi/：probe 0/≥2 负例 ----
    mini = [
        ("mimetype", MIMETYPE, zipfile.ZIP_STORED),
        ("META-INF/container.xml", CONTAINER, zipfile.ZIP_DEFLATED),
        ("OEBPS/content.opf", opf3("Mini", [
            ("c1", "ch.xhtml", "application/xhtml+xml", ""),
        ], [("c1", True)]), zipfile.ZIP_DEFLATED),
        ("OEBPS/ch.xhtml", xhtml("<h1>Mini</h1>"), zipfile.ZIP_DEFLATED),
    ]
    write_epub("multi/a.epub", mini)
    write_epub("multi/b.epub", mini)

    print("epub fixtures written to", OUT)


if __name__ == "__main__":
    main()
