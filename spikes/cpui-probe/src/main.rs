//! cpui 可行性验证探针。
//!
//! 用法：
//!   cpui-probe          离屏渲染三张样张，导出 PNG，打印度量与定位实测（不弹窗）
//!   cpui-probe window   打开窗口查看同一版面
//!
//! 结构刻意分成两段：先由我们自己的网格排版算出每个字的位置（`Placed`），
//! 再交给 cpui 照着画（`replay`）。验证的核心就是"能不能这样做"。

use std::error::Error;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use cpui::{
    App, Color, Context, Font, FontKind, FontSet, FontSpec, FontStack, Frame, Key, Offscreen,
    Options, Painter, Rect, Shortcut, Sizing, Theme, Ui,
};
use cpui_render::{FontSystem, Metrics, Snapshot};

// ───────────── 版式常量（GB/T 9704-2012，1mm = 4 逻辑像素） ─────────────

const MM: f32 = 4.0;
const PT: f32 = 25.4 / 72.0 * MM;

const PAGE_W: f32 = 210.0 * MM;
const PAGE_H: f32 = 297.0 * MM;
const MARGIN_TOP: f32 = 37.0 * MM;
const MARGIN_BOTTOM: f32 = 35.0 * MM;
const MARGIN_LEFT: f32 = 28.0 * MM;
const MARGIN_RIGHT: f32 = 26.0 * MM;

const COLS: usize = 28;
const ROWS: usize = 22;

const BODY_W: f32 = PAGE_W - MARGIN_LEFT - MARGIN_RIGHT;
const BODY_H: f32 = PAGE_H - MARGIN_TOP - MARGIN_BOTTOM;
const CELL_W: f32 = BODY_W / COLS as f32;
const CELL_H: f32 = BODY_H / ROWS as f32;

const SIZE_2: f32 = 22.0 * PT;
const SIZE_3: f32 = 16.0 * PT;
const SIZE_4: f32 = 14.0 * PT;

const INK: u32 = 0x18181b;
const GUIDE: u32 = 0x9ecbff;
const GRID: u32 = 0xe4e4e7;

// 度量页上被测字形所在的格子。
const M_ROW_FULL: usize = 1;
const M_ROW_X: usize = 4;
const M_COL_A: usize = 3;
const M_COL_B: usize = 13;
const M_ROW_Y1: usize = 8;
const M_ROW_Y2: usize = 16;

const FONT_SAMPLE: &str = "永和九年岁在癸丑暮春之初";

// ───────────── 字体 ─────────────

struct Fonts {
    set: FontSet,
    fangsong: FontKind,
    heiti: FontKind,
    kaiti: FontKind,
    songti: FontKind,
}

fn system_font(file: &str) -> FontSpec {
    FontSpec::Path(PathBuf::from(r"C:\Windows\Fonts").join(file))
}

fn build_fonts() -> Fonts {
    let mut set = FontSet::default();
    set.cjk_language = Some("zh-CN".into());
    let fangsong = set.add(FontStack::proportional(vec![system_font("simfang.ttf")]));
    let heiti = set.add(FontStack::proportional(vec![system_font("simhei.ttf")]));
    let kaiti = set.add(FontStack::proportional(vec![system_font("simkai.ttf")]));
    let songti = set.add(FontStack::proportional(vec![system_font("simsun.ttc")]));
    Fonts { set, fangsong, heiti, kaiti, songti }
}

// ───────────── 显示列表 ─────────────

enum Cmd {
    Rect { rect: Rect, color: Color },
    Line { from: (f32, f32), to: (f32, f32), width: f32, color: Color },
    Text { font: Font, at: (f32, f32), text: String, color: Color },
}

struct PageData {
    cmds: Vec<Cmd>,
}

struct Placed {
    x: f32,
    top: f32,
    ch: char,
}

fn is_fullwidth(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x20000..=0x3FFFD)
}

fn cell_origin(col: usize, row: usize) -> (f32, f32) {
    (MARGIN_LEFT + col as f32 * CELL_W, MARGIN_TOP + row as f32 * CELL_H)
}

fn line_top_in_row(m: &Metrics, row_top: f32) -> f32 {
    row_top + (CELL_H - (m.ascent + m.descent)) / 2.0
}

/// 我们的网格排版：逐字算出位置，满行折到下一行。cpui 不参与断行。
fn place_paragraph(
    system: &FontSystem,
    font: Font,
    col_start: usize,
    row_start: usize,
    text: &str,
) -> Vec<Placed> {
    let m = system.metrics(font);
    let x_end = MARGIN_LEFT + BODY_W;
    let mut out = Vec::new();
    let mut row = row_start;
    let mut pen = MARGIN_LEFT + col_start as f32 * CELL_W;

    for ch in text.chars() {
        let advance = if is_fullwidth(ch) {
            CELL_W
        } else {
            system.measure(font, ch.encode_utf8(&mut [0u8; 4]))
        };
        if pen + advance > x_end + 0.01 {
            row += 1;
            pen = MARGIN_LEFT;
        }
        if row >= ROWS {
            break;
        }
        let row_top = MARGIN_TOP + row as f32 * CELL_H;
        out.push(Placed { x: pen, top: line_top_in_row(&m, row_top), ch });
        pen += advance;
    }
    out
}

fn push_paragraph(
    cmds: &mut Vec<Cmd>,
    system: &FontSystem,
    font: Font,
    col: usize,
    row: usize,
    text: &str,
) {
    for p in place_paragraph(system, font, col, row, text) {
        cmds.push(Cmd::Text {
            font,
            at: (p.x, p.top),
            text: p.ch.to_string(),
            color: Color::hex(INK),
        });
    }
}

