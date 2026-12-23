//! 图形区域发现（纯函数核心 + mupdf 渲染出口）：页 pixmap 与文字 quad
//! 粗网格掩码差分的连通域——表格（横竖长直线多）截图 + 放弃语义重建，
//! 其余判矢量插图截图。嵌入位图不在差分面（由 extract 走自己的出口）。

use super::{RawChar, RawLine, RawPage, extract::render_png};

/// 对一页发现图形区域并渲染 PNG（失败的区域跳过，不留半成品）。
/// 返回（区域列表, diag 诊断行）。
pub(crate) fn detect_page(
    page: &RawPage,
    pixmap: &mupdf::Pixmap,
    page_no: usize,
) -> (Vec<Region>, Vec<String>) {
    let mut diag = Vec::new();
    let grid = diff_grid(page, pixmap);
    let mut regions = Vec::new();
    for ((x0, y0, x1, y1), light_frac, painted_frac, dark_frac) in components(&grid) {
        let w_pt = (x1 - x0) as f32 * CELL;
        let h_pt = (y1 - y0) as f32 * CELL;
        if w_pt < MIN_SIDE || h_pt < MIN_SIDE {
            continue;
        }
        if w_pt > MAX_COVER * page.width && h_pt > MAX_COVER * page.height {
            continue; // 整页背景
        }
        let kind = classify(&grid, x0, y0, x1, y1);
        let cell_rect = (
            x0 as f32 * CELL,
            y0 as f32 * CELL,
            x1 as f32 * CELL,
            y1 as f32 * CELL,
        );
        let (rect, yields) = snap_region(cell_rect, page);
        if yields > 0 {
            diag.push(format!(
                "pdf p{page_no} snap ({:.0},{:.0},{:.0},{:.0})→({:.0},{:.0},{:.0},{:.0}) 让位 {yields} 行",
                cell_rect.0, cell_rect.1, cell_rect.2, cell_rect.3,
                rect.0, rect.1, rect.2, rect.3
            ));
        }
        let char_cov = char_coverage(rect, page);
        let (ring_ratio, interior_frac) = ring_stats(&grid, (x0, y0, x1, y1));
        let core = run_core(&grid, (x0, y0, x1, y1))
            .and_then(|c| clamp_rect(cells_rect(c), rect))
            .unwrap_or(rect);
        if core != rect {
            diag.push(format!(
                "pdf p{page_no} core ({:.0},{:.0},{:.0},{:.0})→({:.0},{:.0},{:.0},{:.0})",
                rect.0, rect.1, rect.2, rect.3, core.0, core.1, core.2, core.3
            ));
        }
        match crop_png(pixmap, rect) {
            Ok(png) => regions.push(Region {
                rect,
                core,
                kind,
                png,
                light_frac,
                painted_frac,
                char_cov,
                ring_ratio,
                interior_frac,
                dark_frac,
                inner_ink_structs: interior_ink_structs(&grid, (x0, y0, x1, y1)),
            }),
            Err(_) => continue,
        }
    }
    (regions, diag)
}

/// 字符框（掩膜与字符覆盖共用口径）：x..x+w、y-0.88×size..y+0.25×size。
/// 上沿 0.88 盖住 CJK 字形上沿（~0.86×size）——0.8 时代每行 CJK 顶部
/// 泄 ~0.7pt 墨迹、8pt 整格被画，与相邻表格线/题注桥接（OSTEP 题注
/// 截半入图、Go C 形组件的根因，2026-11-02 修正）。
fn char_box(line_y: f32, c: &RawChar) -> (f32, f32, f32, f32) {
    (
        c.x,
        line_y - TOP_FACTOR * c.size,
        c.x + c.w,
        line_y + BOTTOM_FACTOR * c.size,
    )
}

/// 字符框上沿系数（×字号）：≥ CJK 字形上沿 ~0.86。
const TOP_FACTOR: f32 = 0.88;
/// 字符框下沿系数（×字号）：Latin 下伸部 ~0.2，留 0.05 余量。
const BOTTOM_FACTOR: f32 = 0.25;

/// 行矩形（行让位与正文剔除共用口径）：首字符 x..末字符 x+w、
/// y-max(size)..y（与 structure.rs Item::rect 的行支路一致）。
pub(crate) fn line_rect(line: &RawLine) -> (f32, f32, f32, f32) {
    let x0 = line.chars.first().map_or(0.0, |c| c.x);
    let x1 = line.chars.last().map_or(0.0, |c| c.x + c.w);
    let top = line.chars.iter().map(|c| c.size).fold(0.0_f32, f32::max);
    (x0, line.y - top, x1, line.y)
}

/// 矩形面积（负宽高按 0）。
pub(crate) fn rect_area(r: (f32, f32, f32, f32)) -> f32 {
    (r.2 - r.0).max(0.0) * (r.3 - r.1).max(0.0)
}

