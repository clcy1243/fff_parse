//! Histogram, levels, point curves and sample tools.
use super::{studio::*, types::*};
use eframe::egui::*;
use fff_viewer::{
    color::{
        flex::{curves::PointCurve, native},
        ManualAdjust,
    },
    config::HistogramScale,
};

type Bins = [[u32; 256]; 4];
type Point = (i64, i64, i64);
const COLORS: [Color32; 7] = [
    INK,
    Color32::from_rgb(255, 111, 103),
    Color32::from_rgb(112, 219, 143),
    Color32::from_rgb(113, 161, 255),
    Color32::from_rgb(83, 215, 234),
    Color32::from_rgb(236, 119, 205),
    Color32::from_rgb(246, 205, 100),
];
const NAMES: [&str; 7] = ["RGB", "R", "G", "B", "C", "M", "Y"];

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Picker {
    Black,
    Gray,
    White,
    Curve,
}
#[derive(Default)]
pub(super) struct Graph {
    channel: usize,
    result: bool,
    dragging: Option<usize>,
    selected_handle: Option<usize>,
    expanded: bool,
    pub selection: Option<usize>,
    hide_others: bool,
}

pub(super) fn channels(ui: &mut Ui, selection: &mut usize, first: usize, end: usize) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.;
        let w = ((ui.available_width() + 3.) / (end - first) as f32 - 3.).floor();
        for ch in first..end {
            let active = *selection == ch - first;
            let color = COLORS[ch];
            let (r, res) = ui.allocate_exact_size(vec2(w, 26.), Sense::click());
            ui.painter().rect_filled(
                r,
                4,
                if active {
                    color.gamma_multiply(0.19)
                } else if res.hovered() {
                    LINE
                } else {
                    WELL
                },
            );
            ui.painter().text(
                r.center(),
                Align2::CENTER_CENTER,
                NAMES[ch],
                FontId::proportional(13.),
                color,
            );
            if active {
                ui.painter().line_segment(
                    [
                        r.left_bottom() + vec2(5., -1.),
                        r.right_bottom() - vec2(5., 1.),
                    ],
                    (2., color),
                );
            }
            if res.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                *selection = ch - first;
            }
        }
    });
}

fn grid(p: &Painter, r: Rect) {
    p.rect_filled(r, 3, WELL);
    for i in 1..4 {
        let m = r.lerp_inside(vec2(i as f32 / 4., i as f32 / 4.));
        p.vline(m.x, r.y_range(), (1., LINE));
        p.hline(r.x_range(), m.y, (1., LINE));
    }
    p.rect_stroke(r, 3, (1., LINE), StrokeKind::Inside);
}

fn distribution(p: &Painter, r: Rect, h: &Bins, ch: usize, scale: HistogramScale, under: bool) {
    use emath::GuiRounding;

    let ppp = p.pixels_per_point();
    let r = r.round_to_pixels(ppp);
    let columns = ((r.width() * ppp).round() as usize).min(256);
    if columns == 0 || r.height() <= 0. {
        return;
    }
    let p = p.with_clip_rect(p.clip_rect().intersect(r));
    let peak = h[if ch == 0 { 3 } else { ch - 1 }]
        .iter()
        .copied()
        .max()
        .unwrap_or(0) as f32;
    // Neighbouring bins share an exact pixel boundary. Independent strokes
    // would snap their centres instead and double the additive colour at seams.
    let boundary =
        |i: usize| (r.left() + r.width() * i as f32 / columns as f32).round_to_pixels(ppp);
    let bin = |i: usize| (i * 256 + columns / 2) / columns;
    for (i, bins) in h[..3].iter().enumerate() {
        if ch != 0 && ch != i + 1 {
            continue;
        }
        let color = COLORS[i + 1];
        let c = color.gamma_multiply(if under { 0.10 } else { 0.47 });
        let fill = Color32::from_rgb_additive(c.r(), c.g(), c.b());
        let mut mesh = Mesh::default();
        mesh.reserve_vertices(4 * columns);
        mesh.reserve_triangles(2 * columns);
        let mut edge = Vec::new();
        let mut left = r.left();
        for x in 0..columns {
            let right = boundary(x + 1);
            // Below 256 physical pixels, keep the tallest sample in each column.
            let count = bins[bin(x)..bin(x + 1)].iter().copied().max().unwrap_or(0);
            let y = r.bottom() - r.height() * scale.map(count as f32, peak);
            if count != 0 {
                mesh.add_colored_rect(
                    Rect::from_min_max(pos2(left, y), pos2(right, r.bottom())),
                    fill,
                );
            }
            if !under {
                edge.push(pos2((left + right) * 0.5, y));
            }
            left = right;
        }
        if !mesh.is_empty() {
            p.add(Shape::mesh(mesh));
        }
        if edge.len() >= 2 {
            p.add(Shape::line(edge, (1., color.gamma_multiply(0.9))));
        }
    }
}