fn push_frame(cmds: &mut Vec<Cmd>, with_grid: bool) {
    let (bx, by) = (MARGIN_LEFT, MARGIN_TOP);
    let guide = Color::hex(GUIDE);
    if with_grid {
        let grid = Color::hex(GRID);
        for c in 1..COLS {
            let x = bx + c as f32 * CELL_W;
            cmds.push(Cmd::Line { from: (x, by), to: (x, by + BODY_H), width: 0.25, color: grid });
        }
        for r in 1..ROWS {
            let y = by + r as f32 * CELL_H;
            cmds.push(Cmd::Line { from: (bx, y), to: (bx + BODY_W, y), width: 0.25, color: grid });
        }
    }
    for (from, to) in [
        ((bx, by), (bx + BODY_W, by)),
        ((bx, by + BODY_H), (bx + BODY_W, by + BODY_H)),
        ((bx, by), (bx, by + BODY_H)),
        ((bx + BODY_W, by), (bx + BODY_W, by + BODY_H)),
    ] {
        cmds.push(Cmd::Line { from, to, width: 0.5, color: guide });
    }
}

// ───────────── 三个验证页 ─────────────

fn page_background() -> Cmd {
    Cmd::Rect { rect: Rect::new(0.0, 0.0, PAGE_W, PAGE_H), color: Color::hex(0xffffff) }
}

fn sample_page(fonts: &Fonts, system: &FontSystem) -> PageData {
    let mut cmds = vec![page_background()];
    push_frame(&mut cmds, true);

    let lines: [(usize, FontKind, f32, &str); 11] = [
        (0, fonts.heiti, SIZE_2, "关于开展机关公文格式规范化工作的通知"),
        (3, fonts.fangsong, SIZE_3, "各科室、各直属单位："),
        (5, fonts.fangsong, SIZE_3, "为进一步提高机关公文质量，现就公文格式规范化工作有关事项通知如下。"),
        (8, fonts.kaiti, SIZE_3, "（一）提高思想认识"),
        (10, fonts.fangsong, SIZE_3, "公文是机关运转的重要载体，格式规范与否直接体现机关工作水平。"),
        (12, fonts.fangsong, SIZE_3, "标点测试：，。、；：“”‘’（）《》——……·【】"),
        (14, fonts.fangsong, SIZE_3, "数字西文混排：2026年12月21日，GB/T 9704-2012，A4，28字/行，22行/页。"),
        (16, fonts.fangsong, SIZE_3, "生僻字与超平面字符：𠀀龘齉靐齾爩麤龗"),
        (18, fonts.songti, SIZE_4, "四号宋体对照：抄送机关名称，印发机关和印发日期。"),
        (20, fonts.heiti, SIZE_3, "一级标题黑体三号对照"),
        (21, fonts.kaiti, SIZE_3, "二级标题楷体三号对照"),
    ];
    for (row, kind, size, text) in lines {
        push_paragraph(&mut cmds, system, Font::new(kind, size), 0, row, text);
    }

    PageData { cmds }
}

fn measure_page(fonts: &Fonts, system: &FontSystem) -> PageData {
    let mut cmds = vec![page_background()];
    push_frame(&mut cmds, true);

    let body = Font::new(fonts.fangsong, SIZE_3);
    let m = system.metrics(body);
    let mut put = |col: usize, row: usize, ch: &str| {
        let (x, y) = cell_origin(col, row);
        cmds.push(Cmd::Text {
            font: body,
            at: (x, line_top_in_row(&m, y)),
            text: ch.to_string(),
            color: Color::hex(INK),
        });
    };

    // 第 1 行：28 个"国"各占一格，用来核对每格落字。
    for col in 0..COLS {
        put(col, M_ROW_FULL, "国");
    }
    // 横向间距：同一行两个"田"，相隔 10 格。
    for col in [M_COL_A, M_COL_B] {
        put(col, M_ROW_X, "田");
    }
    // 纵向间距：同一列两个"田"，相隔 8 行。
    for row in [M_ROW_Y1, M_ROW_Y2] {
        put(M_COL_A, row, "田");
    }

    PageData { cmds }
}

fn fonts_page(fonts: &Fonts, system: &FontSystem) -> PageData {
    let mut cmds = vec![page_background()];
    push_frame(&mut cmds, true);

    let kinds = [
        ("simfang.ttf 仿宋", fonts.fangsong),
        ("simhei.ttf 黑体", fonts.heiti),
        ("simkai.ttf 楷体", fonts.kaiti),
        ("simsun.ttc 宋体", fonts.songti),
        ("FontKind::Ui 系统默认", FontKind::Ui),
    ];
    for (i, (label, kind)) in kinds.iter().enumerate() {
        let row = 1 + i * 3;
        push_paragraph(&mut cmds, system, Font::new(FontKind::Ui, SIZE_4), 0, row, label);
        push_paragraph(&mut cmds, system, Font::new(*kind, SIZE_3), 0, row + 1, FONT_SAMPLE);
    }

    PageData { cmds }
}

// ───────────── 回放：把显示列表交给 cpui 画 ─────────────

fn replay(p: &mut Painter<'_>, page: &PageData) {
    for cmd in &page.cmds {
        match cmd {
            Cmd::Rect { rect, color } => p.rect(*rect, *color),
            Cmd::Line { from, to, width, color } => p.line(*from, *to, *width, *color),
            Cmd::Text { font, at, text, color } => p.text(*font, *at, text.as_str(), *color),
        }
    }
}

struct Probe {
    pages: Vec<PageData>,
    index: usize,
}

