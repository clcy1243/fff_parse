//! Non-destructive adjustments. One history entry per gesture, never per frame.
use super::{graphs::*, studio::*, types::*};
use eframe::egui::*;
use fff_viewer::color::ManualAdjust;

#[derive(Clone, PartialEq)]
pub(super) struct State {
    adjust: ManualAdjust,
    curves: Vec<Vec<(i64, i64, i64)>>,
}

#[derive(Default)]
pub(super) struct Editor {
    undo: Vec<State>,
    redo: Vec<State>,
    pending: Option<State>,
    last_preview: f64,
    dirty: bool,
    pub(super) page: usize,
    mix: usize,
    pub graph: Graph,
    pub picker: Option<Picker>,
    pub before: Option<TextureHandle>,
    pub clip: Option<TextureHandle>,
}
impl Editor {
    pub fn clear(&mut self) {
        *self = Editor {
            page: self.page,
            mix: self.mix,
            ..Default::default()
        };
    }
    fn commit(&mut self) {
        if let Some(old) = self.pending.take() {
            if self.undo.len() >= 100 {
                self.undo.remove(0);
            }
            self.undo.push(old);
            self.redo.clear();
        }
    }
}

fn group(ui: &mut Ui, title: &str) {
    ui.add_space(4.);
    ui.separator();
    ui.label(RichText::new(title).strong().color(INK).size(15.));
}

// Numeric entry and drag track use the same bounds and precision. Never
// clamp values on an idle frame (embedded settings can exceed UI limits).
fn slider(ui: &mut Ui, title: &str, value: &mut f32, min: f32, max: f32, neutral: f32) -> bool {
    let old = *value;
    let step = if max - min <= 10. { 0.01f32 } else { 1. };
    ui.horizontal(|ui| {
        ui.add_sized(
            [90., 24.],
            Label::new(RichText::new(title).color(MUTED))
                .halign(Align::LEFT)
                .truncate(),
        )
        .on_hover_text(title);
        let (r, resp) = ui.allocate_exact_size(
            vec2((ui.available_width() - 64.).max(55.), 24.),
            Sense::click_and_drag(),
        );
        let r = r.shrink2(vec2(5., 0.));
        if resp.double_clicked() {
            *value = neutral;
        } else if resp.is_pointer_button_down_on() || resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                *value = ((remap_clamp(pos.x, r.x_range(), min..=max) / step).round() * step)
                    .clamp(min, max);
            }
        }
        let p = ui.painter();
        let pos = |v: f32| pos2(remap_clamp(v, min..=max, r.x_range()), r.center().y);
        let end = pos(*value);
        p.line_segment([r.left_center(), r.right_center()], (3., LINE));
        p.line_segment([pos(neutral), end], (3., TEAL));
        p.circle_filled(
            end,
            if resp.hovered() || resp.dragged() {
                5.8
            } else {
                4.5
            },
            if *value == neutral { INK } else { TEAL },
        );
        resp.on_hover_cursor(CursorIcon::ResizeHorizontal);
        ui.add_sized(
            [53., 23.],
            DragValue::new(value)
                .range(min..=max)
                .clamp_existing_to_range(false)
                .speed(step)
                .fixed_decimals(if step < 1. { 2 } else { 0 }),
        );
    });
    *value != old
}

fn integer(ui: &mut Ui, name: &str, v: &mut i64, lo: i64, hi: i64, zero: i64) -> bool {
    let mut n = *v as f32;
    if slider(ui, name, &mut n, lo as f32, hi as f32, zero as f32) {
        *v = n.round() as i64;
        true
    } else {
        false
    }
}

fn gradations(ui: &mut Ui, a: &mut ManualAdjust, l: Labels) {
    ui.horizontal(|ui| {
        let mut active = a.apply_contrast || a.apply_brightness || a.apply_shadow_depth;
        if ui.checkbox(&mut active, l.t("明暗", "Tone")).changed() {
            a.apply_contrast = active;
            a.apply_brightness = active;
            a.apply_shadow_depth = active;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.small_button(l.t("重置明暗", "Reset tone")).clicked() {
                a.contrast = 0.;
                a.brightness = 0.;
                a.lightness = 0.;
            }
        });
    });
    if slider(
        ui,
        l.t("对比度", "Contrast"),
        &mut a.contrast,
        -100.,
        100.,
        0.,
    ) {
        a.apply_contrast = true;
    }
    if slider(
        ui,
        l.t("亮度", "Brightness"),
        &mut a.brightness,
        -100.,
        100.,
        0.,
    ) {
        a.apply_brightness = true;
    }
    if slider(
        ui,
        l.t("阴影深度", "Shadow depth"),
        &mut a.lightness,
        -100.,
        100.,
        0.,
    ) {
        a.apply_shadow_depth = true;
    }
}