fn sync_master(a: &mut ManualAdjust) {
    for v in [&mut a.levels_black, &mut a.output_shadow] {
        v[0] = v[1].min(v[2]).min(v[3]);
    }
    for v in [&mut a.levels_white, &mut a.output_highlight] {
        v[0] = v[1].max(v[2]).max(v[3]);
    }
}

fn level(a: &mut ManualAdjust, ch: usize, handle: usize, value: f32) {
    for i in 1..4 {
        if ch != 0 && i != ch {
            continue;
        }
        match handle {
            0 => a.levels_black[i] = value.min(a.levels_white[i] - 0.1).max(0.),
            1 if ch != 0 => a.levels_gamma[i] = value.round().clamp(1., 255.) / 128.,
            1 => a.levels_gamma[0] = value,
            2 => a.levels_white[i] = value.max(a.levels_black[i] + 0.1).min(255.),
            3 => a.output_shadow[i] = value.min(a.output_highlight[i] - 1.).max(0.),
            _ => a.output_highlight[i] = value.max(a.output_shadow[i] + 1.).min(255.),
        }
    }
    sync_master(a);
    a.apply_levels = true;
}

fn reset_levels(a: &mut ManualAdjust, ch: usize) {
    for c in 0..4 {
        if ch == 0 || ch == c {
            a.levels_black[c] = 0.;
            a.levels_white[c] = 255.;
            a.levels_gamma[c] = 1.;
            a.output_shadow[c] = 0.;
            a.output_highlight[c] = 255.;
        }
    }
    if ch == 0 {
        a.black_end = 1;
        a.white_end = 1;
    }
    sync_master(a);
}

fn middle(a: &ManualAdjust, ch: usize, native: bool) -> f32 {
    let exponent = if native {
        (a.levels_gamma[0] + 1.) * 0.5
    } else {
        a.levels_gamma[0]
    };
    let t = if ch == 0 {
        0.5_f32.powf(exponent.max(0.005))
    } else {
        a.levels_gamma[ch] * 128. / 255.
    };
    lerp(a.levels_black[ch]..=a.levels_white[ch], t.clamp(0., 1.))
}

fn key_step(ui: &Ui, key: Key) -> i64 {
    take_key(ui.ctx(), key, |_| true)
}

impl Graph {
    pub(super) fn cycle(&mut self, page: usize, count: usize) -> bool {
        match page {
            0 if !self.result => {
                self.selected_handle = Some(self.selected_handle.map_or(0, |i| (i + 1) % 5))
            }
            1 if count > 0 => self.selection = Some(self.selection.map_or(0, |i| (i + 1) % count)),
            _ => return false,
        }
        true
    }
}

fn move_handle(a: &mut ManualAdjust, ch: usize, index: usize, step: f32, native: bool) {
    let value = match index {
        0 => a.levels_black[ch] + step,
        1 if ch == 0 => (a.levels_gamma[0] - step * 0.01).clamp(
            if native { -0.99 } else { 0.01 },
            if native { 9. } else { 10. },
        ),
        1 => a.levels_gamma[ch] * 128. + step,
        2 => a.levels_white[ch] + step,
        3 => a.output_shadow[ch] + step,
        _ => a.output_highlight[ch] + step,
    };
    level(a, ch, index, value);
}