impl App for Probe {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let page = &self.pages[self.index];
        ui.canvas(Sizing::FILL, Sizing::FILL).paint(|p| {
            let (w, h) = p.size();
            // 第一帧 size 为 0，直接返回。
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            p.rect(Rect::new(0.0, 0.0, w, h), Color::hex(0xffffff));
            p.opaque();
            replay(p, page);
        });
    }
}

// ───────────── 离屏渲染与像素分析 ─────────────

fn render<A: App>(app: A, fonts: &Fonts, scale: f32) -> Result<Offscreen, Box<dyn Error>> {
    render_with(app, &fonts.set, scale)
}

fn render_with<A: App>(
    mut app: A,
    set: &FontSet,
    scale: f32,
) -> Result<Offscreen, Box<dyn Error>> {
    let mut target = Offscreen::with_fonts(PAGE_W, PAGE_H, scale, set).map_err(|e| e.to_string())?;
    let mut ctx = Context::new(Theme::light());
    // 第一帧画布尺寸为 0，跑三帧确保布局稳定。
    for _ in 0..3 {
        ctx.frame(&mut target, &mut app);
    }
    Ok(target)
}

fn render_page(page: PageData, fonts: &Fonts, scale: f32) -> Result<Offscreen, Box<dyn Error>> {
    render(Probe { pages: vec![page], index: 0 }, fonts, scale)
}

/// 图片探针：`Painter` 没有图片方法，图片要走 `custom_area` + `App::paint` + `Frame`。
struct ImageProbe {
    rgba: Vec<u8>,
    w: u32,
    h: u32,
    at: (f32, f32),
    to: (f32, f32),
}

impl App for ImageProbe {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.custom_area(1, Sizing::FILL, Sizing::FILL);
    }

    fn paint(&mut self, _tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        let clip = frame.bounds();
        frame.pixels_scaled(
            Rect::new(rect.x + self.at.0, rect.y + self.at.1, self.to.0, self.to.1),
            self.w,
            self.h,
            &self.rgba,
            clip,
        );
    }
}

fn snapshot_to_png(snap: &Snapshot) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(snap.pixels.len() * 4);
    for &px in &snap.pixels {
        rgba.push(((px >> 16) & 0xff) as u8);
        rgba.push(((px >> 8) & 0xff) as u8);
        rgba.push((px & 0xff) as u8);
        rgba.push(((px >> 24) & 0xff) as u8);
    }
    cpui_render::png::encode(snap.width, snap.height, &rgba)
}

/// 区域内深色像素的包围盒 (min_x, min_y, max_x, max_y)，物理像素。
fn ink_bbox(snap: &Snapshot, rect: (u32, u32, u32, u32)) -> Option<(u32, u32, u32, u32)> {
    let (x0, y0, x1, y1) = rect;
    let mut out: Option<(u32, u32, u32, u32)> = None;
    for y in y0..y1.min(snap.height) {
        for x in x0..x1.min(snap.width) {
            let px = snap.pixels[y as usize * snap.width as usize + x as usize];
            let (r, g, b) = ((px >> 16) & 0xff, (px >> 8) & 0xff, px & 0xff);
            let lum = (r * 299 + g * 587 + b * 114) / 1000;
            if lum < 160 {
                out = Some(match out {
                    None => (x, y, x, y),
                    Some((a, b, c, d)) => (a.min(x), b.min(y), c.max(x), d.max(y)),
                });
            }
        }
    }
    out
}

fn ink_hash(snap: &Snapshot, rect: (u32, u32, u32, u32)) -> u64 {
    let (x0, y0, x1, y1) = rect;
    let mut h: u64 = 0xcbf29ce484222325;
    for y in y0..y1.min(snap.height) {
        for x in x0..x1.min(snap.width) {
            let px = snap.pixels[y as usize * snap.width as usize + x as usize];
            if (px >> 16) & 0xff < 160 {
                h ^= u64::from(x) << 32 | u64::from(y);
                h = h.wrapping_mul(0x100000001b3);
            }
        }
    }
    h
}

fn logical_rect(x: f32, y: f32, w: f32, h: f32, scale: f32) -> (u32, u32, u32, u32) {
    (
        (x * scale).floor() as u32,
        (y * scale).floor() as u32,
        ((x + w) * scale).ceil() as u32,
        ((y + h) * scale).ceil() as u32,
    )
}

fn cell_rect(col: usize, row: usize, scale: f32) -> (u32, u32, u32, u32) {
    let (x, y) = cell_origin(col, row);
    logical_rect(x, y, CELL_W, CELL_H, scale)
}

// ───────────── 探针主体 ─────────────

