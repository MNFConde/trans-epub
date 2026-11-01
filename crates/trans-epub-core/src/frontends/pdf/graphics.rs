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
/// 浅底装饰判据：组件全部 painted 格子的主导亮度带 ≥ 6（≥192/255）。
const LIGHT_BAND: u8 = 6;

#[derive(Debug)]
pub(crate) enum RegionKind {
    Table,
    Vector,
}

pub(crate) struct Region {
    pub rect: (f32, f32, f32, f32),
    pub kind: RegionKind,
    pub png: Vec<u8>,
    /// 组件内 painted 格子主导亮度带的最小值（0-7）——装饰判据输入。
    pub min_band: u8,
}

struct Grid {
    w: usize,
    h: usize,
    cells: Vec<bool>,
    /// painted 格子的主导亮度带（0-7，painted 像素众数带、并列取较低带）；
    /// 未 painted = 8。取主导而非最暗：字形外抗锯齿残影是暗像素，
    /// 逐格取最暗会让灰底框混入暗带、浅底判据失效。
    band: Vec<u8>,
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
    for ((x0, y0, x1, y1), min_band) in components(&grid) {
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
            Ok(png) => regions.push(Region {
                rect,
                kind,
                png,
                min_band,
            }),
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

    // 非掩码非白像素 → 所在 cell（记录亮度带直方图）
    let mut cells = vec![false; w * h];
    let mut hist = vec![[0u16; 8]; w * h];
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
                let cx = cx.min(w - 1);
                cells[cy * w + cx] = true;
                // 亮度带 = 最暗通道高 5 位（8 带）；144dpi 下格 16×16px，
                // 直方图 u16 容纳
                let min_ch = samples[off].min(samples[off + 1]).min(samples[off + 2]);
                hist[cy * w + cx][(min_ch >> 5) as usize] += 1;
            }
        }
    }
    let band = hist.iter().map(dominant_band).collect();
    Grid {
        w,
        h,
        cells,
        band,
    }
}