fn handles(
    ui: &mut Ui,
    a: &mut ManualAdjust,
    g: &mut Graph,
    raw: Option<&Bins>,
    out: Option<&Bins>,
    scale: HistogramScale,
    native: bool,
) {
    let ch = g.channel;
    let (bounds, resp) = ui.allocate_exact_size(
        vec2(ui.available_width(), if g.expanded { 127. } else { 177. }),
        Sense::click_and_drag(),
    );
    let r = Rect::from_min_max(bounds.min + vec2(7., 18.), bounds.max - vec2(7., 30.));
    let p = ui.painter_at(bounds);
    grid(&p, r);
    if let Some(hist) = if g.result { out } else { raw } {
        distribution(&p, r, hist, ch, scale, false);
    }
    let x = |v: f32| remap_clamp(v, 0.0..=255., r.x_range());
    let positions = [
        a.levels_black[ch],
        middle(a, ch, native),
        a.levels_white[ch],
        a.output_shadow[ch],
        a.output_highlight[ch],
    ];
    if resp.clicked_elsewhere() || ui.input(|i| i.key_pressed(Key::Escape)) {
        g.selected_handle = None;
    }
    if let Some(index) = g.selected_handle {
        let dx = key_step(ui, Key::ArrowRight) + key_step(ui, Key::ArrowUp)
            - key_step(ui, Key::ArrowLeft)
            - key_step(ui, Key::ArrowDown);
        if dx != 0 {
            move_handle(a, ch, index, dx as f32, native);
        }
    }
    if !ui.input(|i| i.pointer.primary_down()) {
        g.dragging = None;
    }
    if !g.result {
        if resp.is_pointer_button_down_on() || resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let start = ui.input(|i| i.pointer.press_origin()).unwrap_or(pos);
                let range = if start.y < r.top() + 4. { 3..5 } else { 0..3 };
                let handle = *g.dragging.get_or_insert_with(|| {
                    range
                        .min_by(|&i, &j| {
                            (x(positions[i]) - start.x)
                                .abs()
                                .total_cmp(&(x(positions[j]) - start.x).abs())
                        })
                        .unwrap()
                });
                g.selected_handle = Some(handle);
                let value = remap_clamp(pos.x, r.x_range(), 0.0..=255.);
                let value = if handle == 1 {
                    let t = remap_clamp(
                        value,
                        positions[0]..=positions[2].max(positions[0] + 0.01),
                        0.0..=1.,
                    );
                    if ch == 0 {
                        let exponent = -t.max(0.001).log2();
                        if native {
                            (exponent * 2. - 1.).clamp(-0.99, 9.)
                        } else {
                            exponent.clamp(0.01, 10.)
                        }
                    } else {
                        t * 255.
                    }
                } else if handle > 2 {
                    value.round()
                } else {
                    value
                };
                if resp.dragged() || (x(positions[handle]) - pos.x).abs() > 2. {
                    level(a, ch, handle, value);
                }
            }
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            g.dragging = None;
        }
    }
    // A single continuous ramp keeps the strip aligned with the plot edges.
    let mut ramp = Mesh::default();
    for (x, color) in [(r.left(), Color32::BLACK), (r.right(), Color32::WHITE)] {
        ramp.colored_vertex(pos2(x, r.bottom() + 3.), color);
        ramp.colored_vertex(pos2(x, r.bottom() + 10.), color);
    }
    ramp.add_triangle(0, 2, 1);
    ramp.add_triangle(1, 2, 3);
    p.add(Shape::mesh(ramp));

    if !g.result {
        for (i, v) in positions.iter().enumerate() {
            if i > 2 {
                let tip = pos2(x(*v), r.top() - 1.);
                let c = if i == 3 { Color32::BLACK } else { INK };
                p.add(Shape::convex_polygon(
                    vec![tip, tip + vec2(-6., -11.), tip + vec2(6., -11.)],
                    c,
                    (
                        1.,
                        if g.selected_handle == Some(i) {
                            TEAL
                        } else {
                            MUTED
                        },
                    ),
                ));
                continue;
            }
            let c = [Color32::BLACK, Color32::GRAY, INK][i];
            let tip = pos2(x(*v), r.bottom() + 10.);
            p.vline(
                tip.x,
                r.y_range(),
                (
                    1.,
                    if g.selected_handle == Some(i) {
                        TEAL
                    } else {
                        MUTED.gamma_multiply(0.65)
                    },
                ),
            );
            p.add(Shape::convex_polygon(
                vec![tip, tip + vec2(-6., 12.), tip + vec2(6., 12.)],
                c,
                (1., if i == 0 { INK } else { MUTED }),
            ));
        }
    }
    if let Some(pos) = resp.hover_pos() {
        let bin = remap_clamp(pos.x, r.x_range(), 0.0..=255.).round() as usize;
        if let Some(h) = if g.result { out } else { raw } {
            p.vline(pos.x, r.y_range(), (1., TEAL));
            let text = format!(
                "{bin:03}   R {}   G {}   B {}",
                h[0][bin], h[1][bin], h[2][bin]
            );
            p.text(
                r.left_top() + vec2(6., 5.),
                Align2::LEFT_TOP,
                text,
                FontId::monospace(11.),
                INK,
            );
        }
        resp.on_hover_cursor(if g.result {
            CursorIcon::Crosshair
        } else {
            CursorIcon::ResizeHorizontal
        });
    }
}

fn picker(ui: &mut Ui, p: &mut Option<Picker>, kind: Picker, name: &str) {
    let on = *p == Some(kind);
    if tab(ui, on, name).clicked() {
        *p = (!on).then_some(kind);
    }
}

fn number(ui: &mut Ui, v: &mut f32, range: std::ops::RangeInclusive<f32>, digits: usize) -> bool {
    ui.add(
        DragValue::new(v)
            .range(range)
            .clamp_existing_to_range(false)
            .speed(if digits == 2 { 0.01 } else { 0.25 })
            .max_decimals(digits),
    )
    .changed()
}

impl FffViewerApp {
    fn sample_plane(&self) -> Option<Rgb16Image> {
        let d = self.detail.as_ref()?;
        if let (Some(raw), Some(ic)) = (&d.preview_raw, self.preview_correction()) {
            return Some(native::level_samples(
                image::DynamicImage::ImageRgb16(raw.clone()),
                &ic,
            ));
        }
        let mut img = d.raw_rgb.as_ref().or(d.base_rgb.as_ref())?.clone();
        for n in img.as_mut() {
            *n >>= 2;
        }
        Some(img)
    }

    pub(super) fn compute_histogram(&mut self) {
        self.histogram_needs_update = false;
        self.histogram_raw = None;
        self.histogram_bins = None;
        let Some(img) = self.sample_plane() else {
            return;
        };
        let mut fine = vec![vec![0u32; 16384]; 3];
        let mut h = Box::new([[0u32; 256]; 4]);
        for pixel in img.pixels() {
            for (c, &v) in pixel.0.iter().enumerate() {
                fine[c][v as usize] += 1;
            }
        }
        for c in 0..3 {
            for (bin, n) in fine[c].chunks_exact(64).enumerate() {
                h[c][bin] = n.iter().sum();
                h[3][bin] = h[3][bin].max(h[c][bin]);
            }
        }
        self.histogram_raw = Some(h);
        self.histogram_bins = Some(fine);
    }