fn run_probe(fonts: &Fonts, system: &FontSystem) -> Result<(), Box<dyn Error>> {
    fs::create_dir_all("fixtures")?;

    println!("== 1. 字体按路径加载 ==");
    for (file, kind) in [
        ("simfang.ttf", fonts.fangsong),
        ("simhei.ttf", fonts.heiti),
        ("simkai.ttf", fonts.kaiti),
        ("simsun.ttc", fonts.songti),
    ] {
        let path = PathBuf::from(r"C:\Windows\Fonts").join(file);
        let font = Font::new(kind, SIZE_3);
        let m = system.metrics(font);
        println!(
            "  {file:<14} 文件存在={:<5} 三号字 advance(国)={:.4} ascent={:.3} descent={:.3}",
            path.exists(),
            system.measure(font, "国"),
            m.ascent,
            m.descent
        );
    }

    println!("\n== 2. 度量精度 ==");
    println!("  3 号字 = {SIZE_3:.4} 逻辑像素，格宽 = {CELL_W:.4}，格高 = {CELL_H:.4}");
    let body = Font::new(fonts.fangsong, SIZE_3);
    let one = system.measure(body, "国");
    let line = system.measure(body, &"国".repeat(COLS));
    println!("  单字 advance  = {one:.4}   期望 {SIZE_3:.4}   误差 {:+.4}", one - SIZE_3);
    println!(
        "  28 字 advance = {line:.4}   期望 {:.4}   误差 {:+.4}",
        28.0 * SIZE_3,
        line - 28.0 * SIZE_3
    );
    println!(
        "  28 字需占 {:.4}，版心仅 {:.4} → 每行 28 字需压缩 {:.2}%",
        line,
        BODY_W,
        (1.0 - BODY_W / line) * 100.0
    );
    println!("  西文 advance(0) = {:.4}", system.measure(body, "0"));

    println!("\n== 3. 逐字定位精度（scale=2.0，物理像素）==");
    let scale = 2.0;
    let measure = render_page(measure_page(fonts, system), fonts, scale)?;
    let msnap = measure.snapshot();
    println!("  画布 {}×{}", msnap.width, msnap.height);

    let mut misplaced = 0;
    let mut empty = 0;
    for col in 0..COLS {
        let (x0, y0, x1, y1) = cell_rect(col, M_ROW_FULL, scale);
        match ink_bbox(msnap, (x0, y0, x1, y1)) {
            None => empty += 1,
            Some((bx0, by0, bx1, by1)) => {
                if bx0 < x0 || bx1 >= x1 || by0 < y0 || by1 >= y1 {
                    misplaced += 1;
                }
            }
        }
    }
    println!("  满行 28 格：空格 {empty} 个，越界 {misplaced} 个");

    let (ax0, ay0, ax1, ay1) = cell_rect(M_COL_A, M_ROW_X, scale);
    let (bx0, by0, bx1, by1) = cell_rect(M_COL_B, M_ROW_X, scale);
    if let (Some(a), Some(b)) = (
        ink_bbox(msnap, (ax0, ay0, ax1, ay1)),
        ink_bbox(msnap, (bx0, by0, bx1, by1)),
    ) {
        let expect = 10.0 * CELL_W * scale;
        let got_x = b.0 as f32 - a.0 as f32;
        let got_y = b.1 as f32 - a.1 as f32;
        println!(
            "  横向 10 格：期望 {expect:.3} 实测 {got_x:.3} 误差 {:+.3}px；纵向漂移 {got_y:+.3}px",
            got_x - expect
        );
    } else {
        println!("  横向测试：字形缺失");
    }

    let (cx0, cy0, cx1, cy1) = cell_rect(M_COL_A, M_ROW_Y1, scale);
    let (dx0, dy0, dx1, dy1) = cell_rect(M_COL_A, M_ROW_Y2, scale);
    if let (Some(c), Some(d)) = (
        ink_bbox(msnap, (cx0, cy0, cx1, cy1)),
        ink_bbox(msnap, (dx0, dy0, dx1, dy1)),
    ) {
        let expect = (M_ROW_Y2 - M_ROW_Y1) as f32 * CELL_H * scale;
        let got = d.1 as f32 - c.1 as f32;
        let got_x = d.0 as f32 - c.0 as f32;
        println!(
            "  纵向 8 行：期望 {expect:.3} 实测 {got:.3} 误差 {:+.3}px；横向漂移 {got_x:+.3}px",
            got - expect
        );
    } else {
        println!("  纵向测试：字形缺失");
    }

    println!("\n== 4. 四个字体是否真的不同（墨迹哈希）==");
    let fontpage = render_page(fonts_page(fonts, system), fonts, 1.0)?;
    let fsnap = fontpage.snapshot();
    let mut hashes = Vec::new();
    for i in 0..5 {
        let row = 2 + i * 3;
        let rect = logical_rect(MARGIN_LEFT, MARGIN_TOP + row as f32 * CELL_H, BODY_W, CELL_H, 1.0);
        hashes.push(ink_hash(fsnap, rect));
    }
    let labels = ["仿宋", "黑体", "楷体", "宋体", "系统默认"];
    for (i, label) in labels.iter().enumerate() {
        println!("  {label:<8} {:016x}", hashes[i]);
    }
    let mut dup = Vec::new();
    for i in 0..5 {
        for j in i + 1..5 {
            if hashes[i] == hashes[j] {
                dup.push(format!("{}={}", labels[i], labels[j]));
            }
        }
    }
    if dup.is_empty() {
        println!("  五种字体墨迹互不相同 → 四个自定义字体均已按路径加载");
    } else {
        println!("  !! 出现重复墨迹（疑似回退）：{}", dup.join(", "));
    }

    println!("\n== 5. 导出 PNG ==");
    let sample = render_page(sample_page(fonts, system), fonts, 1.0)?;
    let ssnap = sample.snapshot();
    for (snap, name) in [(ssnap, "sample"), (msnap, "measure"), (fsnap, "fonts")] {
        let path = format!("fixtures/{name}.png");
        fs::write(&path, snapshot_to_png(snap))?;
        println!("  {path}  {}×{}", snap.width, snap.height);
    }

    println!("\n== 6. 像素格式抽查 ==");
    println!("  左上角像素 = {:#010x}（白底应接近 0xffffffff）", ssnap.pixels[0]);

    image_probe(fonts)?;
    fallback_probe()?;
    scroll_probe(fonts, system)?;

    Ok(())
}

