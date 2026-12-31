//! Layout and visual language of the desktop workspace.
use super::types::*;
use eframe::egui::*;
use fff_viewer::i18n::Language;

pub(super) const PAPER: Color32 = Color32::from_rgb(33, 36, 40);
pub(super) const WELL: Color32 = Color32::from_rgb(19, 21, 24);
pub(super) const LINE: Color32 = Color32::from_rgb(61, 66, 73);
pub(super) const MUTED: Color32 = Color32::from_rgb(168, 177, 187);
pub(super) const INK: Color32 = Color32::from_rgb(229, 234, 239);
pub(super) const TEAL: Color32 = Color32::from_rgb(118, 220, 196);
pub(super) const ACTIVE: Color32 = Color32::from_rgb(37, 68, 65);

#[derive(Default)]
pub(super) struct Studio {
    pub edit: super::develop::Editor,
    browser: bool,
    hide_strip: bool,
    grid_panel: bool,
    pub scroll_to_selection: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Labels(pub Language);
impl Labels {
    pub fn t(self, zh: &'static str, en: &'static str) -> &'static str {
        if self.0 == Language::Chinese {
            zh
        } else {
            en
        }
    }
}

pub(super) fn theme(ctx: &Context) {
    let mut v = Visuals::dark();
    v.panel_fill = PAPER;
    v.window_fill = PAPER;
    v.extreme_bg_color = WELL;
    v.faint_bg_color = Color32::from_gray(42);
    v.window_stroke = Stroke::new(1_f32, LINE);
    v.selection.bg_fill = ACTIVE;
    v.selection.stroke = Stroke::new(1.5_f32, TEAL);
    v.hyperlink_color = TEAL;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1_f32, LINE);
    v.widgets.noninteractive.fg_stroke.color = INK;
    for (w, bg, fg) in [
        (&mut v.widgets.inactive, Color32::from_rgb(47, 51, 57), INK),
        (
            &mut v.widgets.hovered,
            Color32::from_rgb(62, 69, 75),
            Color32::WHITE,
        ),
        (&mut v.widgets.active, ACTIVE, TEAL),
        (&mut v.widgets.open, ACTIVE, TEAL),
    ] {
        w.bg_fill = bg;
        w.weak_bg_fill = bg;
        w.bg_stroke = Stroke::NONE;
        w.fg_stroke.color = fg;
        w.corner_radius = CornerRadius::same(5);
        w.expansion = 0.;
    }
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = vec2(6., 6.);
        s.spacing.button_padding = vec2(9., 5.);
        s.spacing.interact_size.y = 25.;
        s.spacing.scroll.bar_width = 6.;
        s.spacing.combo_width = 92.;
        s.text_styles
            .insert(TextStyle::Body, FontId::proportional(14.));
        s.text_styles
            .insert(TextStyle::Button, FontId::proportional(14.));
    });
}

// Windows may deliver key-up before the frame is rendered. Use the modifiers
// attached to the key event, not the keyboard state at the end of the frame.
pub(super) fn take_key(ctx: &Context, key: Key, accept: impl Fn(Modifiers) -> bool) -> i64 {
    if ctx.wants_keyboard_input() {
        return 0;
    }
    ctx.input_mut(|i| {
        let mut amount = 0;
        i.events.retain(|e| {
            if let Event::Key {
                key: k,
                pressed: true,
                modifiers,
                ..
            } = e
            {
                if *k == key && accept(*modifiers) {
                    amount += if modifiers.ctrl { 10 } else { 1 };
                    return false;
                }
            }
            true
        });
        amount
    })
}

pub(super) fn tab(ui: &mut Ui, on: bool, text: &str) -> Response {
    let mut b = Button::new(RichText::new(text).color(if on { TEAL } else { MUTED }));
    if on {
        b = b.fill(ACTIVE);
    } else {
        b = b.fill(Color32::TRANSPARENT);
    }
    ui.add(b).on_hover_cursor(CursorIcon::PointingHand)
}