/// 矩形交叠面积。
pub(crate) fn rect_inter(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> f32 {
    rect_area((a.0.max(b.0), a.1.max(b.1), a.2.min(b.2), a.3.min(b.3)))
}

/// 行让位（纯函数，10-contracts「区域与正文互斥」①）：与 bbox 部分相交
/// （行被覆盖率 <0.9）且大半在沿外的行，bbox 沿其所在侧收到行外侧
/// +0.5pt——裁剪不截半行（题注/邻行上半截入图的兜底）；全含行不动作
/// （交正文剔除）。返回（修正 bbox, 让位次数）。
pub(crate) fn snap_region(
    rect: (f32, f32, f32, f32),
    page: &RawPage,
) -> ((f32, f32, f32, f32), usize) {
    const GAP: f32 = 0.5;
    const FULL: f32 = 0.9;
    let mut r = rect;
    let mut yields = 0usize;
    for line in &page.lines {
        let lr = line_rect(line);
        let la = rect_area(lr);
        if la <= 0.0 {
            continue;
        }
        let cov = rect_inter(lr, r) / la;
        if cov <= 0.0 || cov >= FULL {
            continue;
        }
        if lr.1 < r.1 && lr.3 < r.3 {
            // 只跨上沿：行大半在沿上 → 顶沿让到行底之下
            if r.1 - lr.1 >= lr.3 - r.1 {
                r.1 = (lr.3 + GAP).min(r.3 - 1.0);
                yields += 1;
            }
        } else if lr.3 > r.3 && lr.1 > r.1 {
            // 只跨下沿：行大半在沿下 → 底沿让到行顶之上
            if lr.3 - r.3 >= r.3 - lr.1 {
                r.3 = (lr.1 - GAP).max(r.1 + 1.0);
                yields += 1;
            }
        }
    }
    (r, yields)
}

/// 字符框与区域的面积交叠占比（纯函数）：Σ(char∩rect) / rect 面积。
/// 字符框口径与 [`text_image_mask`] 一致（经 [`char_box`]）。
fn char_coverage(rect: (f32, f32, f32, f32), page: &RawPage) -> f32 {
    let area = (rect.2 - rect.0) * (rect.3 - rect.1);
    if area <= 0.0 {
        return 0.0;
    }
    let mut sum = 0.0f32;
    for line in &page.lines {
        for c in &line.chars {
            let b = char_box(line.y, c);
            let w = b.2.min(rect.2) - b.0.max(rect.0);
            let h = b.3.min(rect.3) - b.1.max(rect.1);
            if w > 0.0 && h > 0.0 {
                sum += w * h;
            }
        }
    }
    sum / area
}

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
/// 浅底占比判据：painted 格中浅带占比 ≥ 0.9 → 纯浅底（水印/底纹）。
/// 原"全部格子"口径被 1px 描边击穿（Go 类空壳框以深描边拉低最小带逃逸）。
const LIGHT_FRAC: f32 = 0.9;
/// 实心判据：bbox 内 painted 格占比 ≥ 0.7（junk 夹具实测：灰底文字框
/// 因文字掩膜+抗锯齿稀释到 0.74；GRID 骨架表虽 painted 高但 char_cov
/// 低，判别主力是字符覆盖，实心阈值留出渲染稀释余量）。
const SOLID_FRAC: f32 = 0.7;
/// 文字框判据：字符框面积覆盖 ≥ 0.35（框内是正文而非图表标签）。
const TEXT_COV: f32 = 0.35;
/// 空壳/实心浅底判据：浅带占比 ≥ 0.75（描边空壳与灰底提示框——框内
/// 文字量不限，深色线框表格 light≈0、疏朗图表 painted 低，均不命中）。
const SHELL_LIGHT: f32 = 0.75;
/// 非内容图形高度线（pt）：区域与嵌入位图同一线——z-lib 类源把页码/圈号/
/// 文字行画成微型与细长图形（实书实测垃圾带 h ≤ 24，合法插图 h ≥ 40）。
const JUNK_H: f32 = 32.0;

#[derive(Debug)]
#[doc(hidden)]
pub enum RegionKind {
    Table,
    Vector,
}

/// 边框环几何（纯函数）：painted 格中贴 bbox 外环（首末行/列）占比 +
/// 内部（缩进 2 格）painted 密度——细边框空壳识别（判据⑤）输入。
/// 讽刺框类 0.25pt 细边框壳：painted 只有边框圈 → ring ~1、interior 0；
/// 满格表内部横线密 → interior 高。返回（ring_ratio, interior_frac）。
fn ring_stats(grid: &Grid, bbox: (usize, usize, usize, usize)) -> (f32, f32) {
    let (x0, y0, x1, y1) = bbox;
    let mut painted = 0u32;
    let mut ring = 0u32;
    let mut inter_cells = 0u32;
    let mut inter_painted = 0u32;
    for cy in y0..y1 {
        for cx in x0..x1 {
            let p = grid.get(cx, cy);
            let is_inter = cx >= x0 + 2 && cx + 2 < x1 && cy >= y0 + 2 && cy + 2 < y1;
            if is_inter {
                inter_cells += 1;
                if p {
                    inter_painted += 1;
                }
            }
            if p {
                painted += 1;
                if cx <= x0 || cx + 1 >= x1 || cy <= y0 || cy + 1 >= y1 {
                    ring += 1;
                }
            }
        }
    }
    let ring_ratio = if painted > 0 {
        ring as f32 / painted as f32
    } else {
        0.0
    };
    let interior_frac = if inter_cells > 0 {
        inter_painted as f32 / inter_cells as f32
    } else {
        0.0
    };
    (ring_ratio, interior_frac)
}

/// 内部深墨结构计数（纯函数，实心浅底判据守卫）：深墨格（[`Grid::dark`]
/// 非零）在 bbox 内的 4 连通分量中，**过半格子贴 bbox 外环**者视为壳自
/// 描边不计（SA 圆圈离边 4pt 也会落进外环 8pt 格带——按占比不按贴否），
/// 余下两维 ≥ [`MIN_SIDE`] 的计为独立结构。SA 卡底圆圈 → ≥1；空壳
/// （只有描边）/路径文字底框（字形 <12pt）→ 0。
fn interior_ink_structs(grid: &Grid, bbox: (usize, usize, usize, usize)) -> u32 {
    let (x0, y0, x1, y1) = bbox;
    let mut seen = vec![false; grid.cells.len()];
    let mut count = 0u32;
    let dark_cell = |idx: usize| grid.dark[idx] > 0;
    for cy in y0..y1 {
        for cx in x0..x1 {
            let start = cy * grid.w + cx;
            if !dark_cell(start) || seen[start] {
                continue;
            }
            let mut queue = vec![start];
            seen[start] = true;
            let (mut mnx, mut mny, mut mxx, mut mxy) = (cx, cy, cx, cy);
            let mut total = 0u32;
            let mut on_boundary = 0u32;
            let mut head = 0;
            while head < queue.len() {
                let idx = queue[head];
                head += 1;
                total += 1;
                let (ix, iy) = (idx % grid.w, idx / grid.w);
                mnx = mnx.min(ix);
                mny = mny.min(iy);
                mxx = mxx.max(ix);
                mxy = mxy.max(iy);
                if ix == x0 || ix + 1 == x1 || iy == y0 || iy + 1 == y1 {
                    on_boundary += 1;
                }
                for (nx, ny) in [
                    (ix.wrapping_sub(1), iy),
                    (ix + 1, iy),
                    (ix, iy.wrapping_sub(1)),
                    (ix, iy + 1),
                ] {
                    if nx >= x0 && nx < x1 && ny >= y0 && ny < y1 {
                        let n = ny * grid.w + nx;
                        if dark_cell(n) && !seen[n] {
                            seen[n] = true;
                            queue.push(n);
                        }
                    }
                }
            }
            let w_pt = (mxx + 1 - mnx) as f32 * CELL;
            let h_pt = (mxy + 1 - mny) as f32 * CELL;
            let border_family = on_boundary * 2 > total;
            if !border_family && w_pt >= MIN_SIDE && h_pt >= MIN_SIDE {
                count += 1;
            }
        }
    }
    count
}

/// 判据⑤阈值：外环占比下限 / 内部密度上限（10-contracts 判据⑤）。
const RING_RATIO: f32 = 0.7;
const INTERIOR_FRAC: f32 = 0.25;
/// 深墨像素阈值（min-channel <）：判据①深墨守卫的"真墨"口径。
const DARK_INK: u8 = 160;
/// 判据①深墨守卫：painted 像素中深墨占比上限——纯浅底纹/浅水印为 0，
/// 叠了真墨（发丝线圆圈等）的浅底卡实测 ~0.3-0.5%，取 0.1% 分界。
const DARK_TOL: f32 = 0.001;

#[doc(hidden)]
pub struct Region {
    pub rect: (f32, f32, f32, f32),
    /// 墨迹核心 rect（10-contracts「区域与正文互斥」墨迹核心防线）：直线 run
    /// 骨架的包围盒（夹进 rect），无骨架 = rect。正文剔除按它判，裁剪/让位
    /// 仍按 rect——水印桥接撑大 bbox 吞进的框外正文行不再被剔丢。
    pub core: (f32, f32, f32, f32),
    pub kind: RegionKind,
    pub png: Vec<u8>,
    /// painted 格中主导亮度带 ≥ [`LIGHT_BAND`] 的占比（0-1）——浅底判据输入。
    pub light_frac: f32,
    /// bbox 内 painted 格占比（0-1）——实心判据输入。
    pub painted_frac: f32,
    /// 字符框面积 ∩ 区域 / 区域面积——实心文字框判据输入。
    pub char_cov: f32,
    /// painted 格中贴 bbox 外环的占比（0-1）——边框环判据输入。
    pub ring_ratio: f32,
    /// 内部（缩进 2 格）painted 密度（0-1）——边框环判据输入。
    pub interior_frac: f32,
    /// 深墨像素占比（min-channel < [`DARK_INK`] 的像素 / painted 像素）
    /// ——浅底判据的深墨守卫输入（细线在 cell 主导带下不可见，必须像素口径）。
    pub dark_frac: f32,
    /// 内部（缩进 2 格、不贴外环）≥[`MIN_SIDE`] 独立深墨结构数——实心
    /// 浅底判据的守卫输入：壳的深墨只有自己的描边（贴环），浅底卡上叠
    /// 真图形（SA 圆圈）则内里挂独立结构。
    pub inner_ink_structs: u32,
}

struct Grid {
    w: usize,
    h: usize,
    cells: Vec<bool>,
    /// painted 格子的主导亮度带（0-7，painted 像素众数带、并列取较低带）；
    /// 未 painted = 8。取主导而非最暗：字形外抗锯齿残影是暗像素，
    /// 逐格取最暗会让灰底框混入暗带、浅底判据失效。
    band: Vec<u8>,
    /// 每格 painted 像素数（判据①深墨守卫的分母）。
    ink: Vec<u32>,
    /// 每格深墨像素数（min-channel < [`DARK_INK`]，判据①深墨守卫的分子
    /// ——cell 主导带会把细线吞进浅带，深墨必须像素口径）。
    dark: Vec<u32>,
}

impl Grid {
    fn get(&self, x: usize, y: usize) -> bool {
        self.cells[y * self.w + x]
    }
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
    let mut ink = vec![0u32; w * h];
    let mut dark = vec![0u32; w * h];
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
                ink[cy * w + cx] += 1;
                if min_ch < DARK_INK {
                    dark[cy * w + cx] += 1;
                }
            }
        }
    }
    let band = hist.iter().map(dominant_band).collect();
    Grid {
        w,
        h,
        cells,
        band,
        ink,
        dark,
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
    // 噪音剔除移入 page.noise 的行（页眉/页脚/运行页眉）仍参与掩膜——
    // 剔而不露：墨迹若不掩，会与水印碎片合并成组件被截成图（Go +11 实证）
    for line in page.lines.iter().chain(page.noise.iter()) {
        for c in &line.chars {
            mark_pt(&mut masked, char_box(line.y, c));
        }
    }
    for img in &page.images {
        if !img.region {
            mark_pt(&mut masked, (img.x0, img.y0, img.x1, img.y1));
        }
    }
    masked
}