impl FffViewerApp {
    pub(super) fn snapshot(&self) -> State {
        State {
            adjust: self.manual_adjust.clone(),
            curves: self.curve_points.clone(),
        }
    }
    fn baseline(&self) -> State {
        State {
            adjust: self.baseline_adjust.clone(),
            curves: self.baseline_curve_points.clone(),
        }
    }
    fn restore(&mut self, s: State) {
        self.manual_adjust = s.adjust;
        self.curve_points = s.curves;
        self.curve_dragging = None;
        self.studio.edit.graph.selection = None;
        self.studio.edit.picker = None;
    }

    pub(super) fn flush_edits(&mut self) {
        if self.studio.edit.pending.is_some() {
            self.studio.edit.commit();
            self.save_sidecar();
        }
    }

    pub(super) fn edited(&mut self, previous: State, ctx: &Context) {
        if self.manual_adjust == previous.adjust && self.curve_points == previous.curves {
            return;
        }
        let a = &self.manual_adjust;
        let b = &previous.adjust;
        self.histogram_needs_update |= a.film_type != b.film_type
            || a.enhanced_shadow != b.enhanced_shadow
            || a.apply_dust != b.apply_dust
            || a.dust_level != b.dust_level;
        let ed = &mut self.studio.edit;
        ed.pending.get_or_insert(previous);
        ed.dirty = true;
        ed.before = None;
        ctx.request_repaint();
    }

    pub(super) fn finish_gesture(&mut self, ctx: &Context) {
        let (down, now) = ctx.input(|i| (i.pointer.primary_down(), i.time));
        if !down {
            self.flush_edits();
        }
        let ed = &mut self.studio.edit;
        if ed.dirty && (!down || now - ed.last_preview > 0.12) {
            ed.last_preview = now;
            ed.dirty = false;
            self.rebuild_texture_from_base(ctx);
            ctx.request_repaint();
        }
    }

    fn undo_redo(&mut self, undo: bool, ctx: &Context) {
        self.flush_edits();
        let current = self.snapshot();
        let ed = &mut self.studio.edit;
        let (src, dst) = if undo {
            (&mut ed.undo, &mut ed.redo)
        } else {
            (&mut ed.redo, &mut ed.undo)
        };
        if let Some(prev) = src.pop() {
            dst.push(current);
            self.restore(prev);
            self.histogram_needs_update = true;
            self.rebuild_texture_from_base(ctx);
            self.save_sidecar();
        }
    }

    // Only swap the texture used by the loupe. The export pipeline, metadata
    // and sidecar always see the active edits, including while comparing.
    pub(super) fn compare_button(&mut self, ui: &mut Ui, ctx: &Context) {
        let l = Labels(self.language);
        let holding = ui
            .button(l.t("按住看原图", "Hold before"))
            .is_pointer_button_down_on();
        if !holding {
            self.studio.edit.before = None;
            return;
        }
        if self.studio.edit.before.is_some() || self.detail.is_none() {
            return;
        }
        let current = self.snapshot();
        let texture = self.detail.as_mut().unwrap().texture.take();
        let hist = self.histogram_processed.take();
        let status = self.color_status.clone();
        let baseline = self.baseline();
        self.manual_adjust = baseline.adjust;
        self.curve_points = baseline.curves;
        self.rebuild_texture_from_base(ctx);
        self.manual_adjust = current.adjust;
        self.curve_points = current.curves;
        self.histogram_processed = hist;
        self.color_status = status;
        let d = self.detail.as_mut().unwrap();
        self.studio.edit.before = d.texture.take();
        d.texture = texture;
    }

