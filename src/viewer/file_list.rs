//! Virtualized contact sheet and filmstrip.
use super::{studio::*, types::*};
use eframe::egui::*;

impl FffViewerApp {
    pub(super) fn library(&mut self, ui: &mut Ui, ctx: &Context) {
        let l = Labels(self.language);
        Frame::new().inner_margin(16).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(l.t("图库", "Library")).strong().size(20.));
                ui.colored_label(
                    MUTED,
                    format!(
                        "{} / {}",
                        self.filtered_indices().len(),
                        self.fff_files.len()
                    ),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.available_width() > 400. {
                        ui.add(
                            Slider::new(&mut self.grid_thumb_size, 108.0..=315.0).show_value(false),
                        );
                    }
                    if !self.file_filter.is_empty() && ui.small_button("×").clicked() {
                        self.file_filter.clear();
                    }
                    ui.add(
                        TextEdit::singleline(&mut self.file_filter)
                            .hint_text(l.t("按文件名筛选", "Filter by name"))
                            .desired_width(183.),
                    );
                });
            });
            if let Some(dir) = &self.current_dir {
                ui.add(
                    Label::new(RichText::new(dir.display().to_string()).color(MUTED)).truncate(),
                );
            }
            ui.add_space(6.);
            if let Some(err) = &self.error_msg {
                ui.colored_label(Color32::LIGHT_RED, err);
            }
            self.contact_sheet(ui, ctx, false);
        });
    }

    pub(super) fn contact_sheet(&mut self, ui: &mut Ui, ctx: &Context, strip: bool) {
        let indices = self.filtered_indices();
        if indices.is_empty() {
            ui.colored_label(MUTED, Labels(self.language).t("未找到匹配项", "No matches"));
            if ui.button(self.s().file_filter_clear).clicked() {
                self.file_filter.clear();
            }
            return;
        }
        if strip {
            ScrollArea::horizontal().id_salt("film").show(ui, |ui| {
                ui.horizontal(|ui| {
                    for idx in indices {
                        self.tile(ui, ctx, idx, vec2(98., 78.), true);
                    }
                });
            });
        } else {
            let width = (ui.available_width() - 12.).max(80.);
            let cols = (width / self.grid_thumb_size).floor().max(1.) as usize;
            let tile = vec2(
                (width / cols as f32 - 6.).max(40.),
                (width / cols as f32 * 0.79).clamp(130., 310.),
            );
            ScrollArea::vertical().id_salt("grid").show_rows(
                ui,
                tile.y,
                indices.len().div_ceil(cols),
                |ui, rows| {
                    for row in rows {
                        ui.horizontal(|ui| {
                            for &idx in &indices[row * cols..((row + 1) * cols).min(indices.len())]
                            {
                                self.tile(ui, ctx, idx, tile, false);
                            }
                        });
                    }
                },
            );
        }
    }

    fn tile(&mut self, ui: &mut Ui, ctx: &Context, idx: usize, size: Vec2, strip: bool) {
        let (r, resp) = ui.allocate_exact_size(size, Sense::click());
        let selected = self.selected_index == Some(idx);
        if strip && selected && self.studio.scroll_to_selection {
            resp.scroll_to_me(Some(Align::Center));
            self.studio.scroll_to_selection = false;
        }
        if !ui.is_rect_visible(r) {
            return;
        }
        let path = &self.fff_files[idx];
        let p = ui.painter_at(r);
        p.rect_filled(
            r,
            5,
            if selected {
                ACTIVE
            } else if resp.hovered() {
                LINE
            } else if strip {
                WELL
            } else {
                PAPER
            },
        );
        if selected {
            p.rect_stroke(r, 5, (1.5, TEAL), StrokeKind::Inside);
        }
        let mut bounds = r.shrink(if strip { 5. } else { 10. });
        bounds.max.y -= if strip { 15. } else { 23. };
        if let Some(t) = self.thumbnails.get(path) {
            let v = vec2(t.width.max(1) as f32, t.height.max(1) as f32);
            let rect = Rect::from_center_size(bounds.center(), v * (bounds.size() / v).min_elem());
            p.image(
                t.texture.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                Color32::WHITE,
            );
        } else {
            p.text(
                bounds.center(),
                Align2::CENTER_CENTER,
                "FFF",
                FontId::monospace(13.),
                MUTED,
            );
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let font = FontId::proportional(if strip { 11. } else { 14. });
        let mut label = text::LayoutJob::simple_singleline(
            name.to_string(),
            font,
            if selected { TEAL } else { INK },
        );
        label.wrap.max_width = bounds.width();
        label.wrap.max_rows = 1;
        let g = p.layout_job(label);
        p.galley(
            pos2(bounds.center().x - g.size().x / 2., bounds.bottom() + 3.),
            g,
            INK,
        );
        resp.context_menu(|ui| self.file_context_menu(ui, path));
        let resp = resp
            .on_hover_text(name)
            .on_hover_cursor(CursorIcon::PointingHand);
        if resp.clicked() || resp.double_clicked() {
            self.select_file(idx, ctx);
            if resp.double_clicked() {
                self.view_mode = ViewMode::Loupe;
                self.studio.scroll_to_selection = true;
            }
        }
    }
    /// 返回匹配当前过滤条件的文件索引列表（子序列模糊匹配）
    pub(super) fn filtered_indices(&self) -> Vec<usize> {
        if self.file_filter.is_empty() {
            return (0..self.fff_files.len()).collect();
        }
        let query = self.file_filter.to_lowercase();
        self.fff_files
            .iter()
            .enumerate()
            .filter(|(_, path)| {
                // 匹配完整文件名（名称+扩展名）
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                // 也匹配扩展名
                let ext = path
                    .extension()
                    .map(|e| e.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                // 模糊匹配：查询字符必须按顺序出现（子序列匹配）
                fn subsequence(haystack: &str, needle: &str) -> bool {
                    let mut chars = haystack.chars();
                    needle.chars().all(|nc| chars.any(|hc| hc == nc))
                }
                subsequence(&name, &query) || subsequence(&ext, &query)
            })
            .map(|(idx, _)| idx)
            .collect()
    }
}