/// 图片：按绝对坐标绘制并缩放，量出实际落点。
fn image_probe(fonts: &Fonts) -> Result<(), Box<dyn Error>> {
    println!("\n== 7. 图片按绝对坐标绘制 ==");
    let (w, h) = (4u32, 2u32);
    let rgba: Vec<u8> = (0..w * h).flat_map(|_| [255u8, 0, 0, 255]).collect();
    let app = ImageProbe { rgba, w, h, at: (100.0, 100.0), to: (200.0, 100.0) };
    let target = render(app, fonts, 1.0)?;
    let snap = target.snapshot();

    match ink_bbox(snap, (0, 0, snap.width, snap.height)) {
        Some((x0, y0, x1, y1)) => println!(
            "  4×2 纯红块放大到 200×100，落在 ({x0},{y0})-({x1},{y1})，期望 (100,100)-(299,199)"
        ),
        None => println!("  !! 图片未绘制"),
    }
    fs::write("fixtures/image.png", snapshot_to_png(snap))?;
    println!("  fixtures/image.png  {}×{}", snap.width, snap.height);
    Ok(())
}

const RARE: &str = "𠀀𠀁龘齉";

/// 生僻字回退：超 BMP 的 CJK 扩展 B 区字符能否拿到字形。
fn fallback_probe() -> Result<(), Box<dyn Error>> {
    println!("\n== 8. 生僻字回退（𠀀 U+20000 属 CJK 扩展 B）==");

    let mut set = FontSet::default();
    set.cjk_language = Some("zh-CN".into());
    let only_fang = set.add(FontStack::proportional(vec![system_font("simfang.ttf")]));
    let fang_extb = set.add(FontStack::proportional(vec![
        system_font("simfang.ttf"),
        system_font("simsunb.ttf"),
    ]));
    let only_extb = set.add(FontStack::proportional(vec![system_font("simsunb.ttf")]));
    let only_hei = set.add(FontStack::proportional(vec![system_font("simhei.ttf")]));

    println!("  cpui 枚举到的相关字体族：");
    let mut found = 0;
    for f in cpui_render::installed_fonts() {
        let hit = f.name.contains("SimSun")
            || f.name.contains("Ext")
            || f.aliases.iter().any(|a| a.contains("Ext") || a.contains("SimSun"));
        if hit {
            println!("    {}  别名 {:?}", f.name, f.aliases);
            found += 1;
        }
    }
    if found == 0 {
        println!("    （未枚举到任何 SimSun/Ext 字体族）");
    }

    let system = FontSystem::new(&set).map_err(|e| e.to_string())?;
    let mut cmds = vec![page_background()];
    push_frame(&mut cmds, true);
    let stacks: [(usize, &str, FontKind); 5] = [
        (1, "仿宋单字体", only_fang),
        (4, "仿宋 + simsunb.ttf", fang_extb),
        (7, "simsunb.ttf 单字体", only_extb),
        (10, "黑体单字体", only_hei),
        (13, "系统默认 Ui", FontKind::Ui),
    ];
    for (row, label, kind) in stacks {
        push_paragraph(&mut cmds, &system, Font::new(FontKind::Ui, SIZE_4), 0, row, label);
        push_paragraph(&mut cmds, &system, Font::new(kind, SIZE_3), 0, row + 1, RARE);
    }

    // 缺字检测：用 OutlineFonts::glyph 查覆盖率，而不是看有没有墨（豆腐块也有墨）。
    println!("  缺字检测（OutlineFonts::glyph，None 表示无字体可提供该字形）：");
    let outlines = cpui_render::OutlineFonts::new();
    let stacks: [(&str, Vec<FontSpec>); 4] = [
        ("仿宋", vec![system_font("simfang.ttf")]),
        ("仿宋+simsunb", vec![system_font("simfang.ttf"), system_font("simsunb.ttf")]),
        ("黑体", vec![system_font("simhei.ttf")]),
        ("空栈（仅系统回退）", vec![]),
    ];
    for (label, specs) in &stacks {
        let f = cpui_render::OutlineFont::new(specs);
        let mut line = String::new();
        for c in RARE.chars() {
            line.push_str(&format!(
                " {}=U+{:04X}:{}",
                c,
                c as u32,
                if outlines.glyph(f, c).is_some() { "有" } else { "无" }
            ));
        }
        println!("    {label:<20}{line}");
    }

    let target = render_with(Probe { pages: vec![PageData { cmds }], index: 0 }, &set, 1.0)?;
    let snap = target.snapshot();
    fs::write("fixtures/fallback.png", snapshot_to_png(snap))?;
    println!("  fixtures/fallback.png  {}×{}（需肉眼看豆腐块 vs 真实字形）", snap.width, snap.height);
    Ok(())
}

/// 滚动探针：10 页放进滚动容器，量偏移量与画面变化。
struct ScrollProbe {
    pages: Vec<PageData>,
    to_end: bool,
    offset: f32,
}

impl App for ScrollProbe {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let pages = &self.pages;
        let (_, area) = ui.scroll().w_fill().h(PAGE_H).children_with_response(|ui| {
            for page in pages {
                ui.canvas(PAGE_W, PAGE_H).paint(|p| replay(p, page));
            }
        });
        self.offset = ui.scroll_offset(&area);
        if std::mem::take(&mut self.to_end) {
            ui.scroll_to_end(&area);
        }
    }
}