fn primary(ui: &mut Ui, label: &str) -> Response {
    ui.add(
        Button::new(RichText::new(label).strong().color(WELL))
            .fill(TEAL)
            .min_size(vec2(78., 30.)),
    )
}

fn brand(ui: &mut Ui, size: f32) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let p = ui.painter();
    let c = r.center();
    for k in 0..6 {
        let a = k as f32 * std::f32::consts::TAU / 6.;
        let pt = |angle: f32, r: f32| c + Vec2::angled(a + angle) * size * r;
        p.add(Shape::convex_polygon(
            vec![pt(0., 0.49), pt(0.95, 0.49), pt(1.89, 0.18), pt(1.12, 0.18)],
            if k == 0 { INK } else { TEAL },
            Stroke::NONE,
        ));
    }
}

impl FffViewerApp {
    // Handle Tab before egui assigns focus to a toolbar button. Leave
    // native focus navigation alone while typing or editing a number.
    pub(super) fn tab_shortcuts(&mut self, ctx: &Context, input: &mut RawInput) {
        if ctx.wants_keyboard_input() {
            return;
        }
        input.events.retain(|event| {
            let Event::Key {
                key: Key::Tab,
                pressed: true,
                modifiers,
                ..
            } = event
            else {
                return true;
            };
            let grid = self.view_mode == ViewMode::Grid;
            if modifiers.ctrl {
                if self.show_info_panel
                    && (!grid || self.studio.grid_panel)
                    && self.info_panel == InfoPanel::ColorAdjust
                    && self.detail.is_some()
                {
                    let count = self.curve_points[self.curve_channel].len();
                    let editor = &mut self.studio.edit;
                    return !editor.graph.cycle(editor.page, count);
                }
                return true;
            }
            if modifiers.shift || modifiers.alt {
                return true;
            }
            if grid {
                self.studio.grid_panel = !self.studio.grid_panel;
                self.show_info_panel = true;
            } else {
                self.show_info_panel = !self.show_info_panel;
            }
            false
        });
    }