    pub(super) fn edit_actions(&mut self, ui: &mut Ui, ctx: &Context) {
        let l = Labels(self.language);
        if self.detail.is_none() {
            ui.colored_label(MUTED, self.s().select_image);
            return;
        }
        let undo = take_key(ctx, Key::Z, |m| m.command && !m.shift) > 0;
        let redo = take_key(ctx, Key::Y, |m| m.command) > 0
            || take_key(ctx, Key::Z, |m| m.command && m.shift) > 0;
        let mut reset = false;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !self.studio.edit.undo.is_empty(),
                    Button::new(l.t("撤销", "Undo")),
                )
                .on_hover_text("Ctrl+Z")
                .clicked()
                || undo
            {
                self.undo_redo(true, ctx);
            }
            if ui
                .add_enabled(
                    !self.studio.edit.redo.is_empty(),
                    Button::new(l.t("重做", "Redo")),
                )
                .on_hover_text("Ctrl+Y")
                .clicked()
                || redo
            {
                self.undo_redo(false, ctx);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let changed = self.manual_adjust != self.baseline_adjust
                    || self.curve_points != self.baseline_curve_points;
                reset = ui
                    .add_enabled(changed, Button::new(l.t("恢复初始", "Reset edits")))
                    .clicked();
                if changed {
                    ui.colored_label(TEAL, "●");
                }
            });
        });
        let previous = self.snapshot();
        if reset {
            self.restore(self.baseline());
        }
        self.edited(previous, ctx);
    }

    pub(super) fn develop(&mut self, ui: &mut Ui, ctx: &Context) {
        let l = Labels(self.language);
        if self.detail.is_none() {
            return;
        }
        let previous = self.snapshot();
        ui.horizontal(|ui| {
            let page = &mut self.studio.edit.page;
            for (i, title) in [
                l.t("色阶", "Levels"),
                l.t("曲线", "Curves"),
                l.t("色彩", "Color"),
                l.t("细节", "Detail"),
            ]
            .iter()
            .enumerate()
            {
                if tab(ui, *page == i, title).clicked() {
                    *page = i;
                    self.studio.edit.picker = None;
                    self.curve_dragging = None;
                }
            }
        });
        let page = self.studio.edit.page;
        let native = self.use_embedded_correction || self.selected_preset.is_some();
        ui.add_space(3.);
        ScrollArea::vertical()
            .id_salt(("develop", page))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width((ui.available_width() - 5.).max(296.));
                if page >= 2 {
                    self.result_graph(ui, l);
                }
                match page {
                    0 => {
                        self.level_editor(ui, l, native);
                        ui.separator();
                        gradations(ui, &mut self.manual_adjust, l);
                        let a = &mut self.manual_adjust;
                        group(ui, l.t("曝光与明暗范围", "Tonal range & exposure"));
                        if slider(ui, l.t("曝光 EV", "Exposure"), &mut a.exposure, -5., 5., 0.) {
                            a.apply_exposure = true;
                        }
                        if slider(ui, l.t("中间调", "Midtones"), &mut a.midtone, 0.1, 4., 1.) {
                            a.apply_midtone = true;
                        }
                        if slider(
                            ui,
                            l.t("高光", "Highlights"),
                            &mut a.highlights,
                            -100.,
                            100.,
                            0.,
                        ) {
                            a.apply_highlights = true;
                        }
                        if slider(ui, l.t("阴影", "Shadows"), &mut a.shadows, -100., 100., 0.) {
                            a.apply_shadows = true;
                        }
                    }
                    1 => {
                        gradations(ui, &mut self.manual_adjust, l);
                        ui.separator();
                        self.curve_editor(ui, l);
                    }
                    2 => self.color_controls(ui, l, native),
                    _ => self.detail_controls(ui, l, native),
                }
                ui.add_space(12.);
            });
        self.edited(previous, ctx);
    }

    pub(super) fn output_controls(&mut self, ui: &mut Ui, ctx: &Context, l: Labels) {
        let original = self.snapshot();
        let a = &mut self.manual_adjust;
        let modes = [
            "RGB · 8 bit",
            "RGB · 16 bit",
            l.t("灰度 · 8 bit", "Gray · 8 bit"),
            l.t("二值 · 1 bit", "Line art · 1 bit"),
            "CMYK · 8 bit",
            l.t("灰度 · 16 bit", "Gray · 16 bit"),
        ];
        let current = if a.flex_mode < 0 {
            l.t("跟随底片和预设", "Follow film / preset")
        } else {
            modes.get(a.flex_mode as usize).copied().unwrap_or("—")
        };
        ComboBox::from_id_salt("output-mode")
            .selected_text(current)
            .width(ui.available_width() - 16.)
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut a.flex_mode,
                    -1,
                    l.t("跟随底片和预设", "Follow film / preset"),
                );
                for (idx, label) in modes.iter().enumerate() {
                    ui.selectable_value(&mut a.flex_mode, idx as i64, *label);
                }
            });
        if let Some(corr) = self.effective_correction() {
            let a = &mut self.manual_adjust;
            if corr.mode == 3 {
                integer(
                    ui,
                    l.t("阈值", "Threshold"),
                    &mut a.flex_threshold,
                    0,
                    255,
                    128,
                );
            } else {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut a.flex_convert, l.t("转换色彩空间", "Convert"));
                    ui.checkbox(&mut a.flex_embed, l.t("嵌入 ICC", "Embed ICC"));
                });
            }
            let mode = modes.get(corr.mode as usize).copied().unwrap_or("—");
            ui.colored_label(MUTED, format!("TIFF   /   {mode}"));
        }
        self.edited(original, ctx);
    }

    fn color_controls(&mut self, ui: &mut Ui, l: Labels, native: bool) {
        let a = &mut self.manual_adjust;
        ui.horizontal(|ui| {
            ui.strong(l.t("胶片", "Film"));
            if native {
                for (i, title) in [l.t("正片", "Positive"), "C-41", l.t("黑白负片", "B&W neg")]
                    .iter()
                    .enumerate()
                {
                    if tab(ui, a.film_type == i as i64, title).clicked() {
                        a.film_type = i as i64;
                    }
                }
            } else {
                ui.checkbox(
                    &mut a.apply_film_curve,
                    l.t("胶片响应曲线", "Film response"),
                );
            }
        });
        if native && a.film_type != 0 {
            ui.checkbox(&mut a.enhanced_shadow, l.t("增强阴影", "Enhanced shadows"));
        }
        ui.separator();
        ui.horizontal(|ui| {
            let mut active = a.apply_saturation || a.apply_color_temp || a.apply_color_balance;
            if ui
                .checkbox(&mut active, l.t("色彩平衡", "Color balance"))
                .changed()
            {
                a.apply_saturation = active;
                a.apply_color_temp = active;
                a.apply_color_balance = active;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button(l.t("重置平衡", "Reset balance")).clicked() {
                    a.saturation = 0.;
                    a.color_temperature = 0.;
                    a.tint = 0.;
                    a.r_shift = 0.;
                    a.g_shift = 0.;
                    a.b_shift = 0.;
                }
            });
        });
        if slider(
            ui,
            l.t("饱和度", "Saturation"),
            &mut a.saturation,
            -100.,
            100.,
            0.,
        ) {
            a.apply_saturation = true;
        }
        if slider(
            ui,
            l.t("色温", "Temperature"),
            &mut a.color_temperature,
            -100.,
            100.,
            0.,
        ) {
            a.apply_color_temp = true;
        }
        if slider(ui, l.t("色调", "Tint"), &mut a.tint, -100., 100., 0.) {
            a.apply_color_temp = true;
        }
        for (title, v) in [
            (l.t("红", "Red"), &mut a.r_shift),
            (l.t("绿", "Green"), &mut a.g_shift),
            (l.t("蓝", "Blue"), &mut a.b_shift),
        ] {
            if slider(ui, title, v, -100., 100., 0.) {
                a.apply_color_balance = true;
            }
        }
        if native {
            ui.separator();
            let row = &mut self.studio.edit.mix;
            ui.horizontal(|ui| {
                ui.checkbox(
                    &mut a.apply_color_corr,
                    l.t("六色色彩校正", "Selective color"),
                );
                if ui.small_button(l.t("重置本色", "Reset row")).clicked() {
                    a.color_corr[6 * *row..6 * *row + 6].fill(0);
                }
            });
            ui.colored_label(
                MUTED,
                l.t(
                    "选择原色，再调整它对各通道的贡献",
                    "Pick a source hue to edit its channel mix",
                ),
            );
            channels(ui, row, 1, 7);
            for (col, title) in [
                "R  /  GB", "G  /  RB", "B  /  RG", "C  /  R", "M  /  G", "Y  /  B",
            ]
            .iter()
            .enumerate()
            {
                if integer(ui, title, &mut a.color_corr[6 * *row + col], -100, 100, 0) {
                    a.apply_color_corr = true;
                }
            }
        }
    }

    fn detail_controls(&mut self, ui: &mut Ui, l: Labels, native: bool) {
        let a = &mut self.manual_adjust;
        ui.checkbox(&mut a.apply_usm, l.t("USM 锐化", "Unsharp mask"));
        for (title, v, min, max, zero) in [
            (l.t("数量", "Amount"), &mut a.usm_amount, -99, 1000, 0),
            (
                l.t("半径 × 0.1", "Radius × 0.1"),
                &mut a.usm_radius,
                1,
                100,
                1,
            ),
            (
                l.t("暗部限制", "Dark limit"),
                &mut a.usm_dark_limit,
                0,
                255,
                0,
            ),
            (
                l.t("噪点阈值", "Noise limit"),
                &mut a.usm_noise_limit,
                0,
                255,
                0,
            ),
        ] {
            if integer(ui, title, v, min, max, zero) {
                a.apply_usm = true;
            }
        }
        if native {
            ui.separator();
            ui.checkbox(&mut a.apply_dust, l.t("除尘", "Dust removal"));
            if integer(ui, l.t("强度", "Strength"), &mut a.dust_level, 0, 100, 0) {
                a.apply_dust = true;
            }
        }
        ui.separator();
        ui.colored_label(
            MUTED,
            l.t(
                "使用 1:1 检查细节。双击滑轨恢复中性值。",
                "Check detail at 1:1. Double-click a track to reset.",
            ),
        );
    }
}