fn scroll_probe(fonts: &Fonts, system: &FontSystem) -> Result<(), Box<dyn Error>> {
    println!("\n== 9. 滚动（10 页，内容高 {:.0} 逻辑像素）==", 10.0 * PAGE_H);
    let pages: Vec<PageData> = (0..10)
        .map(|i| {
            let mut page = sample_page(fonts, system);
            let label = format!("第 {} 页 / 共 10 页", i + 1);
            push_paragraph(&mut page.cmds, system, Font::new(fonts.heiti, SIZE_3), 0, 2, &label);
            page
        })
        .collect();
    let mut target = Offscreen::with_fonts(PAGE_W, PAGE_H, 1.0, &fonts.set)
        .map_err(|e| e.to_string())?;
    let mut ctx = Context::new(Theme::light());
    let mut app = ScrollProbe { pages, to_end: false, offset: 0.0 };

    let full = |t: &Offscreen| {
        let s = t.snapshot();
        ink_hash(s, (0, 0, s.width, s.height))
    };

    for _ in 0..3 {
        ctx.frame(&mut target, &mut app);
    }
    let (hash_a, off_a) = (full(&target), app.offset);

    app.to_end = true;
    for _ in 0..3 {
        ctx.frame(&mut target, &mut app);
    }
    let (hash_b, off_b) = (full(&target), app.offset);

    println!("  初始偏移 {off_a:.1} → 滚到末尾 {off_b:.1}");
    println!(
        "  画面墨迹 {:016x} → {:016x}  {}",
        hash_a,
        hash_b,
        if hash_a != hash_b { "内容已随滚动改变" } else { "!! 内容未变" }
    );
    Ok(())
}

/// 窗口模式：滚动翻页 + 中文输入法。
struct WindowProbe {
    pages: Vec<PageData>,
    note: String,
}

impl App for WindowProbe {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.column().w_fill().h_fill().p(12).gap(8).children(|ui| {
            ui.text("IME 测试：点下面的输入条，用中文输入法打字；字应出现在框里，候选框不遮挡输入条").muted();

            // 输入条放在滚动区之前并画出来，否则只有一个透明画布，看不见。
            let shown = if self.note.is_empty() {
                "点这里，然后用中文输入法打字…".to_string()
            } else {
                self.note.clone()
            };
            let had_text = !self.note.is_empty();
            let editor = ui.canvas(Sizing::FILL, 36).ime().paint(|p| {
                let (w, h) = p.size();
                let focused = p.response().focused();
                let bg = Color::hex(0xFFFFFF);
                let border = if focused { Color::hex(0x1C232B) } else { Color::hex(0x8A94A6) };
                p.rect(Rect::new(0.0, 0.0, w, h), bg);
                p.line((0.0, 0.0), (w, 0.0), 1.0, border);
                p.line((0.0, h), (w, h), 1.0, border);
                p.line((0.0, 0.0), (0.0, h), 1.0, border);
                p.line((w, 0.0), (w, h), 1.0, border);
                let ink = if had_text { Color::hex(0x1C232B) } else { Color::hex(0x5F6B7A) };
                let text_top = (h - 18.0) * 0.5;
                p.text(Font::ui(14.0), (8.0, text_top), shown.as_str(), ink);
            });
            if let Some(ime) = ui.ime_on(&editor) {
                self.note.push_str(ime.text());
            }
            ui.text(format_args!("输入法上屏：{}", self.note));

            let pages = &self.pages;
            ui.scroll().w_fill().h_fill().children(|ui| {
                for page in pages {
                    ui.canvas(PAGE_W, PAGE_H).paint(|p| replay(p, page));
                }
            });
        });
    }
}

/// 生成 30 页（约 20,000 中文字符）的公文样本，供真实 TextInput 生存门禁探针使用。
fn build_30_page_sample() -> String {
    let para = "各地区、各部门要认真贯彻执行本通知要求，结合本单位工作实际抓好贯彻落实，确保各项任务按期高质量完成，及时总结典型经验与存在的问题并形成书面材料按要求报送。";
    let mut out = String::with_capacity(65_000);
    for section in 1..=30 {
        out.push_str(&format!("# 第{section}部分工作安排\n\n"));
        for p in 1..=9 {
            out.push_str(&format!("（{p}）{para}\n\n"));
        }
    }
    out
}

/// 真实 `TextInput` 门禁探针（离屏自动门禁 + 窗口人工交互门禁共用状态）。
struct TextInputGateApp {
    text: String,
    highlights: Vec<(std::ops::Range<usize>, Color)>,
    pending_select: Option<std::ops::Range<usize>>,
    pending_replace: Option<(std::ops::Range<usize>, String)>,
    shortcut_hits: Vec<&'static str>,
    last_caret: Option<usize>,
    last_caret_y: Option<f32>,
    status: String,
}

impl TextInputGateApp {
    fn new(text: String) -> Self {
        let len = text.len();
        let mut highlights = Vec::new();
        if len >= 24 {
            highlights.push((0..24.min(len), Color::hex(0xFDECEA)));
        }
        if len >= 180 {
            let s = text.floor_char_boundary(120);
            let e = text.floor_char_boundary(180);
            if s < e {
                highlights.push((s..e, Color::hex(0xFFF4D6)));
            }
        }
        Self {
            text,
            highlights,
            pending_select: None,
            pending_replace: None,
            shortcut_hits: Vec::new(),
            last_caret: None,
            last_caret_y: None,
            status: "就绪：请测 IME、Ctrl+B、Ctrl+1、Ctrl+Z、跳转末尾".to_string(),
        }
    }
}

