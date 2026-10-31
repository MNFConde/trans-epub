//! 图形区域发现（纯函数核心 + mupdf 渲染出口）：页 pixmap 与文字 quad
//! 粗网格掩码差分的连通域——表格（横竖长直线多）截图 + 放弃语义重建，
//! 其余判矢量插图截图。嵌入位图不在差分面（由 extract 走自己的出口）。

use super::{RawPage, extract::render_png};

/// 分析网格：8pt 见方。
const CELL: f32 = 8.0;
/// 非白判定：任一通道 < 250。
const WHITE: u8 = 250;
/// 区域最小边（pt）。
const MIN_SIDE: f32 = 12.0;
/// 区域最大占比（双维都超则视为整页背景，丢弃）。
const MAX_COVER: f32 = 0.85;
/// 直线判定：区域内连续占比 ≥ 0.7。
const LINE_RUN: f32 = 0.7;
/// 输出位图渲染倍率（72 → 144 dpi）。
const RENDER_SCALE: f32 = 2.0;

pub(crate) enum RegionKind {
    Table,
    Vector,
}

pub(crate) struct Region {
    pub rect: (f32, f32, f32, f32),
    pub kind: RegionKind,
    pub png: Vec<u8>,
}

struct Grid {
    w: usize,
    h: usize,
    cells: Vec<bool>,
}

impl Grid {
    fn get(&self, x: usize, y: usize) -> bool {
        self.cells[y * self.w + x]
    }
}

/// 对一页发现图形区域并渲染 PNG（失败的区域跳过，不留半成品）。
pub(crate) fn detect_page(page: &RawPage, pixmap: &mupdf::Pixmap) -> Vec<Region> {
    let grid = diff_grid(page, pixmap);
    let mut regions = Vec::new();
    for (x0, y0, x1, y1) in components(&grid) {
        let w_pt = (x1 - x0) as f32 * CELL;
        let h_pt = (y1 - y0) as f32 * CELL;
        if w_pt < MIN_SIDE || h_pt < MIN_SIDE {
            continue;
        }
        if w_pt > MAX_COVER * page.width && h_pt > MAX_COVER * page.height {
            continue; // 整页背景
        }
        let kind = classify(&grid, x0, y0, x1, y1);
        let rect = (
            x0 as f32 * CELL,
            y0 as f32 * CELL,
            x1 as f32 * CELL,
            y1 as f32 * CELL,
        );
        match crop_png(pixmap, rect) {
            Ok(png) => regions.push(Region { rect, kind, png }),
            Err(_) => continue,
        }
    }
    regions
}

/// 差分网格：paint = 非白像素，text/image 逐像素掩掉。
/// 粗格掩码会把贴着文字的表格细线一起掩掉、又留字形外抗锯齿残留——
/// 掩码必须落在像素精度（字符框外扩 1px 余量）。
fn diff_grid(page: &RawPage, pixmap: &mupdf::Pixmap) -> Grid {
    let w = ((page.width / CELL).ceil() as usize).max(1);
    let h = ((page.height / CELL).ceil() as usize).max(1);
    let pw = pixmap.width() as usize;
    let ph = pixmap.height() as usize;
    let samples = pixmap.samples();
    let n = pixmap.n() as usize;
    // pt → px 比例（pixmap 72dpi 时为 1，留出缩放空间）
    let sx = pw as f32 / page.width;
    let sy = ph as f32 / page.height;

    let masked = text_image_mask(page, pw, ph, sx, sy);

    // 非掩码非白像素 → 所在 cell
    let mut cells = vec![false; w * h];
    for py in 0..ph {
        let cy = ((py as f32 / sy) / CELL) as usize;
        let cy = cy.min(h - 1);
        let row = py * pw;
        for px in 0..pw {
            if masked[row + px] {
                continue;
            }
            let off = (row + px) * n;
            if samples[off] < WHITE || samples[off + 1] < WHITE || samples[off + 2] < WHITE {
                let cx = ((px as f32 / sx) / CELL) as usize;
                cells[cy * w + cx.min(w - 1)] = true;
            }
        }
    }
    Grid { w, h, cells }
}