/// 连通域几何：（格子 bbox, 浅带占比 light_frac, bbox 内 painted 占比）。
type CompGeom = ((usize, usize, usize, usize), f32, f32, f32);

/// 4 邻连通域，行主序扫描 + 定长队列——确定性。
fn components(grid: &Grid) -> Vec<CompGeom> {
    let mut seen = vec![false; grid.cells.len()];
    let mut out = Vec::new();
    for start in 0..grid.cells.len() {
        if !grid.cells[start] || seen[start] {
            continue;
        }
        let mut queue = vec![start];
        seen[start] = true;
        let (mut minx, mut miny, mut maxx, mut maxy) = (usize::MAX, usize::MAX, 0, 0);
        let mut light = 0u32;
        let mut painted = 0u32;
        let mut ink_px = 0u64;
        let mut dark_px = 0u64;
        let mut head = 0;
        while head < queue.len() {
            let idx = queue[head];
            head += 1;
            let (cx, cy) = (idx % grid.w, idx / grid.w);
            minx = minx.min(cx);
            miny = miny.min(cy);
            maxx = maxx.max(cx);
            maxy = maxy.max(cy);
            painted += 1;
            if grid.band[idx] >= LIGHT_BAND {
                light += 1;
            }
            ink_px += grid.ink[idx] as u64;
            dark_px += grid.dark[idx] as u64;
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
        let bbox_cells = ((maxx + 1 - minx) * (maxy + 1 - miny)) as f32;
        let light_frac = light as f32 / painted as f32;
        let painted_frac = painted as f32 / bbox_cells.max(1.0);
        let dark_frac = if ink_px > 0 {
            dark_px as f32 / ink_px as f32
        } else {
            0.0
        };
        out.push((
            (minx, miny, maxx + 1, maxy + 1),
            light_frac,
            painted_frac,
            dark_frac,
        ));
    }
    out
}

/// 横竖长直线计数：≥2 条横线且 ≥2 条竖线 → 表格。
/// 直线 run 骨架 bbox（格坐标）：横 run ≥ [`LINE_RUN`]×宽 或竖 run ≥
/// [`LINE_RUN`]×高 的 painted 格并集的包围盒；无长 run → None。壳框的四边、
/// 表格的栅格、实心块的整行整列都是长 run；水印斜向文字与被掩膜的正文
/// 行只留零散格，落不进骨架——这就是"区域核心"的由来。
fn run_core(
    grid: &Grid,
    bbox: (usize, usize, usize, usize),
) -> Option<(usize, usize, usize, usize)> {
    let (x0, y0, x1, y1) = bbox;
    let (w, h) = ((x1 - x0) as f32, (y1 - y0) as f32);
    let mut core: Option<(usize, usize, usize, usize)> = None;
    let mut extend = |cx0: usize, cy0: usize, cx1: usize, cy1: usize| {
        core = Some(match core {
            None => (cx0, cy0, cx1, cy1),
            Some((a, b, c, d)) => (a.min(cx0), b.min(cy0), c.max(cx1), d.max(cy1)),
        });
    };
    for y in y0..y1 {
        let mut start = None;
        for x in x0..=x1 {
            let on = x < x1 && grid.get(x, y);
            match (on, start) {
                (true, None) => start = Some(x),
                (false, Some(s)) => {
                    if (x - s) as f32 >= LINE_RUN * w {
                        extend(s, y, x, y + 1);
                    }
                    start = None;
                }
                _ => {}
            }
        }
    }
    for x in x0..x1 {
        let mut start = None;
        for y in y0..=y1 {
            let on = y < y1 && grid.get(x, y);
            match (on, start) {
                (true, None) => start = Some(y),
                (false, Some(s)) => {
                    if (y - s) as f32 >= LINE_RUN * h {
                        extend(x, s, x + 1, y);
                    }
                    start = None;
                }
                _ => {}
            }
        }
    }
    core
}

/// 格 bbox → pt 矩形。
fn cells_rect(c: (usize, usize, usize, usize)) -> (f32, f32, f32, f32) {
    (
        c.0 as f32 * CELL,
        c.1 as f32 * CELL,
        c.2 as f32 * CELL,
        c.3 as f32 * CELL,
    )
}

/// 矩形夹进 bounds；空交 → None。
fn clamp_rect(
    r: (f32, f32, f32, f32),
    bounds: (f32, f32, f32, f32),
) -> Option<(f32, f32, f32, f32)> {
    let c = (
        r.0.max(bounds.0),
        r.1.max(bounds.1),
        r.2.min(bounds.2),
        r.3.min(bounds.3),
    );
    (c.2 > c.0 && c.3 > c.1).then_some(c)
}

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

/// 装饰过滤（纯函数，10-contracts「图形区域装饰过滤」）：命中任一判装饰
/// 剔除，不截图——⓪高度线：区域高 ≤ [`JUNK_H`]（z-lib 类微型标记/细长
/// 文字条，与嵌入位图高度过滤同一条线）；①浅底：painted 格中浅带
///（≥[`LIGHT_BAND`]）占比 ≥ [`LIGHT_FRAC`]（浅底纹/浅水印）；②实心
/// 文字框：bbox 内 painted 占比 ≥ [`SOLID_FRAC`] 且字符覆盖 ≥
/// [`TEXT_COV`]（中/深底满文字，截图只会图文双份）；③实心浅底框：
/// painted ≥ [`SOLID_FRAC`] 且浅带占比 ≥ [`SHELL_LIGHT`]（灰底提示框/
/// 描边空壳——OSTEP 灰底框实测 char 仅 ~0.2：框内文字大半路径绘制，
/// 判别靠浅底+实心组合，不限文字量）；④规范化矩形跨页出现 ≥ max(3,
/// 60% 页数)（页花饰/同位水印，含深色）；⑤边框环 = 外环占比 ≥0.7 且
/// 内部密度 ≤0.25（细边框空壳）。返回（保留区域按页, 剔除总数, diag
/// 逐件剔除理由行）。
#[doc(hidden)]
pub fn filter_decor(
    page_regions: Vec<Vec<Region>>,
    page_count: usize,
) -> (Vec<Vec<Region>>, usize, Vec<String>) {
    let mut counts: std::collections::BTreeMap<(i32, i32, i32, i32), u32> = Default::default();
    for regs in &page_regions {
        for r in regs {
            *counts.entry(decor_key(r.rect)).or_insert(0) += 1;
        }
    }
    let threshold = repeat_threshold(page_count);
    let mut skipped = 0usize;
    let mut diag = Vec::new();
    let kept: Vec<Vec<Region>> = page_regions
        .into_iter()
        .enumerate()
        .map(|(pi, regs)| {
            regs.into_iter()
                .filter(|r| {
                    let reason = decor_reason(r, counts[&decor_key(r.rect)], threshold);
                    match reason {
                        Some(why) => {
                            skipped += 1;
                            diag.push(format!(
                                "pdf p{pi} decor {} ({:.0},{:.0},{:.0},{:.0}) light {:.2} painted {:.2} char {:.2} ring {:.2} interior {:.2} dark {:.4}",
                                why, r.rect.0, r.rect.1, r.rect.2, r.rect.3,
                                r.light_frac, r.painted_frac, r.char_cov,
                                r.ring_ratio, r.interior_frac, r.dark_frac
                            ));
                            false
                        }
                        None => true,
                    }
                })
                .collect()
        })
        .collect();
    (kept, skipped, diag)
}

/// 装饰判据（命中即剔）：返回判据名（diag 用），未命中 None。
fn decor_reason(r: &Region, repeats: u32, threshold: u32) -> Option<&'static str> {
    if r.rect.3 - r.rect.1 <= JUNK_H {
        return Some("height");
    }
    if r.light_frac >= LIGHT_FRAC && r.dark_frac <= DARK_TOL {
        return Some("light");
    }
    if r.painted_frac >= SOLID_FRAC && r.char_cov >= TEXT_COV {
        return Some("solid-text");
    }
    if r.painted_frac >= SOLID_FRAC && r.light_frac >= SHELL_LIGHT && r.inner_ink_structs == 0 {
        return Some("solid-light");
    }
    if r.ring_ratio >= RING_RATIO && r.interior_frac <= INTERIOR_FRAC {
        return Some("ring");
    }
    if repeats >= threshold {
        return Some("repeat");
    }
    None
}