    pub(super) fn level_editor(&mut self, ui: &mut Ui, l: Labels, native: bool) {
        let e = &mut self.studio.edit;
        let g = &mut e.graph;
        let a = &mut self.manual_adjust;
        ui.horizontal(|ui| {
            ui.checkbox(&mut a.apply_levels, l.t("直方图", "Histogram"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if tab(ui, g.result, l.t("处理后", "Result")).clicked() {
                    g.result = true;
                    e.picker = None;
                }
                if tab(ui, !g.result, l.t("输入", "Input")).clicked() {
                    g.result = false;
                }
            });
        });
        channels(ui, &mut g.channel, 0, 4);
        let ch = g.channel;
        handles(
            ui,
            a,
            g,
            self.histogram_raw.as_deref(),
            self.histogram_processed.as_deref(),
            HistogramScale::from_str(&self.app_config.histogram_scale),
            native,
        );
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            let mut black = a.levels_black[ch];
            let mut white = a.levels_white[ch];
            ui.label(l.t("黑", "B"));
            if number(ui, &mut black, 0.0..=254.9, 1) {
                level(a, ch, 0, black);
            }
            if ch == 0 {
                let offset = if native { 1. } else { 0. };
                let mut gamma = a.levels_gamma[0] + offset;
                ui.label("γ");
                if number(ui, &mut gamma, 0.01..=10., 2) {
                    level(a, ch, 1, gamma - offset);
                }
            } else {
                let mut gray = a.levels_gamma[ch] * 128.;
                ui.label(l.t("灰", "Gray"));
                if number(ui, &mut gray, 1.0..=255., 0) {
                    level(a, ch, 1, gray);
                }
            }
            ui.label(l.t("白", "W"));
            if number(ui, &mut white, 0.1..=255., 1) {
                level(a, ch, 2, white);
            }
        });
        ui.horizontal(|ui| {
            ui.label(l.t("输出", "Output"));
            for (i, mut v) in [a.output_shadow[ch], a.output_highlight[ch]]
                .into_iter()
                .enumerate()
            {
                if number(ui, &mut v, 0.0..=255., 0) {
                    level(a, ch, 3 + i, v.round());
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button(l.t("重置", "Reset")).clicked() {
                    reset_levels(a, ch);
                }
                if ui.small_button(l.t("自动", "Auto")).clicked() {
                    if let Some(fine) = &self.histogram_bins {
                        for c in 1..=3 {
                            if ch == 0 || c == ch {
                                (a.levels_black[c], a.levels_white[c]) =
                                    Self::auto_percentile_levels(
                                        &fine[c - 1],
                                        self.app_config.auto_levels_black_pct,
                                        self.app_config.auto_levels_white_pct,
                                    );
                            }
                        }
                        sync_master(a);
                        a.apply_levels = true;
                        g.result = false;
                    }
                }
            });
        });
        ui.horizontal(|ui| {
            ui.label(l.t("取样", "Pick"));
            picker(ui, &mut e.picker, Picker::Black, l.t("黑点", "Black"));
            picker(ui, &mut e.picker, Picker::Gray, l.t("中性灰", "Gray"));
            picker(ui, &mut e.picker, Picker::White, l.t("白点", "White"));
        });
        ui.horizontal(|ui| {
            if tab(ui, g.expanded, l.t("分通道", "Channels")).clicked() {
                g.expanded = !g.expanded;
            }
            ui.label(
                RichText::new(l.t("上方调输出 · 下方调输入", "Output above · Input below"))
                    .color(MUTED)
                    .size(12.),
            )
            .on_hover_text(l.t(
                "Alt 拖黑白点看裁切 · Ctrl+Tab 切换手柄",
                "Alt-drag for clipping · Ctrl+Tab cycles handles",
            ));
        });
        if g.expanded {
            let h = if g.result {
                self.histogram_processed.as_deref()
            } else {
                self.histogram_raw.as_deref()
            };
            if let Some(h) = h {
                let scale = HistogramScale::from_str(&self.app_config.histogram_scale);
                for c in 1..=3 {
                    let (r, resp) = ui.allocate_exact_size(
                        vec2(ui.available_width(), 53.),
                        Sense::click_and_drag(),
                    );
                    let r = r.shrink2(vec2(7., 1.));
                    let p = ui.painter_at(r);
                    grid(&p, r);
                    distribution(&p, r, h, c, scale, false);
                    p.text(
                        r.left_top() + vec2(4., 2.),
                        Align2::LEFT_TOP,
                        NAMES[c],
                        FontId::monospace(11.),
                        COLORS[c],
                    );
                    if !g.result {
                        let x = |v: f32| remap_clamp(v, 0.0..=255., r.x_range());
                        for v in [a.levels_black[c], a.levels_white[c]] {
                            p.vline(x(v), r.y_range(), (1.5, COLORS[c]));
                        }
                        if resp.is_pointer_button_down_on() || resp.clicked() {
                            if let Some(pos) = resp.interact_pointer_pos() {
                                let start = ui.input(|i| i.pointer.press_origin()).unwrap_or(pos);
                                let handle = *g.dragging.get_or_insert_with(|| {
                                    if start.x < (x(a.levels_black[c]) + x(a.levels_white[c])) / 2.
                                    {
                                        0
                                    } else {
                                        2
                                    }
                                });
                                g.channel = c;
                                level(a, c, handle, remap_clamp(pos.x, r.x_range(), 0.0..=255.));
                            }
                        }
                    }
                }
            }
        }
        if native {
            ui.collapsing(l.t("端点处理", "Endpoint behavior"), |ui| {
                for (name, mode) in [
                    (l.t("暗部", "Low"), &mut a.black_end),
                    (l.t("亮部", "High"), &mut a.white_end),
                ] {
                    ui.horizontal(|ui| {
                        ui.label(name);
                        for (i, label) in [
                            l.t("固定", "Hold"),
                            l.t("延伸", "Extend"),
                            l.t("裁切", "Clip"),
                        ]
                        .iter()
                        .enumerate()
                        {
                            if tab(ui, *mode == i as i64, label).clicked() {
                                *mode = i as i64;
                                a.apply_levels = true;
                            }
                        }
                    });
                }
            });
        }
        let clip =
            if !g.result && ch == 0 && ui.input(|i| i.modifiers.alt && i.pointer.primary_down()) {
                g.dragging.filter(|i| matches!(i, 0 | 2))
            } else {
                None
            };
        if e.picker.is_some() {
            ui.colored_label(
                TEAL,
                l.t(
                    "单击画面取样 · Esc 取消",
                    "Click image to sample · Esc cancels",
                ),
            );
        }
        if let Some(index) = clip {
            self.studio.edit.clip = self.clipping_preview(ui.ctx(), index);
        }
    }

    pub(super) fn result_graph(&self, ui: &mut Ui, l: Labels) {
        if let Some(h) = &self.histogram_processed {
            ui.horizontal(|ui| {
                ui.strong(l.t("处理后直方图", "Result histogram"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    for ch in (1..=3).rev() {
                        ui.colored_label(COLORS[ch], NAMES[ch]);
                    }
                });
            });
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 96.), Sense::hover());
            let p = ui.painter_at(r);
            grid(&p, r);
            distribution(
                &p,
                r,
                h,
                0,
                HistogramScale::from_str(&self.app_config.histogram_scale),
                false,
            );
            ui.add_space(3.);
        }
    }

    fn clipping_preview(&self, ctx: &Context, index: usize) -> Option<TextureHandle> {
        let plane = self.sample_plane()?;
        let (w, h) = plane.dimensions();
        let a = &self.manual_adjust;
        let mut image = ColorImage::new([w as usize, h as usize], Color32::BLACK);
        for (p, q) in image.pixels.iter_mut().zip(plane.pixels()) {
            let rgb: [u8; 3] = std::array::from_fn(|c| {
                let value = q[c] as f32 * 255. / 16383.;
                let cut = if index == 0 {
                    value <= a.levels_black[c + 1]
                } else {
                    value >= a.levels_white[c + 1]
                };
                if cut == (index == 2) {
                    255
                } else {
                    0
                }
            });
            *p = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
        }
        Some(ctx.load_texture("clipping", image, TextureOptions::NEAREST))
    }

    pub(super) fn curve_editor(&mut self, ui: &mut Ui, l: Labels) {
        let e = &mut self.studio.edit;
        let g = &mut e.graph;
        let enabled = &mut self.manual_adjust.apply_curves;
        ui.horizontal(|ui| {
            ui.checkbox(enabled, l.t("渐变曲线", "Gradations"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if tab(ui, !g.hide_others, l.t("叠加", "Overlay")).clicked() {
                    g.hide_others = !g.hide_others;
                }
                picker(ui, &mut e.picker, Picker::Curve, l.t("取点", "Sample"));
            });
        });
        let prev = self.curve_channel;
        channels(ui, &mut self.curve_channel, 0, 7);
        let ch = self.curve_channel;
        if ch != prev {
            g.selection = None;
            self.curve_dragging = None;
        }
        let size = (ui.available_width() - 14.).clamp(210., 395.);
        let (r0, resp) = ui.allocate_exact_size(Vec2::splat(size + 14.), Sense::click_and_drag());
        let r = r0.shrink(7.);
        let p = ui.painter_at(r0);
        grid(&p, r);
        if let Some(h) = &self.histogram_raw {
            distribution(
                &p,
                r,
                h,
                if ch > 3 { ch - 3 } else { ch },
                HistogramScale::from_str(&self.app_config.histogram_scale),
                true,
            );
        }
        p.extend(Shape::dashed_line(
            &[r.left_bottom(), r.right_top()],
            (1., MUTED),
            4.,
            4.,
        ));
        let pos = |x: f32, y: f32| r.lerp_inside(vec2(x / 255., 1. - (y / 255.).clamp(0., 1.)));
        let at = |q: Pos2| {
            (
                (255. * (q.x - r.left()) / size).round().clamp(0., 255.) as i64,
                (255. * (r.bottom() - q.y) / size).round().clamp(0., 255.) as i64,
            )
        };
        let pts = &mut self.curve_points[ch];
        let previous = pts.clone();
        g.selection = g.selection.filter(|i| *i < pts.len());
        let near = |q: Pos2| {
            pts.iter()
                .enumerate()
                .map(|(i, &(x, y, _))| (i, pos(x as f32, y as f32).distance(q)))
                .filter(|&(_, d)| d <= 10.)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|v| v.0)
        };
        let mut remove = false;
        if let Some(q) = resp.interact_pointer_pos() {
            if resp.secondary_clicked() || resp.double_clicked() {
                g.selection = near(q);
                remove = true;
            } else if resp.clicked()
                || resp.drag_started()
                || (resp.is_pointer_button_down_on() && self.curve_dragging.is_none())
            {
                let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(q);
                let hit = near(origin);
                let (x, y) = at(origin);
                g.selection = hit.or_else(|| insert(pts, x, y));
                self.curve_dragging = g.selection;
            }
            if resp.dragged() || resp.drag_stopped() {
                if let Some(idx) = self.curve_dragging {
                    let (x, y) = at(q);
                    move_node(pts, idx, x, y);
                }
            }
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            self.curve_dragging = None;
        }
        if key_step(ui, Key::Escape) > 0 {
            g.selection = None;
            e.picker = None;
        }
        if let Some(i) = g.selection {
            let dx = key_step(ui, Key::ArrowRight) - key_step(ui, Key::ArrowLeft);
            let dy = key_step(ui, Key::ArrowUp) - key_step(ui, Key::ArrowDown);
            if dx != 0 || dy != 0 {
                let (x, y, _) = pts[i];
                move_node(pts, i, x + dx, y + dy);
            }
        }
        if let Some(q) = resp.hover_pos() {
            let (x, y) = at(q);
            p.vline(q.x, r.y_range(), (1., LINE));
            p.hline(r.x_range(), q.y, (1., LINE));
            p.text(
                r.left_top() + vec2(7., 5.),
                Align2::LEFT_TOP,
                format!("X {x:03}   Y {y:03}"),
                FontId::monospace(12.),
                MUTED,
            );
        }
        resp.on_hover_cursor(CursorIcon::Crosshair);
        ui.horizontal_wrapped(|ui| {
            if let Some(i) = g.selection {
                let (mut x, mut y, _) = pts[i];
                ui.label("X");
                let dx = ui.add(DragValue::new(&mut x).range(0..=255)).changed();
                ui.label("Y");
                let dy = ui.add(DragValue::new(&mut y).range(0..=255)).changed();
                if dx || dy {
                    move_node(pts, i, x, y);
                }
                let key = !ui.ctx().wants_keyboard_input()
                    && ui.input(|input| {
                        input.key_pressed(Key::Delete) || input.key_pressed(Key::Backspace)
                    });
                remove |= ui
                    .add_enabled(
                        i > 0 && i + 1 < pts.len(),
                        Button::new(l.t("删除", "Delete")),
                    )
                    .clicked()
                    || key;
            } else {
                ui.colored_label(
                    MUTED,
                    l.t("单击添加 · 拖动调整", "Click to add · Drag to move"),
                );
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button(l.t("线性", "Linear")).clicked() {
                    *pts = vec![(0, 0, 1), (255, 255, 1)];
                    g.selection = None;
                }
            });
        });
        if remove {
            if let Some(i) = g.selection.filter(|&i| i > 0 && i + 1 < pts.len()) {
                pts.remove(i);
                g.selection = None;
            }
        }
        if previous != *pts {
            *enabled = true;
        }
        let paint_curve = |i: usize, active: bool| {
            let lut = PointCurve::from_xml_points(&self.curve_points[i]).lut;
            let line = (0..256)
                .map(|x| pos(x as f32, lut[x * 64] as f32 / 64.))
                .collect();
            let col = COLORS[i];
            let brush = if active {
                Stroke::new(2_f32, col)
            } else {
                Stroke::new(1.2_f32, col.gamma_multiply(0.76))
            };
            if active {
                p.add(Shape::line(line, brush));
            } else {
                p.extend(Shape::dashed_line(&line, brush, 5., 3.));
            }
        };
        if !g.hide_others {
            for i in 0..7 {
                if i != ch && !identity(&self.curve_points[i]) {
                    paint_curve(i, false);
                }
            }
        }
        paint_curve(ch, true);
        for (i, &(x, y, _)) in self.curve_points[ch].iter().enumerate() {
            let center = pos(x as f32, y as f32);
            let sel = g.selection == Some(i);
            p.circle(
                center,
                if sel { 5. } else { 3.8 },
                if sel { TEAL } else { WELL },
                (1.6, COLORS[ch]),
            );
        }
        if ui
            .small_button(l.t(
                "重置全部曲线和明暗滑块",
                "Reset all curves and tone sliders",
            ))
            .clicked()
        {
            self.curve_points = Self::default_curve_points();
            g.selection = None;
            let a = &mut self.manual_adjust;
            a.contrast = 0.;
            a.brightness = 0.;
            a.lightness = 0.;
        }
        ui.colored_label(
            if e.picker.is_some() { TEAL } else { MUTED },
            if e.picker.is_some() {
                l.t(
                    "单击画面取点 · Esc 取消",
                    "Click image to sample · Esc cancels",
                )
            } else {
                l.t(
                    "端点可移动 · 右键删除内点 · 最多 10 点",
                    "Move endpoints · Right-click removes · 10 points",
                )
            },
        );
    }

    pub(super) fn pick_sample(&mut self, resp: &Response, r: Rect, ctx: &Context) {
        let Some(kind) = self.studio.edit.picker else {
            return;
        };
        if ctx.input(|i| i.key_pressed(Key::Escape) || i.pointer.secondary_clicked()) {
            self.studio.edit.picker = None;
            return;
        }
        if resp.hovered() {
            ctx.set_cursor_icon(CursorIcon::Crosshair);
        }
        let Some(pos) = resp
            .interact_pointer_pos()
            .filter(|&p| resp.clicked() && r.contains(p))
        else {
            return;
        };
        let Some(plane) = self.sample_plane() else {
            return;
        };
        if plane.width() == 0 || plane.height() == 0 {
            return;
        }
        let uv = (pos - r.min) / r.size();
        let sample = plane
            .get_pixel(
                ((uv.x * plane.width() as f32) as u32).min(plane.width() - 1),
                ((uv.y * plane.height() as f32) as u32).min(plane.height() - 1),
            )
            .0;
        let previous = self.snapshot();
        let ch = self.studio.edit.graph.channel;
        if kind == Picker::Curve {
            let c = self.curve_channel;
            let value = if let Some(ic) = self.preview_correction() {
                fff_viewer::color::flex::pipeline::gradation_input(&ic, sample, c)
            } else if c == 0 {
                native::mono(&sample)
            } else {
                sample[(c - 1) % 3]
            };
            let x = ((value + 32) / 64).min(255);
            let pts = &mut self.curve_points[c];
            let y = PointCurve::from_xml_points(pts).lut[x as usize * 64];
            self.studio.edit.graph.selection =
                insert(pts, x as i64, ((y + 32) / 64).min(255) as i64);
            self.manual_adjust.apply_curves = true;
        } else {
            let a = &mut self.manual_adjust;
            for c in 1..=3 {
                if ch != 0 && c != ch {
                    continue;
                }
                let v = sample[c - 1] as f32 * 255. / 16383.;
                match kind {
                    Picker::Black => level(a, c, 0, v),
                    Picker::White => level(a, c, 2, v),
                    Picker::Gray => {
                        let gray = remap_clamp(
                            v,
                            a.levels_black[c]..=a.levels_white[c].max(a.levels_black[c] + 0.1),
                            1.0..=255.,
                        );
                        level(a, c, 1, gray);
                    }
                    Picker::Curve => unreachable!(),
                }
            }
        }
        self.studio.edit.picker = None;
        self.edited(previous, ctx);
    }
}