/// 像素级文字/图掩码。无 pad：72dpi 下 1px=1pt，表格细线距文字底只有
/// 零点几个 pt，pad 会把规则线整行吃掉；字形外 1px 抗锯齿残影由
/// 12pt 最小区域过滤兜底。
fn text_image_mask(page: &RawPage, pw: usize, ph: usize, sx: f32, sy: f32) -> Vec<bool> {
    let mut masked = vec![false; pw * ph];
    let mark_pt = |masked: &mut Vec<bool>, (x0, y0, x1, y1): (f32, f32, f32, f32)| {
        let px0 = ((x0 * sx).floor() as isize).clamp(0, pw as isize - 1) as usize;
        let px1 = ((x1 * sx).ceil() as isize).clamp(0, pw as isize) as usize;
        let py0 = ((y0 * sy).floor() as isize).clamp(0, ph as isize - 1) as usize;
        let py1 = ((y1 * sy).ceil() as isize).clamp(0, ph as isize) as usize;
        for py in py0..py1 {
            let row = py * pw;
            for px in px0..px1 {
                masked[row + px] = true;
            }
        }
    };
    for line in &page.lines {
        for c in &line.chars {
            mark_pt(
                &mut masked,
                (
                    c.x,
                    line.y - 0.8 * c.size,
                    c.x + c.w,
                    line.y + 0.25 * c.size,
                ),
            );
        }
    }
    for img in &page.images {
        if !img.region {
            mark_pt(&mut masked, (img.x0, img.y0, img.x1, img.y1));
        }
    }
    masked
}

/// 4 邻连通域，行主序扫描 + 定长队列——确定性。返回格子 bbox 列表。
fn components(grid: &Grid) -> Vec<(usize, usize, usize, usize)> {
    let mut seen = vec![false; grid.cells.len()];
    let mut out = Vec::new();
    for start in 0..grid.cells.len() {
        if !grid.cells[start] || seen[start] {
            continue;
        }
        let mut queue = vec![start];
        seen[start] = true;
        let (mut minx, mut miny, mut maxx, mut maxy) = (usize::MAX, usize::MAX, 0, 0);
        let mut head = 0;
        while head < queue.len() {
            let idx = queue[head];
            head += 1;
            let (cx, cy) = (idx % grid.w, idx / grid.w);
            minx = minx.min(cx);
            miny = miny.min(cy);
            maxx = maxx.max(cx);
            maxy = maxy.max(cy);
            for (nx, ny) in [
                (cx.wrapping_sub(1), cy),
                (cx + 1, cy),
                (cx, cy.wrapping_sub(1)),
                (cx, cy + 1),
            ] {
                if nx < grid.w && ny < grid.h {
                    let n = ny * grid.w + nx;
                    if grid.cells[n] && !seen[n] {
                        seen[n] = true;
                        queue.push(n);
                    }
                }
            }
        }
        out.push((minx, miny, maxx + 1, maxy + 1));
    }
    out
}

/// 横竖长直线计数：≥2 条横线且 ≥2 条竖线 → 表格。
fn classify(grid: &Grid, x0: usize, y0: usize, x1: usize, y1: usize) -> RegionKind {
    let w = x1 - x0;
    let h = y1 - y0;
    let mut hlines = 0;
    for y in y0..y1 {
        let mut run = 0;
        let mut best = 0;
        for x in x0..x1 {
            if grid.get(x, y) {
                run += 1;
                best = best.max(run);
            } else {
                run = 0;
            }
        }
        if best as f32 >= LINE_RUN * w as f32 {
            hlines += 1;
        }
    }
    let mut vlines = 0;
    for x in x0..x1 {
        let mut run = 0;
        let mut best = 0;
        for y in y0..y1 {
            if grid.get(x, y) {
                run += 1;
                best = best.max(run);
            } else {
                run = 0;
            }
        }
        if best as f32 >= LINE_RUN * h as f32 {
            vlines += 1;
        }
    }
    if hlines >= 2 && vlines >= 2 {
        RegionKind::Table
    } else {
        RegionKind::Vector
    }
}

/// 区域裁剪 → PNG（重渲染 144dpi，扩 2pt 边）。
fn crop_png(pixmap: &mupdf::Pixmap, rect: (f32, f32, f32, f32)) -> Result<Vec<u8>, String> {
    let scale = RENDER_SCALE;
    let pw = pixmap.width();
    let ph = pixmap.height();
    let n = pixmap.n() as usize;
    let x0 = ((rect.0 - 2.0) * scale).max(0.0) as usize;
    let y0 = ((rect.1 - 2.0) * scale).max(0.0) as usize;
    let x1 = (((rect.2 + 2.0) * scale) as usize).min(pw as usize);
    let y1 = (((rect.3 + 2.0) * scale) as usize).min(ph as usize);
    if x1 <= x0 || y1 <= y0 {
        return Err("empty region".into());
    }
    let w = x1 - x0;
    let h = y1 - y0;
    let mut crop = mupdf::pixmap::Pixmap::new_with_w_h(
        &mupdf::colorspace::Colorspace::device_rgb(),
        w as i32,
        h as i32,
        false,
    )
    .map_err(|e| format!("crop alloc: {e}"))?;
    {
        let src = pixmap.samples();
        let dst = crop.samples_mut();
        let src_stride = pixmap.stride() as usize;
        for row in 0..h {
            let s = ((y0 + row) * src_stride) + x0 * n;
            let d = row * w * 3;
            dst[d..d + w * 3].copy_from_slice(&src[s..s + w * 3]);
        }
    }
    render_png(&crop)
}