impl App for TextInputGateApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.column().w_fill().h_fill().p(12).gap(8).children(|ui| {
            ui.row().gap(8).children(|ui| {
                if ui.button("跳到末尾(select_text)").clicked() {
                    let end = self.text.len();
                    let start = self.text.floor_char_boundary(end.saturating_sub(30));
                    self.pending_select = Some(start..end);
                    self.status = "已请求 select_text 跳至末尾".to_string();
                }
                if ui.button("加粗选区(replace_text)").clicked() {
                    if let Some(pos) = self.last_caret {
                        let at = self.text.floor_char_boundary(pos.min(self.text.len()));
                        self.pending_replace = Some((at..at, "**重点**".to_string()));
                        self.status = "已通过 replace_text 插入，按 Ctrl+Z 测撤销".to_string();
                    }
                }
                ui.text(self.status.as_str()).muted();
            });

            let text_len = self.text.len();
            let mut input = ui
                .textarea(&mut self.text)
                .autofocus()
                .w_fill()
                .h_fill();
            for (range, color) in &self.highlights {
                if range.end <= text_len {
                    input = input.highlight(range.clone(), *color);
                }
            }
            let resp = input.response();

            if let Some(range) = self.pending_select.take() {
                ui.select_text(&resp, range);
            }
            if let Some((range, replacement)) = self.pending_replace.take() {
                ui.replace_text(&resp, range, &replacement);
            }

            // 测试 TextInput 聚焦时的快捷键拦截（R-06）
            if ui.shortcut_pressed(Shortcut::command('b')) {
                self.shortcut_hits.push("ctrl-b");
                if let Some(sel) = ui.text_selection(&resp) {
                    let r = sel.range();
                    let wrapped = format!("**{}**", &self.text[r.clone()]);
                    ui.replace_text(&resp, r.clone(), &wrapped);
                    self.status = "Ctrl+B 触发 replace_text".to_string();
                }
            }
            if ui.shortcut_pressed(Shortcut::command('1')) {
                self.shortcut_hits.push("ctrl-1");
                if let Some(sel) = ui.text_selection(&resp) {
                    let r = sel.range();
                    ui.replace_text(&resp, r.start..r.start, "# ");
                    self.status = "Ctrl+1 触发 replace_text".to_string();
                }
            }
            if ui.shortcut_pressed(Shortcut::command('f')) {
                self.shortcut_hits.push("ctrl-f");
                self.status = "Ctrl+F 触发查找条".to_string();
            }
            if ui.shortcut_pressed(Shortcut::command('s')) {
                self.shortcut_hits.push("ctrl-s");
                self.status = "Ctrl+S 触发外部保存（不重写 buffer）".to_string();
            }

            if let Some(sel) = ui.text_selection(&resp) {
                self.last_caret = Some(sel.caret);
                self.last_caret_y = Some(sel.caret_rect.y);
            }
        });
    }
}