fn identity(pts: &[Point]) -> bool {
    matches!(pts, [(0, 0, _), (255, 255, _)])
}
fn insert(pts: &mut Vec<Point>, x: i64, y: i64) -> Option<usize> {
    match pts.binary_search_by_key(&x, |p| p.0) {
        Ok(i) => Some(i),
        Err(i) if pts.len() < 10 && i > 0 && i < pts.len() => {
            pts.insert(i, (x, y, 1));
            Some(i)
        }
        _ => None,
    }
}
fn move_node(pts: &mut [Point], i: usize, x: i64, y: i64) {
    if i >= pts.len() {
        return;
    }
    let lo = if i == 0 { 0 } else { pts[i - 1].0 + 1 };
    let hi = pts.get(i + 1).map_or(255, |p| p.0 - 1);
    if lo <= hi {
        pts[i].0 = x.clamp(lo, hi);
    }
    pts[i].1 = y.clamp(0, 255);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn plot(
        bins: &Bins,
        width: f32,
        dpi: f32,
        channel: usize,
        scale: HistogramScale,
        under: bool,
    ) -> Vec<Shape> {
        let ctx = Context::default();
        let mut input = RawInput::default();
        input
            .viewports
            .get_mut(&ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(dpi);
        let frame = ctx.run(input, |ctx| {
            let p = ctx.layer_painter(LayerId::background());
            let r = Rect::from_min_size(pos2(10.25, 8.0), vec2(width, 96.));
            distribution(&p, r, bins, channel, scale, under);
        });
        assert_eq!(frame.pixels_per_point, dpi);
        frame.shapes.into_iter().map(|s| s.shape).collect()
    }

    #[test]
    fn flat_histograms_cover_every_pixel_once_per_channel() {
        // Include the reported ~476 px plot and a view narrower than 256 bins.
        for (width, dpi) in [
            (210., 1.),
            (317., 1.25),
            (317., 1.5),
            (395., 1.75),
            (282., 2.),
        ] {
            let x0 = (10.25_f32 * dpi).round();
            let x1 = ((10.25_f32 + width) * dpi).round();
            for under in [false, true] {
                let shapes = plot(&[[5; 256]; 4], width, dpi, 0, HistogramScale::Sqrt, under);
                let mut channels = 0;
                for shape in &shapes {
                    let Shape::Mesh(mesh) = shape else { continue };
                    channels += 1;
                    let mut next = x0;
                    for quad in mesh.vertices.chunks_exact(4) {
                        let left = quad[0].pos.x * dpi;
                        let right = quad[1].pos.x * dpi;
                        assert!((left - next).abs() < 0.001, "gap or overlap at {left}");
                        assert!((right - right.round()).abs() < 0.001 && right > left);
                        next = right;
                    }
                    assert!((next - x1).abs() < 0.001);
                }
                assert_eq!(channels, 3);
                assert_eq!(shapes.len(), if under { 3 } else { 6 });
            }
        }
    }

    #[test]
    fn isolated_peaks_survive_even_when_bins_share_a_pixel() {
        let mut bins = [[0; 256]; 4];
        for i in [0, 16, 81, 142, 255] {
            bins[1][i] = 100;
        }
        for &scale in HistogramScale::ALL {
            for width in [210., 475.5] {
                let shapes = plot(&bins, width, 1., 2, scale, true);
                let [Shape::Mesh(mesh)] = &shapes[..] else {
                    panic!("expected only the selected channel");
                };
                assert_eq!(mesh.vertices.len(), 5 * 4);
                for quad in mesh.vertices.chunks_exact(4) {
                    assert_eq!(quad[0].pos.y, 8.);
                    assert_eq!(quad[2].pos.y, 104.);
                }
                assert!(plot(&bins, width, 1., 1, scale, true).is_empty());
            }
        }
    }

    #[test]
    fn tab_wraps_points_and_all_five_handles() {
        let mut g = Graph::default();
        for i in 0..6 {
            assert!(g.cycle(0, 3));
            assert_eq!(g.selected_handle, Some(i % 5));
            assert!(g.cycle(1, 3));
            assert_eq!(g.selection, Some(i % 3));
        }
        assert!(!g.cycle(1, 0));
        assert!(!g.cycle(2, 3));
    }

    #[test]
    fn input_handles_link_rgb_but_keep_channel_edits_local() {
        let mut a = ManualAdjust::default();
        level(&mut a, 0, 0, 25.);
        assert_eq!(a.levels_black, [25.; 4]);
        level(&mut a, 1, 0, 14.);
        assert_eq!(a.levels_black, [14., 14., 25., 25.]);
        level(&mut a, 0, 2, 20.);
        assert!(a
            .levels_black
            .iter()
            .zip(a.levels_white)
            .all(|(b, w)| *b < w));
        level(&mut a, 0, 3, 31.);
        level(&mut a, 2, 4, 140.);
        assert_eq!(a.output_shadow, [31.; 4]);
        assert_eq!(a.output_highlight, [255., 255., 140., 255.]);
    }
    #[test]
    fn inset_endpoints_do_not_reorder_or_lose_markers() {
        let mut pts = vec![(0, 0, 2), (255, 255, 3)];
        assert_eq!(insert(&mut pts, 128, 180), Some(1));
        assert_eq!(insert(&mut pts, 128, 12), Some(1));
        move_node(&mut pts, 0, 18, 24);
        move_node(&mut pts, 2, 227, 230);
        move_node(&mut pts, 1, 270, 280);
        assert_eq!(pts, [(18, 24, 2), (226, 255, 1), (227, 230, 3)]);
        assert_eq!(insert(&mut pts, 2, 18), None);
        for i in 20..100 {
            insert(&mut pts, i, 10);
        }
        assert_eq!(pts.len(), 10);
        assert!(pts.windows(2).all(|p| p[0].0 < p[1].0));
    }
    #[test]
    fn auto_handles_empty_and_saturated_images() {
        let mut h = vec![0; 16384];
        assert_eq!(
            FffViewerApp::auto_percentile_levels(&h, 0.05, 0.1),
            (0., 255.)
        );
        h[16383] = 500;
        let (b, w) = FffViewerApp::auto_percentile_levels(&h, 0.05, 0.1);
        assert!(b < w && w <= 255.);
    }
    #[test]
    fn gray_points_do_not_rewrite_other_channels() {
        let mut a = ManualAdjust::default();
        level(&mut a, 2, 1, 88.);
        assert_eq!(a.levels_gamma, [1., 1., 88. / 128., 1.]);
        level(&mut a, 0, 1, 0.3);
        assert_eq!(a.levels_gamma, [0.3, 1., 88. / 128., 1.]);
        reset_levels(&mut a, 0);
        assert_eq!(a.levels_gamma, [1.; 4]);
    }
}