    pub(super) fn render_studio(&mut self, ctx: &Context) {
        let l = Labels(self.language);
        let s = self.s();
        self.studio.edit.clip = None;
        let narrow = ctx.screen_rect().width() < 1050.;
        let mut editing = self.view_mode == ViewMode::Loupe;
        let open = take_key(ctx, Key::O, |m| m.command) > 0;
        TopBottomPanel::top("studio_head")
            .exact_height(52.)
            .frame(
                Frame::new()
                    .fill(PAPER)
                    .inner_margin(Margin::symmetric(15, 0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    brand(ui, 29.);
                    if !narrow {
                        ui.label(RichText::new("FFF Studio").size(18.).strong());
                        ui.add_space(13.);
                    }
                    if ui
                        .button(l.t("打开图像", "Open file"))
                        .on_hover_text("Ctrl+O")
                        .clicked()
                        || open
                    {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("FFF · 3FR · TIFF", &["fff", "3fr", "tif", "tiff"])
                            .pick_file()
                        {
                            self.open_image(path, ctx);
                            editing = self.view_mode == ViewMode::Loupe;
                        }
                    }
                    if ui.button(l.t("打开目录", "Open folder")).clicked() {
                        self.open_directory_dialog();
                        editing = self.view_mode == ViewMode::Loupe;
                    }
                    ui.separator();
                    if tab(ui, !editing, l.t("图库", "Library")).clicked() {
                        editing = false;
                    }
                    if tab(ui, editing, l.t("编辑", "Develop")).clicked() {
                        editing = true;
                    }
                    self.view_mode = if editing {
                        ViewMode::Loupe
                    } else {
                        ViewMode::Grid
                    };
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_enabled_ui(self.detail.is_some(), |ui| {
                            if primary(ui, l.t("导出 TIFF", "Export TIFF")).clicked() {
                                self.export_current_file();
                            }
                        });
                        if ui
                            .add_enabled(
                                self.detail.is_some(),
                                Button::new(l.t("批量导出", "Export all")),
                            )
                            .on_hover_text(
                                if self.follow_flex_output
                                    && self.use_embedded_correction
                                    && self.manual_adjust == self.baseline_adjust
                                    && self.curve_points == self.baseline_curve_points
                                {
                                    l.t(
                                        "按各文件的内嵌设置导出整个目录",
                                        "All files with their embedded settings",
                                    )
                                } else {
                                    l.t(
                                        "将当前设置应用到整个目录",
                                        "Apply current settings to the entire folder",
                                    )
                                },
                            )
                            .clicked()
                        {
                            self.export_all_files();
                        }
                        ui.separator();
                        if tab(
                            ui,
                            self.show_info_panel && (editing || self.studio.grid_panel),
                            l.t("面板", "Panel"),
                        )
                        .on_hover_text("Tab")
                        .clicked()
                        {
                            if !editing {
                                self.studio.grid_panel = !self.studio.grid_panel;
                                self.show_info_panel = true;
                            } else {
                                self.show_info_panel = !self.show_info_panel;
                            }
                        }
                        if editing
                            && !narrow
                            && tab(ui, self.studio.browser, l.t("目录", "Folders")).clicked()
                        {
                            self.studio.browser = !self.studio.browser;
                        }
                        if !narrow {
                            ui.separator();
                            if let Some(d) = &self.detail {
                                ui.add(
                                    Label::new(
                                        RichText::new(
                                            d.path
                                                .file_name()
                                                .unwrap_or_default()
                                                .to_string_lossy(),
                                        )
                                        .color(MUTED),
                                    )
                                    .truncate(),
                                );
                            }
                        }
                    });
                })
            });
        if editing && self.selected_index.is_none() {
            if let Some(idx) = self.filtered_indices().first() {
                self.select_file(*idx, ctx);
            }
        }
        let grid = !editing;
        let browser = grid || (self.studio.browser && !narrow);
        if grid
            && !ctx.wants_keyboard_input()
            && ctx.input(|i| i.key_pressed(Key::Enter))
            && self.selected_index.is_some()
        {
            self.view_mode = ViewMode::Loupe;
        }
        self.notifications(ctx);
        if browser && (!narrow || !grid || !self.studio.grid_panel) {
            SidePanel::left("studio_folders")
                .default_width(224.)
                .width_range(164.0..=400.0)
                .frame(Frame::new().fill(PAPER).inner_margin(12))
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.strong(l.t("收藏", "Favorites"));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button(l.t("设置", "Settings")).clicked() {
                                self.show_info_panel = true;
                                self.studio.grid_panel = true;
                                self.info_panel = InfoPanel::Settings;
                            }
                        });
                    });
                    ScrollArea::vertical()
                        .id_salt("pinned")
                        .max_height(155.)
                        .show(ui, |ui| self.render_favorites(ui));
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.strong(l.t("文件夹", "Folders"));
                        if let Some(dir) = &self.current_dir {
                            let path = dir.clone();
                            if ui.small_button(l.t("刷新", "Refresh")).clicked() {
                                self.set_directory(path);
                            }
                        }
                    });
                    ScrollArea::both()
                        .id_salt("folders")
                        .show(ui, |ui| self.render_dir_tree(ui));
                });
        }
        if self.show_info_panel && (editing || self.studio.grid_panel) {
            SidePanel::right("studio_inspector")
                .default_width(362.)
                .width_range(336.0..=500.0)
                .frame(
                    Frame::new()
                        .fill(PAPER)
                        .inner_margin(Margin::symmetric(13, 10)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().button_padding.x = 7.;
                        for (mode, title) in [
                            (InfoPanel::ColorAdjust, l.t("调整", "Adjust")),
                            (InfoPanel::ColorProfile, "ICC"),
                            (InfoPanel::Split, l.t("分割", "Split")),
                            (InfoPanel::Metadata, l.t("信息", "Info")),
                            (InfoPanel::Settings, l.t("设置", "Setup")),
                        ] {
                            let info = mode == InfoPanel::Metadata
                                && matches!(
                                    self.info_panel,
                                    InfoPanel::AllTags | InfoPanel::EditHistory
                                );
                            if tab(ui, info || self.info_panel == mode, title).clicked() {
                                self.info_panel = mode;
                            }
                        }
                    });
                    ui.separator();
                    if matches!(
                        self.info_panel,
                        InfoPanel::AllTags | InfoPanel::EditHistory | InfoPanel::Metadata
                    ) {
                        ui.horizontal(|ui| {
                            ui.selectable_value(
                                &mut self.info_panel,
                                InfoPanel::Metadata,
                                s.metadata,
                            );
                            ui.selectable_value(
                                &mut self.info_panel,
                                InfoPanel::EditHistory,
                                s.history,
                            );
                            ui.selectable_value(&mut self.info_panel, InfoPanel::AllTags, s.tags);
                        });
                    }
                    if matches!(
                        self.info_panel,
                        InfoPanel::ColorAdjust | InfoPanel::ColorProfile
                    ) {
                        self.edit_actions(ui, ctx);
                    }
                    match self.info_panel {
                        InfoPanel::ColorAdjust => self.develop(ui, ctx),
                        InfoPanel::ColorProfile | InfoPanel::Split | InfoPanel::Settings => {
                            ScrollArea::vertical()
                                .id_salt(("inspector", self.info_panel as usize))
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.set_width((ui.available_width() - 6.).max(290.));
                                    match self.info_panel {
                                        InfoPanel::ColorProfile => {
                                            self.render_color_profile_panel(ui, ctx)
                                        }
                                        InfoPanel::Split => self.render_split_panel(ui, ctx),
                                        _ => self.render_settings_panel(ui),
                                    }
                                });
                        }
                        InfoPanel::Metadata => self.render_metadata_panel(ui),
                        InfoPanel::EditHistory => self.render_edit_history_panel(ui),
                        InfoPanel::AllTags => self.render_all_tags_panel(ui),
                    }
                });
        }
        if self.info_panel != InfoPanel::ColorAdjust || !self.show_info_panel {
            self.studio.edit.picker = None;
        }
        if grid && self.studio.edit.picker.is_some() {
            self.view_mode = ViewMode::Loupe;
            ctx.request_repaint();
        }
        CentralPanel::default()
            .frame(Frame::new().fill(WELL))
            .show(ctx, |ui| {
                if self.fff_files.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space((ui.available_height() * 0.4 - 66.).max(0.));
                        brand(ui, 54.);
                        ui.add_space(12.);
                        ui.label(
                            RichText::new(l.t("打开一卷底片", "Open a roll"))
                                .strong()
                                .size(23.),
                        );
                        ui.colored_label(
                            MUTED,
                            l.t(
                                "拖入文件或文件夹   /   FFF · 3FR · TIFF",
                                "Drop files or a folder   /   FFF · 3FR · TIFF",
                            ),
                        );
                        ui.add_space(8.);
                        if primary(ui, l.t("打开目录", "Open folder")).clicked() {
                            self.open_directory_dialog();
                        }
                    });
                } else if grid {
                    self.library(ui, ctx);
                } else {
                    if !self.studio.hide_strip {
                        TopBottomPanel::bottom("proofs")
                            .exact_height(102.)
                            .frame(Frame::new().fill(PAPER).inner_margin(7))
                            .show_inside(ui, |ui| self.contact_sheet(ui, ctx, true));
                    }
                    TopBottomPanel::bottom("view_tools")
                        .exact_height(40.)
                        .frame(
                            Frame::new()
                                .fill(Color32::from_rgb(27, 29, 33))
                                .inner_margin(Margin::symmetric(10, 0)),
                        )
                        .show_inside(ui, |ui| self.view_controls(ui, ctx));
                    Frame::new()
                        .inner_margin(12)
                        .show(ui, |ui| self.render_loupe_image(ui, ctx));
                }
            });
        if grid || !ctx.input(|i| i.pointer.primary_down()) {
            self.studio.edit.before = None;
        }
        self.finish_gesture(ctx);
    }

    fn notifications(&mut self, ctx: &Context) {
        let status = match &self.export_state.status {
            ExportStatus::Idle => None,
            ExportStatus::Exporting {
                current,
                total,
                current_name,
            } => Some(format!("{current} / {total}   {current_name}")),
            ExportStatus::Done { count, dir } => Some(format!(
                "{}  ·  {count}   {}",
                self.s().export_done,
                dir.display()
            )),
            ExportStatus::Error(e) => Some(e.clone()),
        };
        let status = status.or_else(|| {
            self.color_status
                .as_ref()
                .filter(|s| s.starts_with('❌'))
                .cloned()
        });
        if let Some(msg) = status {
            TopBottomPanel::bottom("notice").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("×").clicked() {
                        if matches!(self.export_state.status, ExportStatus::Idle) {
                            self.color_status = None;
                        }
                        self.export_state.status = ExportStatus::Idle;
                    }
                    ui.add(Label::new(msg).truncate());
                });
            });
        }
        if self.thumb_pending > 0 || matches!(self.loading_status, LoadingStatus::LoadingFile(_)) {
            TopBottomPanel::top("busy").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    match &self.loading_status {
                        LoadingStatus::LoadingFile(name) => {
                            ui.label(name);
                        }
                        _ => {
                            ui.label(format!(
                                "{} / {}",
                                self.thumbnails.len(),
                                self.fff_files.len()
                            ));
                        }
                    }
                });
            });
        }
    }

    fn view_controls(&mut self, ui: &mut Ui, ctx: &Context) {
        let l = Labels(self.language);
        ui.horizontal_centered(|ui| {
            if tab(ui, !self.studio.hide_strip, l.t("胶片带", "Strip")).clicked() {
                self.studio.hide_strip = !self.studio.hide_strip;
            }
            let idx = self.selected_index.map_or(0, |n| n + 1);
            if ui.available_width() > 310. {
                ui.monospace(format!("{idx} / {}", self.fff_files.len()));
            }
            let wide = ui.available_width() > 460.;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for (name, z) in [("1:1", -1.), (l.t("适应", "Fit"), 1.)] {
                    if tab(ui, self.loupe_zoom == z, name).clicked() {
                        self.loupe_zoom = z;
                        self.loupe_pan = (0., 0.);
                    }
                }
                self.compare_button(ui, ctx);
                if wide {
                    let zoom = self.loupe_zoom;
                    let mut z = if zoom < 0. { 1. } else { zoom };
                    let response = ui.add(
                        Slider::new(&mut z, 0.1..=8.)
                            .logarithmic(true)
                            .show_value(false),
                    );
                    if response.changed() {
                        self.loupe_zoom = z;
                    }
                }
                if wide {
                    if let Some((w, h)) = self
                        .detail
                        .as_ref()
                        .and_then(|d| d.tiff.export_dimensions())
                    {
                        ui.colored_label(MUTED, format!("{w} × {h}"))
                            .on_hover_text(l.t(
                                "源图像尺寸 · 预览长边上限 4096 像素",
                                "Source size · Preview limited to 4096 px",
                            ));
                    }
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shortcuts_keep_event_modifiers_after_key_release() {
        let ctx = Context::default();
        let mut input = RawInput::default();
        for key in [Key::ArrowUp, Key::Tab] {
            input.events.push(Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers {
                    ctrl: true,
                    command: true,
                    ..Default::default()
                },
            });
        }
        let _ = ctx.run(input, |ctx| {
            assert_eq!(take_key(ctx, Key::ArrowUp, |_| true), 10);
            assert_eq!(take_key(ctx, Key::ArrowUp, |_| true), 0);
            assert_eq!(take_key(ctx, Key::Tab, |m| !m.ctrl), 0);
            assert_eq!(take_key(ctx, Key::Tab, |m| m.ctrl), 10);
        });
    }
}