/// 重叠区域去重（10-contracts「区域与正文互斥」③）：A ⊇ B（B 面积
/// ≥0.9 在 A 内）→ 丢 painted 稀者——水印/泄漏桥接的 C 形组件 painted
/// 稀、真图框密，密者留（Go 图1-1 同图两份的根因）；稀密并列丢面积
/// 小者（确定性）。返回（按页保留, diag 丢件行）。
pub(crate) fn dedup_regions(page_regions: Vec<Vec<Region>>) -> (Vec<Vec<Region>>, Vec<String>) {
    const CONTAIN: f32 = 0.9;
    let mut diag = Vec::new();
    let mut out = Vec::with_capacity(page_regions.len());
    for (pi, regions) in page_regions.into_iter().enumerate() {
        if regions.len() < 2 {
            out.push(regions);
            continue;
        }
        // 面积降序（并列按 rect 字典序，total_cmp 链保确定性）
        let mut order: Vec<usize> = (0..regions.len()).collect();
        order.sort_by(|&i, &j| {
            let ai = rect_area(regions[i].rect);
            let aj = rect_area(regions[j].rect);
            aj.total_cmp(&ai)
                .then_with(|| regions[i].rect.0.total_cmp(&regions[j].rect.0))
                .then_with(|| regions[i].rect.1.total_cmp(&regions[j].rect.1))
                .then_with(|| regions[i].rect.2.total_cmp(&regions[j].rect.2))
                .then_with(|| regions[i].rect.3.total_cmp(&regions[j].rect.3))
        });
        let mut dropped = vec![false; regions.len()];
        for a in 0..order.len() {
            for b in (a + 1)..order.len() {
                let (ia, ib) = (order[a], order[b]);
                if dropped[ia] || dropped[ib] {
                    continue;
                }
                let (ra, rb) = (&regions[ia], &regions[ib]);
                let inter = rect_inter(ra.rect, rb.rect);
                let (cont_b, cont_a) = (
                    inter / rect_area(rb.rect).max(1e-6),
                    inter / rect_area(ra.rect).max(1e-6),
                );
                let (drop_b, drop_a) = if cont_b >= CONTAIN {
                    match rb.painted_frac.total_cmp(&ra.painted_frac) {
                        std::cmp::Ordering::Less => (true, false),
                        std::cmp::Ordering::Greater => (false, true),
                        std::cmp::Ordering::Equal => (true, false), // 并列丢小者
                    }
                } else if cont_a >= CONTAIN {
                    match ra.painted_frac.total_cmp(&rb.painted_frac) {
                        std::cmp::Ordering::Less => (true, false),
                        std::cmp::Ordering::Greater => (false, true),
                        std::cmp::Ordering::Equal => (false, true),
                    }
                } else {
                    (false, false)
                };
                if drop_b {
                    dropped[ib] = true;
                    diag.push(format!(
                        "pdf p{pi} dedup drop ({:.0},{:.0},{:.0},{:.0}) painted {:.2} 被 ({:.0},{:.0},{:.0},{:.0}) 包含",
                        rb.rect.0, rb.rect.1, rb.rect.2, rb.rect.3, rb.painted_frac,
                        ra.rect.0, ra.rect.1, ra.rect.2, ra.rect.3
                    ));
                } else if drop_a {
                    dropped[ia] = true;
                    diag.push(format!(
                        "pdf p{pi} dedup drop ({:.0},{:.0},{:.0},{:.0}) painted {:.2} 包含更密的 ({:.0},{:.0},{:.0},{:.0})",
                        ra.rect.0, ra.rect.1, ra.rect.2, ra.rect.3, ra.painted_frac,
                        rb.rect.0, rb.rect.1, rb.rect.2, rb.rect.3
                    ));
                }
            }
        }
        out.push(
            regions
                .into_iter()
                .enumerate()
                .filter(|(i, _)| !dropped[*i])
                .map(|(_, r)| r)
                .collect(),
        );
    }
    (out, diag)
}