/// 离屏自动化门禁：实测真实 TextInput 的 highlight、select_text、replace_text+Undo、
/// 快捷键拦截与 30 页（~2 万汉字）CPU 帧耗时。
fn run_text_input_gate(fonts: &Fonts) -> Result<(), Box<dyn Error>> {
    println!("=== 阶段 4 前置门禁：cpui 0.4.2 真实 TextInput 生存探针 ===");
    let mut target = Offscreen::with_fonts(960.0, 640.0, 1.0, &fonts.set)
        .map_err(|e| e.to_string())?;
    let mut ctx = Context::new(Theme::light());

    // 1. 短文档功能门禁：highlight / select_text / replace_text + Undo / 快捷键拦截 / 外部保存不丢撤销
    let short_init = "第一段测试文字。\n\n第二段需要加粗与替换的内容。\n".to_string();
    let mut app = TextInputGateApp::new(short_init.clone());
    for _ in 0..3 {
        ctx.frame(&mut target, &mut app);
    }
    let hash_initial = ink_hash(target.snapshot(), (0, 0, 960, 640));

    // (a) highlight 渲染确实改变像素（不是空操作）
    let mut app_no_hl = TextInputGateApp::new(short_init.clone());
    app_no_hl.highlights.clear();
    let mut target2 = Offscreen::with_fonts(960.0, 640.0, 1.0, &fonts.set)
        .map_err(|e| e.to_string())?;
    let mut ctx2 = Context::new(Theme::light());
    for _ in 0..3 {
        ctx2.frame(&mut target2, &mut app_no_hl);
    }
    let hash_no_hl = ink_hash(target2.snapshot(), (0, 0, 960, 640));
    let gate_highlight = hash_initial != hash_no_hl;
    println!(
        "  [1] Element::highlight 背景色带：{} (有高亮 {:016x} vs 无高亮 {:016x})",
        if gate_highlight { "PASS" } else { "FAIL" },
        hash_initial,
        hash_no_hl
    );

    // (b) 聚焦状态下快捷键拦截（Ctrl+B / Ctrl+1 / Ctrl+F / Ctrl+S）与 replace_text + Undo
    let target_word = "加粗";
    let start = app.text.find(target_word).unwrap();
    let end = start + target_word.len();
    app.pending_select = Some(start..end);
    ctx.frame(&mut target, &mut app);

    // 模拟按 Ctrl+B：由 shortcut_pressed 触发 ui.replace_text
    ctx.input.shortcuts.push(Shortcut::command('b'));
    ctx.frame(&mut target, &mut app);
    let after_ctrl_b = app.text.clone();
    let ctrl_b_ok = after_ctrl_b.contains("**加粗**") && app.shortcut_hits.contains(&"ctrl-b");

    // 模拟按 Ctrl+S（外部写盘，不重写 buffer）再按 Ctrl+Z（Undo）
    ctx.input.shortcuts.push(Shortcut::command('s'));
    ctx.frame(&mut target, &mut app);
    let ctrl_s_ok = app.shortcut_hits.contains(&"ctrl-s");

    ctx.input.keys.push(Key::Undo);
    ctx.frame(&mut target, &mut app);
    let undo_after_replace_ok = app.text == short_init;

    // 再按 Ctrl+Y（Redo）确认重做也能恢复
    ctx.input.keys.push(Key::Redo);
    ctx.frame(&mut target, &mut app);
    let redo_ok = app.text == after_ctrl_b;

    // 模拟 Ctrl+F / Ctrl+1
    ctx.input.shortcuts.push(Shortcut::command('f'));
    ctx.frame(&mut target, &mut app);
    let ctrl_f_ok = app.shortcut_hits.contains(&"ctrl-f");

    println!(
        "  [2] 快捷键拦截（Ctrl+B/Ctrl+S/Ctrl+F）：{}",
        if ctrl_b_ok && ctrl_s_ok && ctrl_f_ok { "PASS" } else { "FAIL" }
    );
    println!(
        "  [3] replace_text + 外部保存后 Undo/Redo（C-49 / R-06）：{} (undo={}, redo={})",
        if undo_after_replace_ok && redo_ok { "PASS" } else { "FAIL" },
        undo_after_replace_ok,
        redo_ok
    );

    // (c) 反证：外部直接改写 String（不走 replace_text）是否确实会清撤销栈（验证 ADR-0009 警示）
    let before_direct = app.text.clone();
    app.text.push_str("直接改写");
    ctx.frame(&mut target, &mut app);
    ctx.input.keys.push(Key::Undo);
    ctx.frame(&mut target, &mut app);
    let direct_mutation_wipes_undo = app.text != before_direct;
    println!(
        "      (核实 ADR-0009 警示：直接改写 String 触发 History::sync 清空撤销栈 = {direct_mutation_wipes_undo})"
    );

    // 2. 30 页（约 2 万中文字符）大文档门禁：select_text 跳转滚动 + CPU 帧耗时
    let long_doc = build_30_page_sample();
    let char_count = long_doc.chars().count();
    let mut long_app = TextInputGateApp::new(long_doc);
    let mut long_ctx = Context::new(Theme::light());

    let t0 = Instant::now();
    for _ in 0..3 {
        long_ctx.frame(&mut target, &mut long_app);
    }
    let init_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let hash_top = ink_hash(target.snapshot(), (0, 0, 960, 640));

    // select_text 跳转到文末
    let end = long_app.text.len();
    let jump_start = long_app.text.floor_char_boundary(end - 30);
    long_app.pending_select = Some(jump_start..end);
    let t_jump = Instant::now();
    long_ctx.frame(&mut target, &mut long_app);
    let jump_ms = t_jump.elapsed().as_secs_f64() * 1000.0;
    let hash_bottom = ink_hash(target.snapshot(), (0, 0, 960, 640));
    let gate_select_scroll = hash_top != hash_bottom
        && long_app.last_caret == Some(end)
        && long_app.last_caret_y.is_some_and(|y| y > 0.0 && y < 640.0);
    println!(
        "  [4] 30 页大文档（{char_count} 汉字）select_text 跳转滚入视野：{} (caret_y={:?}, 耗时 {jump_ms:.1} ms)",
        if gate_select_scroll { "PASS" } else { "FAIL" },
        long_app.last_caret_y
    );

    // 连续模拟 20 次中文按键打字，测每帧耗时
    let mut frame_ms = Vec::new();
    for i in 0..20 {
        let ch = if i % 2 == 0 { "公" } else { "文" };
        long_ctx.input.text.push_str(ch);
        let ts = Instant::now();
        long_ctx.frame(&mut target, &mut long_app);
        frame_ms.push(ts.elapsed().as_secs_f64() * 1000.0);
    }
    frame_ms.sort_by(|a, b| a.total_cmp(b));
    let avg_ms = frame_ms.iter().sum::<f64>() / frame_ms.len() as f64;
    let p95_ms = frame_ms[(frame_ms.len() * 95 / 100).min(frame_ms.len() - 1)];
    let max_ms = *frame_ms.last().unwrap();
    println!(
        "  [5] 30 页大文档连续输入 CPU 帧耗时（目标 ≤30 ms）：首载3帧 {init_ms:.1} ms，平均 {avg_ms:.1} ms，P95 {p95_ms:.1} ms，最大 {max_ms:.1} ms → {}",
        if p95_ms <= 30.0 {
            "PASS"
        } else if p95_ms <= 60.0 {
            "WARN（超过30ms目标，未达60ms红线）"
        } else {
            "FAIL（超60ms红线）"
        }
    );

    if !(gate_highlight && ctrl_b_ok && ctrl_s_ok && ctrl_f_ok && undo_after_replace_ok && redo_ok && gate_select_scroll) {
        return Err("真实 TextInput 门禁存在失败项".into());
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().collect();
    let fonts = build_fonts();
    let system = FontSystem::new(&fonts.set).map_err(|e| e.to_string())?;

    match args.get(1).map(String::as_str) {
        Some("window") => {
            let pages = vec![
                sample_page(&fonts, &system),
                measure_page(&fonts, &system),
                fonts_page(&fonts, &system),
            ];
            let options = Options::new("cpui-probe").fonts(fonts.set.clone());
            let app = WindowProbe { pages, note: String::new() };
            Ok(cpui::run(options, app)?)
        }
        Some("--gate-text-input") => run_text_input_gate(&fonts),
        Some("--gate-text-input-window") => {
            let options = Options::new("cpui TextInput 生存探针").fonts(fonts.set.clone());
            let app = TextInputGateApp::new(build_30_page_sample());
            Ok(cpui::run(options, app)?)
        }
        _ => run_probe(&fonts, &system),
    }
}