/// 主导亮度带：painted 像素众数带，并列取较低带（确定性）；无 painted → 8。
fn dominant_band(hist: &[u16; 8]) -> u8 {
    let mut best = 8u8;
    let mut best_n = 0u16;
    for (b, &n) in hist.iter().enumerate() {
        if n > best_n {
            best_n = n;
            best = b as u8;
        }
    }
    best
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

/// 4 邻连通域，行主序扫描 + 定长队列——确定性。返回（格子 bbox, 组件
/// 内主导亮度带最小值）。
fn components(grid: &Grid) -> Vec<((usize, usize, usize, usize), u8)> {
    let mut seen = vec![false; grid.cells.len()];
    let mut out = Vec::new();
    for start in 0..grid.cells.len() {
        if !grid.cells[start] || seen[start] {
            continue;
        }
        let mut queue = vec![start];
        seen[start] = true;
        let (mut minx, mut miny, mut maxx, mut maxy) = (usize::MAX, usize::MAX, 0, 0);
        let mut min_band = 8u8;
        let mut head = 0;
        while head < queue.len() {
            let idx = queue[head];
            head += 1;
            let (cx, cy) = (idx % grid.w, idx / grid.w);
            minx = minx.min(cx);
            miny = miny.min(cy);
            maxx = maxx.max(cx);
            maxy = maxy.max(cy);
            min_band = min_band.min(grid.band[idx]);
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
        out.push(((minx, miny, maxx + 1, maxy + 1), min_band));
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

/// 规范化矩形键：8pt 格取整——同位水印跨页对齐到同一键（确定性）。
fn decor_key(rect: (f32, f32, f32, f32)) -> (i32, i32, i32, i32) {
    (
        (rect.0 / 8.0).round() as i32,
        (rect.1 / 8.0).round() as i32,
        (rect.2 / 8.0).round() as i32,
        (rect.3 / 8.0).round() as i32,
    )
}

/// 重复判据阈值：max(3, ceil(60% 页数))——与噪音剔除同形。
fn repeat_threshold(page_count: usize) -> u32 {
    std::cmp::max(3, (page_count * 6).div_ceil(10) as u32)
}

/// 装饰过滤（纯函数，10-contracts「图形区域装饰过滤」）：组件全部 painted
/// 格子主导带 ≥ [`LIGHT_BAND`]（浅底纹/浅水印）或规范化矩形跨页出现
/// ≥ max(3, 60% 页数)（页花饰/每页同位水印，含深色）→ 判装饰剔除，
/// 不截图。返回（保留区域按页, 剔除总数）。
pub(crate) fn filter_decor(
    page_regions: Vec<Vec<Region>>,
    page_count: usize,
) -> (Vec<Vec<Region>>, usize) {
    let mut counts: std::collections::BTreeMap<(i32, i32, i32, i32), u32> = Default::default();
    for regs in &page_regions {
        for r in regs {
            *counts.entry(decor_key(r.rect)).or_insert(0) += 1;
        }
    }
    let threshold = repeat_threshold(page_count);
    let mut skipped = 0usize;
    let kept: Vec<Vec<Region>> = page_regions
        .into_iter()
        .map(|regs| {
            regs.into_iter()
                .filter(|r| {
                    let decor =
                        r.min_band >= LIGHT_BAND || counts[&decor_key(r.rect)] >= threshold;
                    if decor {
                        skipped += 1;
                    }
                    !decor
                })
                .collect()
        })
        .collect();
    (kept, skipped)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn region(rect: (f32, f32, f32, f32), min_band: u8) -> Region {
        Region {
            rect,
            kind: RegionKind::Vector,
            png: vec![],
            min_band,
        }
    }

    #[test]
    fn decor_key_rounds_to_8pt_grid() {
        assert_eq!(decor_key((100.4, 99.6, 300.9, 140.2)), (13, 12, 38, 18));
        assert_eq!(decor_key((0.0, 0.0, 8.0, 8.0)), (0, 0, 1, 1));
    }

    #[test]
    fn light_tint_and_same_position_repeats_are_decor() {
        // 6 页：页 0/1 浅底摘要框（亮度判据）；页 2-5 同位深色水印（重复判据，
        // 阈值 max(3, ceil(6×0.6))=4）；页 5 另有深色单发插图 → 保留
        let pages = vec![
            vec![region((100.0, 100.0, 300.0, 140.0), 7)],
            vec![region((100.0, 100.0, 300.0, 140.0), 7)],
            vec![region((40.0, 40.0, 64.0, 64.0), 1)],
            vec![region((40.0, 40.0, 64.0, 64.0), 1)],
            vec![region((40.0, 40.0, 64.0, 64.0), 1)],
            vec![
                region((40.0, 40.0, 64.0, 64.0), 1),
                region((200.0, 500.0, 260.0, 560.0), 2),
            ],
        ];
        let (kept, skipped) = filter_decor(pages, 6);
        assert_eq!(skipped, 6, "两个浅底 + 四个同位深色水印: {skipped}");
        assert_eq!(kept[0].len(), 0, "浅底摘要框剔除");
        assert_eq!(kept[2].len(), 0, "同位水印剔除");
        assert_eq!(kept[5].len(), 1, "深色单发插图保留");
    }

    #[test]
    fn dark_unique_region_survives_below_repeat_threshold() {
        // 3 页各一处深色区域：阈值 max(3, 2)=3，各只出现 1 次 → 全保留
        let pages = vec![
            vec![region((10.0, 10.0, 50.0, 50.0), 0)],
            vec![region((60.0, 10.0, 100.0, 50.0), 0)],
            vec![region((110.0, 10.0, 150.0, 50.0), 0)],
        ];
        let (kept, skipped) = filter_decor(pages, 3);
        assert_eq!(skipped, 0);
        assert_eq!(kept.iter().map(|v| v.len()).sum::<usize>(), 3);
    }

    #[test]
    fn light_watermark_at_unique_positions_caught_by_luminance_only() {
        // 逐页错位的浅色水印：重复判据抓不到（键各不相同），亮度判据兜住
        let pages = (0..5)
            .map(|i| {
                vec![region(
                    (30.0 + i as f32 * 40.0, 700.0, 60.0 + i as f32 * 40.0, 730.0),
                    7,
                )]
            })
            .collect();
        let (kept, skipped) = filter_decor(pages, 5);
        assert_eq!(skipped, 5, "浅色水印全靠亮度带剔除");
        assert!(kept.iter().all(|v| v.is_empty()));
    }
}