/// 区域裁剪 → PNG（重渲染 144dpi，扩 2pt 边）。
fn crop_png(pixmap: &mupdf::Pixmap, rect: (f32, f32, f32, f32)) -> Result<Vec<u8>, String> {
    let pw = pixmap.width();
    let ph = pixmap.height();
    let n = pixmap.n() as usize;
    let Some((x0, y0, x1, y1)) = crop_rect_px(rect, pw as usize, ph as usize) else {
        return Err("empty region".into());
    };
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

/// 裁剪像素框（纯函数）：pt × [`RENDER_SCALE`]（144dpi）± 2pt 外扩，
/// 上界 clamp 到源 pixmap；外扩后越出对侧 → None（空区域）。
/// 渲染倍率与坐标换算必须同源——72dpi 渲染配 144dpi 坐标曾把右半页
/// 区域全部静默丢弃（decor 夹具暴露）。
fn crop_rect_px(
    rect: (f32, f32, f32, f32),
    pw: usize,
    ph: usize,
) -> Option<(usize, usize, usize, usize)> {
    let scale = RENDER_SCALE;
    let x0 = ((rect.0 - 2.0) * scale).max(0.0) as usize;
    let y0 = ((rect.1 - 2.0) * scale).max(0.0) as usize;
    let x1 = (((rect.2 + 2.0) * scale) as usize).min(pw);
    let y1 = (((rect.3 + 2.0) * scale) as usize).min(ph);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some((x0, y0, x1, y1))
}

#[cfg(test)]
mod tests {
    use super::super::{RawChar, RawImage, RawLine};
    use super::*;

    /// 缺省 painted=1.0 / char_cov=0.0 的区域（深色单发判据测试用）。
    fn region(rect: (f32, f32, f32, f32), light_frac: f32) -> Region {
        Region {
            rect,
            core: rect,
            kind: RegionKind::Vector,
            png: vec![],
            light_frac,
            painted_frac: 1.0,
            char_cov: 0.0,
            ring_ratio: 0.0,
            interior_frac: 1.0,
            dark_frac: 0.0,
            inner_ink_structs: 0,
        }
    }

    fn region_full(rect: (f32, f32, f32, f32), light: f32, painted: f32, char_cov: f32) -> Region {
        Region {
            rect,
            core: rect,
            kind: RegionKind::Vector,
            png: vec![],
            light_frac: light,
            painted_frac: painted,
            char_cov,
            ring_ratio: 0.0,
            interior_frac: 1.0,
            dark_frac: 0.0,
            inner_ink_structs: 0,
        }
    }

    #[test]
    fn run_core_is_bbox_of_long_runs_only() {
        // 壳框 (5..25)×(4..14) 四边 + 框外零散"水印"格把组件 bbox 撑到 (3,1)..(25,18)：
        // 横 run 20 格 ≥ 0.7×22 进骨架，竖边 10 格 < 0.7×17 不进，零散格不进
        // → 核心 = 两条横边的包围盒 = 框本体
        let mut cells = vec![];
        for x in 5..25 {
            cells.push((x, 4, 0));
            cells.push((x, 13, 0));
        }
        for y in 4..14 {
            cells.push((5, y, 0));
            cells.push((24, y, 0));
        }
        for &(x, y) in &[(7, 16), (9, 17), (12, 17), (20, 1), (3, 2)] {
            cells.push((x, y, 0));
        }
        let g = grid(30, 20, &cells);
        assert_eq!(run_core(&g, (3, 1, 25, 18)), Some((5, 4, 25, 14)));
        // 只有零散格：无骨架 → None（核心回退 = 区域 rect）
        let g2 = grid(30, 20, &[(7, 16, 0), (9, 17, 0), (12, 17, 0)]);
        assert_eq!(run_core(&g2, (0, 0, 30, 20)), None);
        // 实心块：整行整列皆长 run → 核心 = 整块（SA 卡底不被裁小）
        let solid: Vec<_> = (10..20)
            .flat_map(|x| (5..9).map(move |y| (x, y, 0)))
            .collect();
        let g3 = grid(30, 20, &solid);
        assert_eq!(run_core(&g3, (10, 5, 20, 9)), Some((10, 5, 20, 9)));
    }

    #[test]
    fn clamp_rect_intersects_or_none() {
        assert_eq!(
            clamp_rect((0.0, 0.0, 100.0, 100.0), (10.0, 20.0, 50.0, 60.0)),
            Some((10.0, 20.0, 50.0, 60.0))
        );
        assert_eq!(
            clamp_rect((0.0, 0.0, 5.0, 5.0), (10.0, 20.0, 50.0, 60.0)),
            None
        );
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
            vec![region((100.0, 100.0, 300.0, 140.0), 1.0)],
            vec![region((100.0, 100.0, 300.0, 140.0), 1.0)],
            vec![region((40.0, 40.0, 64.0, 64.0), 0.0)],
            vec![region((40.0, 40.0, 64.0, 64.0), 0.0)],
            vec![region((40.0, 40.0, 64.0, 64.0), 0.0)],
            vec![
                region((40.0, 40.0, 64.0, 64.0), 0.0),
                region((200.0, 500.0, 260.0, 560.0), 0.0),
            ],
        ];
        let (kept, skipped, _diag) = filter_decor(pages, 6);
        assert_eq!(skipped, 6, "两个浅底 + 四个同位深色水印: {skipped}");
        assert_eq!(kept[0].len(), 0, "浅底摘要框剔除");
        assert_eq!(kept[2].len(), 0, "同位水印剔除");
        assert_eq!(kept[5].len(), 1, "深色单发插图保留");
    }

    #[test]
    fn dark_unique_region_survives_below_repeat_threshold() {
        // 3 页各一处深色区域：阈值 max(3, 2)=3，各只出现 1 次 → 全保留
        let pages = vec![
            vec![region((10.0, 10.0, 50.0, 50.0), 0.0)],
            vec![region((60.0, 10.0, 100.0, 50.0), 0.0)],
            vec![region((110.0, 10.0, 150.0, 50.0), 0.0)],
        ];
        let (kept, skipped, _diag) = filter_decor(pages, 3);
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
                    1.0,
                )]
            })
            .collect();
        let (kept, skipped, _diag) = filter_decor(pages, 5);
        assert_eq!(skipped, 5, "浅色水印全靠亮度带剔除");
        assert!(kept.iter().all(|v| v.is_empty()));
    }

    fn grid(w: usize, h: usize, cells: &[(usize, usize, u8)]) -> Grid {
        let mut c = vec![false; w * h];
        let mut band = vec![8u8; w * h];
        for &(x, y, b) in cells {
            c[y * w + x] = true;
            band[y * w + x] = b;
        }
        Grid {
            w,
            h,
            cells: c,
            band,
            ink: vec![0; w * h],
            dark: vec![0; w * h],
        }
    }

    #[test]
    fn crop_rect_px_scales_pads_and_clamps() {
        // A4 144dpi：pw=1192, ph=1689
        assert_eq!(
            crop_rect_px((440.0, 694.0, 516.0, 763.0), 1192, 1689).unwrap(),
            (876, 1384, 1036, 1530)
        );
        // 左上贴边：外扩截到 0
        assert_eq!(
            crop_rect_px((0.0, 0.0, 10.0, 10.0), 1192, 1689).unwrap(),
            (0, 0, 24, 24)
        );
        // 右溢出：x1 clamp 到 pw（曾因 72dpi 源配 144dpi 坐标把这类区域整体丢弃）
        assert_eq!(
            crop_rect_px((500.0, 100.0, 700.0, 200.0), 1192, 1689).unwrap(),
            (996, 196, 1192, 404)
        );
        // 完全越出 → 空区域
        assert!(crop_rect_px((700.0, 100.0, 800.0, 200.0), 1192, 1689).is_none());
    }

    #[test]
    fn dominant_band_takes_lower_band_on_tie() {
        // 并列取较低带（确定性）——变异 >= 即红
        assert_eq!(dominant_band(&[0, 0, 3, 3, 0, 0, 0, 0]), 2);
        assert_eq!(dominant_band(&[1, 0, 0, 0, 9, 0, 0, 0]), 4);
        assert_eq!(dominant_band(&[0; 8]), 8, "无 painted → 8");
    }

    #[test]
    fn text_image_mask_covers_glyph_box_and_excludes_region_images() {
        // 字符框 = (x, y-0.88×size, x+w, y+0.25×size)（char_box），px 边界 floor/ceil
        let line = RawLine {
            y: 100.0,
            chars: vec![RawChar {
                ch: 'A',
                x: 10.0,
                w: 5.0,
                size: 10.4,
                mono: false,
                bold: false,
                link: None,
            }],
        };
        let images = vec![
            RawImage {
                x0: 50.0,
                y0: 150.0,
                x1: 60.0,
                y1: 160.0,
                data: vec![],
                core: (50.0, 150.0, 60.0, 160.0),
                region: false,
            },
            RawImage {
                x0: 70.0,
                y0: 150.0,
                x1: 80.0,
                y1: 160.0,
                data: vec![],
                core: (70.0, 150.0, 80.0, 160.0),
                region: true,
            },
        ];
        let page = RawPage {
            width: 100.0,
            height: 200.0,
            lines: vec![line],
            images,
            links: vec![],
            noise: vec![],
        };
        let masked = text_image_mask(&page, 100, 200, 1.0, 1.0);
        // 上沿：100 - 0.88×10.4 = 90.848 → floor 90（变异 0.8 即失守）
        assert!(masked[90 * 100 + 12], "字符框上沿应掩");
        // 下沿：100 + 0.25×10.4 = 102.6 → ceil 103，行 103 不掩（变异 0.25→0.3 即失守）
        assert!(masked[102 * 100 + 14], "字符框下沿内应掩");
        assert!(!masked[103 * 100 + 12], "框外一行不应掩");
        assert!(!masked[95 * 100 + 9], "字符框左侧不应掩");
        assert!(!masked[95 * 100 + 16], "字符框右侧不应掩");
        // 嵌入图（region=false）掩、区域截图（region=true）不掩
        assert!(masked[155 * 100 + 55], "嵌入图应掩");
        assert!(!masked[155 * 100 + 75], "区域截图不掩（差分面要看见它）");
    }

    #[test]
    fn char_box_top_covers_cjk_glyph_ascender() {
        // CJK 字形上沿 ~0.86×size：字符框上沿必须 ≥0.88×size——0.8 时代
        // 每行 CJK 顶部泄 ~0.7pt 墨迹、8pt 整格被画，与相邻表格线/题注
        // 桥接合并（OSTEP 题注截半入图、Go C 形组件的根因，2026-11-02）
        let c = RawChar {
            ch: '字',
            x: 10.0,
            w: 12.0,
            size: 12.0,
            mono: false,
            bold: false,
            link: None,
        };
        let (x0, y0, x1, y1) = char_box(100.0, &c);
        assert_eq!((x0, x1), (10.0, 22.0));
        assert!((y0 - (100.0 - 0.88 * 12.0)).abs() < 1e-5, "上沿 {y0}");
        assert!((y1 - (100.0 + 0.25 * 12.0)).abs() < 1e-5, "下沿 {y1}");
        // 像素面：size 12 时旧上沿 90.4（floor 90），行 89 不掩——
        // 0.88 上沿 89.44（floor 89），行 89 必须已掩
        let line = RawLine {
            y: 100.0,
            chars: vec![c],
        };
        let page = RawPage {
            width: 100.0,
            height: 200.0,
            lines: vec![line],
            images: vec![],
            links: vec![],
            noise: vec![],
        };
        let masked = text_image_mask(&page, 100, 200, 1.0, 1.0);
        assert!(masked[89 * 100 + 12], "字形上沿带（y=89）应已掩");
    }

    #[test]
    fn dedup_regions_drops_sparser_contained_region() {
        // C 形水印桥（大而稀）⊇ 真图框（小而密）→ 丢桥留框
        //（Go 图1-1"大图+小图重复截取"的根因）
        let mut big = region((40.0, 60.0, 360.0, 250.0), 0.3);
        big.painted_frac = 0.2;
        let mut fig = region((60.0, 80.0, 340.0, 230.0), 0.2);
        fig.painted_frac = 0.8;
        let (out, diag) = dedup_regions(vec![vec![big, fig]]);
        assert_eq!(out[0].len(), 1, "只留一个");
        assert!(
            (out[0][0].painted_frac - 0.8).abs() < 1e-6,
            "密者（真图框）保留: {}",
            out[0][0].painted_frac
        );
        assert_eq!(diag.len(), 1, "丢件进 diag");
    }

    #[test]
    fn dedup_regions_drops_contained_when_container_denser() {
        // 反向：容器更密 → 丢被包含的稀者（两向钉死变异）
        let mut big = region((40.0, 60.0, 360.0, 250.0), 0.1);
        big.painted_frac = 0.9;
        let mut small = region((60.0, 80.0, 340.0, 230.0), 0.2);
        small.painted_frac = 0.3;
        let (out, diag) = dedup_regions(vec![vec![big, small]]);
        assert_eq!(out[0].len(), 1);
        assert!((out[0][0].painted_frac - 0.9).abs() < 1e-6);
        assert_eq!(diag.len(), 1);
    }

    #[test]
    fn dedup_regions_keeps_disjoint_and_partial_overlap() {
        // 不相交与部分交叠（<90% 包含）都保留
        let a = region((40.0, 60.0, 200.0, 160.0), 0.3);
        let b = region((220.0, 60.0, 360.0, 160.0), 0.3);
        let c = region((150.0, 60.0, 250.0, 160.0), 0.3); // 与 a/b 都只部分交叠
        let (out, diag) = dedup_regions(vec![vec![a, b, c]]);
        assert_eq!(out[0].len(), 3);
        assert!(diag.is_empty());
    }

    #[test]
    fn ring_stats_shell_vs_full_table() {
        // 空壳（painted 只在外环）：ring_ratio ~1、interior 0——讽刺框
        // 类 0.25pt 细边框提示壳的签名；满格表（内部横线密）：interior 高
        let mk = |inner_rows: bool| {
            let mut g = grid(30, 20, &[]);
            for cy in 0..20 {
                for cx in 0..30 {
                    if cx == 0 || cx == 29 || cy == 0 || cy == 19 {
                        g.cells[cy * 30 + cx] = true;
                    }
                }
            }
            if inner_rows {
                for cy in (2..18).step_by(3) {
                    for cx in 2..28 {
                        g.cells[cy * 30 + cx] = true;
                    }
                }
            }
            g
        };
        let (rr, ifr) = ring_stats(&mk(false), (0, 0, 30, 20));
        assert!(rr >= 0.99, "空壳 ring_ratio: {rr}");
        assert!(ifr <= 0.01, "空壳 interior: {ifr}");
        let (rr, ifr) = ring_stats(&mk(true), (0, 0, 30, 20));
        assert!(ifr > 0.25, "满格表 interior: {ifr}");
        assert!(rr < 0.7, "满格表 ring_ratio: {rr}");
    }

    #[test]
    fn interior_ink_structs_shell_vs_card_circles() {
        // 空壳：深墨只有自己的描边（贴环）→ 0；卡底叠内部大块（226512pt）
        // 2192 1；小字形（8pt 003c 12pt）2192 0Ff08OSTEP 8def5f8465875b575e95684671675254Ff09
        let mut g = grid(30, 20, &[]);
        for cy in 0..20 {
            for cx in 0..30 {
                if cx == 0 || cx == 29 || cy == 0 || cy == 19 {
                    g.cells[cy * 30 + cx] = true;
                    g.dark[cy * 30 + cx] = 4;
                }
            }
        }
        assert_eq!(
            interior_ink_structs(&g, (0, 0, 30, 20)),
            0,
            "63cf8fb98d3473af4e0d8ba1"
        );
        let mut g2 = grid(30, 20, &[]);
        for cy in 8..11 {
            for cx in 10..13 {
                g2.cells[cy * 30 + cx] = true;
                g2.dark[cy * 30 + cx] = 8;
            }
        }
        assert_eq!(interior_ink_structs(&g2, (0, 0, 30, 20)), 1);
        let mut g3 = grid(30, 20, &[]);
        for cx in 10..12 {
            g3.cells[10 * 30 + cx] = true;
            g3.dark[10 * 30 + cx] = 8;
        }
        assert_eq!(interior_ink_structs(&g3, (0, 0, 30, 20)), 0);
    }

    #[test]
    fn filter_decor_drops_border_shell_but_keeps_grid_table() {
        // ⑤边框环：ring_ratio ≥0.7 且 interior ≤0.25 → 剔（框内文字已
        // 提取进正文，整壳不截图）；满格表两条件均不命中
        let mut shell = region_full((80.0, 300.0, 504.0, 388.0), 0.4, 0.6, 0.0);
        shell.ring_ratio = 1.0;
        shell.interior_frac = 0.0;
        let mut table = region_full((80.0, 300.0, 504.0, 388.0), 0.4, 0.6, 0.0);
        table.ring_ratio = 0.5;
        table.interior_frac = 0.4;
        let (kept, skipped, diag) = filter_decor(vec![vec![shell, table]], 1);
        assert_eq!(skipped, 1, "边框壳剔");
        assert_eq!(kept[0].len(), 1, "满格表留");
        assert_eq!(diag.len(), 1, "剔除理由进 diag");
        assert!(diag[0].contains("ring"), "理由标注判据名: {}", diag[0]);
    }

    /// 等宽 20 字行（x 40..200、size 12）。
    fn line_at(y: f32) -> RawLine {
        RawLine {
            y,
            chars: (0..20)
                .map(|i| RawChar {
                    ch: '字',
                    x: 40.0 + i as f32 * 8.0,
                    w: 8.0,
                    size: 12.0,
                    mono: false,
                    bold: false,
                    link: None,
                })
                .collect(),
        }
    }

    #[test]
    fn snap_region_yields_top_and_bottom_to_partial_lines() {
        // 题注行 y=95（框 83..95）大半在区域上沿之外 → 顶沿让到行底 +0.5；
        // 下段行 y=213（框 201..213）大半在底沿之外 → 底沿让到行顶 -0.5。
        // 裁剪不再截半行（OSTEP 表4.1 题注上半截入图的根因）。
        let page = RawPage {
            width: 400.0,
            height: 400.0,
            lines: vec![line_at(95.0), line_at(213.0)],
            images: vec![],
            links: vec![],
            noise: vec![],
        };
        let (r, yields) = snap_region((50.0, 90.0, 300.0, 205.0), &page);
        assert_eq!(yields, 2, "两行各让一次");
        assert!((r.1 - 95.5).abs() < 1e-5, "顶沿让到题注行底之下: {}", r.1);
        assert!((r.3 - 200.5).abs() < 1e-5, "底沿让到下段行顶之上: {}", r.3);
        assert!(r.1 < r.3, "让位不得翻转 bbox");
    }

    #[test]
    fn snap_region_keeps_fully_covered_and_outside_lines() {
        // 全含行（表格行，交正文剔除；覆盖率 0.9375 ≥0.9）不动作；
        // 区外行不动作
        let page = RawPage {
            width: 400.0,
            height: 400.0,
            lines: vec![line_at(100.0), line_at(30.0)],
            images: vec![],
            links: vec![],
            noise: vec![],
        };
        let region = (50.0, 85.0, 300.0, 205.0);
        let (r, yields) = snap_region(region, &page);
        assert_eq!(yields, 0);
        assert_eq!(r, region);
    }

    #[test]
    fn components_split_on_diagonal_and_track_fracs() {
        // (0,0)(1,0) 一片、(3,0)(3,1) 一片：(0,0) 与 (1,1) 对角不连通
        let g = grid(5, 4, &[(0, 0, 7), (1, 0, 3), (3, 0, 5), (3, 1, 5)]);
        let comps = components(&g);
        assert_eq!(comps.len(), 2, "4 邻连通：对角不相连: {comps:?}");
        assert_eq!(comps[0].0, (0, 0, 2, 1), "bbox 右下开区间");
        assert!(
            (comps[0].1 - 0.5).abs() < 1e-6,
            "2 格中 band7 一格浅带: {}",
            comps[0].1
        );
        assert!((comps[0].2 - 1.0).abs() < 1e-6, "bbox 全 painted");
        assert_eq!(comps[1].0, (3, 0, 4, 2));
        assert!((comps[1].1 - 0.0).abs() < 1e-6, "band 5 < 6 不计浅带");
        // L 形 bbox：3 格占 2×2=4 格 → painted_frac 0.75
        let l = grid(4, 3, &[(0, 0, 7), (0, 1, 7), (1, 1, 7)]);
        let comps = components(&l);
        assert_eq!(comps.len(), 1);
        assert_eq!(comps[0].0, (0, 0, 2, 2));
        assert!((comps[0].2 - 0.75).abs() < 1e-6, "{}", comps[0].2);
    }

    #[test]
    fn light_band_counts_band6_but_not_band5() {
        // LIGHT_BAND=6 边界：band 6 计浅带、band 5 不计（变异 >= → > 即红）
        let g = grid(2, 1, &[(0, 0, 6), (1, 0, 5)]);
        let comps = components(&g);
        assert_eq!(comps.len(), 1, "相邻连通一片");
        assert!((comps[0].1 - 0.5).abs() < 1e-6, "{}", comps[0].1);
    }

    #[test]
    fn classify_needs_two_h_and_two_v_full_runs() {
        // 两条横线（7/10 格）+ 两条竖线（4/4 格）→ 表格；7 ≥ 0.7×10 恰过线
        let cells = |row_runs: bool| -> Vec<(usize, usize, u8)> {
            let mut v = vec![];
            for y in [1usize, 4] {
                for x in 0..7 {
                    v.push((x, y, 0));
                }
            }
            if row_runs {
                // 竖线铺满全高（6/6 ≥ 0.7×6），横线 7/10 恰达 0.7×10
                for y in 0..6 {
                    v.push((0, y, 0));
                    v.push((6, y, 0));
                }
            }
            v
        };
        let table = grid(10, 6, &cells(true));
        assert!(matches!(classify(&table, 0, 0, 10, 6), RegionKind::Table));
        // 只有横线 → 矢量
        let rows_only = grid(10, 6, &cells(false));
        assert!(matches!(
            classify(&rows_only, 0, 0, 10, 6),
            RegionKind::Vector
        ));
        // 6/10 格的横线不达 LINE_RUN（0.7×10≈7）——变异 0.7→0.6 即红
        let mut short = vec![];
        for y in [1usize, 4] {
            for x in 0..6 {
                short.push((x, y, 0));
            }
        }
        for y in 0..6 {
            short.push((0, y, 0));
            short.push((5, y, 0));
        }
        let g6 = grid(10, 6, &short);
        assert!(
            matches!(classify(&g6, 0, 0, 10, 6), RegionKind::Vector),
            "6/10 格横线不应判表格线"
        );
    }

    #[test]
    fn filter_decor_edge_bands_and_threshold() {
        // light_frac 0.9 恰达浅底占比阈值：>= 与 > 的变异即红
        let one = vec![vec![region((100.0, 100.0, 200.0, 140.0), 0.9)]];
        let (kept, skipped, _diag) = filter_decor(one, 1);
        assert_eq!(skipped, 1, "浅占比恰达 0.9 应判浅底");
        assert!(kept[0].is_empty());
        // 3 页同位深色区域：阈值 max(3, ceil(1.8))=3，3 次恰达——max(3→4)、
        // >= → > 的变异即红
        let same = (0..3)
            .map(|_| vec![region((50.0, 50.0, 90.0, 90.0), 0.0)])
            .collect();
        let (kept, skipped, _diag) = filter_decor(same, 3);
        assert_eq!(skipped, 3, "同位 3/3 页应达重复阈值");
        assert!(kept.iter().all(|v| v.is_empty()));
    }

    #[test]
    fn filter_decor_drops_backdrop_text_box_but_keeps_skeleton_table() {
        // 实心灰底框 + 满文字（OSTEP 提示框/表头色条）：painted 0.9、
        // 字符覆盖 0.5 → 不截图，文字照常在正文
        let backdrop = vec![vec![region_full(
            (80.0, 300.0, 500.0, 400.0),
            0.2,
            0.9,
            0.5,
        )]];
        let (kept, skipped, _diag) = filter_decor(backdrop, 1);
        assert_eq!(skipped, 1, "实心文字框不截图: {skipped}");
        assert!(kept[0].is_empty());
        // 骨架 GRID 表格：字符覆盖更高但 painted 低（线框非填实）→ 必须保留
        let table = vec![vec![region_full(
            (80.0, 300.0, 500.0, 400.0),
            0.1,
            0.3,
            0.8,
        )]];
        let (kept, skipped, _diag) = filter_decor(table, 1);
        assert_eq!(skipped, 0, "骨架表格必须仍截图");
        assert_eq!(kept[0].len(), 1);
    }

    #[test]
    fn filter_decor_drops_bordered_empty_shell_but_keeps_open_chart() {
        // 浅底 + 深描边空壳（Go 类空图）：painted 1.0、无文字、浅占比
        // 0.86（<0.9 不走判据①，专钉判据③）
        let shell = vec![vec![region_full(
            (60.0, 500.0, 410.0, 645.0),
            0.86,
            1.0,
            0.0,
        )]];
        let (kept, skipped, _diag) = filter_decor(shell, 1);
        assert_eq!(skipped, 1, "描边空壳判装饰: {skipped}");
        assert!(kept[0].is_empty());
        // 疏朗图表：浅占比相同但 painted 仅 0.4（线框非填实）→ 保留
        let chart = vec![vec![region_full(
            (60.0, 500.0, 410.0, 645.0),
            0.86,
            0.4,
            0.0,
        )]];
        let (kept, skipped, _diag) = filter_decor(chart, 1);
        assert_eq!(skipped, 0, "非实心浅色插图保留");
        assert_eq!(kept[0].len(), 1);
        // 深色实心插图（无文字）：浅占比 0 → 保留
        let solid_dark = vec![vec![region_full(
            (60.0, 500.0, 410.0, 645.0),
            0.0,
            1.0,
            0.0,
        )]];
        let (kept, skipped, _diag) = filter_decor(solid_dark, 1);
        assert_eq!(skipped, 0, "深色实心插图保留");
        assert_eq!(kept[0].len(), 1);
        // OSTEP 灰底提示框实测复刻：painted 0.85、light 0.82、char 0.24
        //（框内文字大半路径绘制）→ 判据③实心浅底框命中
        let aside = vec![vec![region_full(
            (80.0, 300.0, 504.0, 388.0),
            0.82,
            0.85,
            0.24,
        )]];
        let (kept, skipped, _diag) = filter_decor(aside, 1);
        assert_eq!(skipped, 1, "灰底提示框（低字符覆盖）仍剔: {skipped}");
        assert!(kept[0].is_empty());
        // 深色 GRID 线框表 + 稀疏文字（stress 复刻）：painted 高但 light≈0、
        // char<0.35 → 判据②③都不命中，必须保留
        let grid_table = vec![vec![region_full(
            (80.0, 300.0, 504.0, 388.0),
            0.05,
            0.95,
            0.2,
        )]];
        let (kept, skipped, _diag) = filter_decor(grid_table, 1);
        assert_eq!(skipped, 0, "深色线框表保留");
        assert_eq!(kept[0].len(), 1);
    }

    #[test]
    fn filter_decor_drops_regions_below_height_line() {
        // 高度线 JUNK_H=32：z-lib 类微型标记/细长条（圆点 16×16、页码条
        // 24×16、文字条 288×24）剔；线上真插图 40×40 留（>= 与 > 变异即红）
        let junk = vec![vec![
            region((100.0, 700.0, 116.0, 716.0), 0.0),
            region((280.0, 60.0, 304.0, 76.0), 0.0),
            region((72.0, 300.0, 360.0, 324.0), 0.0),
        ]];
        let (kept, skipped, _diag) = filter_decor(junk, 1);
        assert_eq!(skipped, 3, "h≤32 微型/细长区域全剔: {skipped}");
        assert!(kept[0].is_empty());
        let real = vec![vec![region((60.0, 500.0, 100.0, 540.0), 0.0)]];
        let (kept, skipped, _diag) = filter_decor(real, 1);
        assert_eq!(skipped, 0, "40pt 高真插图保留");
        assert_eq!(kept[0].len(), 1);
    }

    #[test]
    fn char_coverage_sums_char_rect_intersection() {
        // 字符框 = (x, y-0.88×size, x+w, y+0.25×size)：x 0..50、y 12..125，
        // 与区域 (0,0,100,100) 交叠 50×88 → 4400/10000 = 0.44
        let line = RawLine {
            y: 100.0,
            chars: vec![RawChar {
                ch: 'A',
                x: 0.0,
                w: 50.0,
                size: 100.0,
                mono: false,
                bold: false,
                link: None,
            }],
        };
        let page = RawPage {
            width: 300.0,
            height: 400.0,
            lines: vec![line],
            images: vec![],
            links: vec![],
            noise: vec![],
        };
        let cov = char_coverage((0.0, 0.0, 100.0, 100.0), &page);
        assert!((cov - 0.44).abs() < 1e-6, "{cov}");
        assert_eq!(
            char_coverage((200.0, 0.0, 300.0, 100.0), &page),
            0.0,
            "区域外不计"
        );
    }

    #[test]
    fn char_coverage_guards_and_clamps() {
        // 守卫：退化面积（x1≤x0）直接返 0——return 值 0→1、<=→< 的变异即红
        let empty = RawPage {
            width: 100.0,
            height: 100.0,
            lines: vec![],
            images: vec![],
            links: vec![],
            noise: vec![],
        };
        assert_eq!(char_coverage((50.0, 50.0, 50.0, 60.0), &empty), 0.0);
        assert_eq!(char_coverage((60.0, 50.0, 50.0, 60.0), &empty), 0.0);
        // 夹取：零宽贴边不计（w>0 守卫）；完全包含按字符框面积/区域面积
        let line = RawLine {
            y: 100.0,
            chars: vec![RawChar {
                ch: 'A',
                x: 40.0,
                w: 20.0,
                size: 10.0,
                mono: false,
                bold: false,
                link: None,
            }],
        };
        let page = RawPage {
            width: 100.0,
            height: 200.0,
            lines: vec![line],
            images: vec![],
            links: vec![],
            noise: vec![],
        };
        // 字符框 (40,91.2,60,102.5) 与右邻区域 (60,0,100,100) 恰贴边 → 0
        assert_eq!(char_coverage((60.0, 0.0, 100.0, 100.0), &page), 0.0);
        // 完全包含：交叠 20×11.3=226 / 区域 40×40=1600
        let cov = char_coverage((30.0, 80.0, 70.0, 120.0), &page);
        assert!((cov - 226.0 / 1600.0).abs() < 1e-6, "{cov}");
    }
}
