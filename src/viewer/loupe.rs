//! 放大镜视图模块
//!
//! 实现单图放大查看，包含主图显示、底部胶片条导航、
//! 键盘左右箭头切换及分割区域叠加显示。

use super::split::draw_split_overlays;
use super::types::*;

use eframe::egui;

// ─── 放大镜视图 ─────────────────────────────────────────────────────────────

impl FffViewerApp {
    /// Resample only when the integer scanner interval changes. Keep
    /// screen geometry independent of the selected texture resolution.
    pub(super) fn refresh_display_scale(&mut self, viewport: egui::Vec2, ctx: &egui::Context) {
        let Some(current) = self.detail.as_ref().map(|d| d.display_stride) else {
            return;
        };
        if viewport.min_elem() <= 0.0 {
            return;
        }
        if current == 0 && (!self.follow_flex_output || self.effective_correction().is_none()) {
            return;
        }
        let Some(detail) = &mut self.detail else {
            return;
        };
        if !self.follow_flex_output {
            // Switching back to the manual pipeline must restore its source
            // without loading a preset over the user's adjustments.
            if let Some(raw) = detail.tiff.decode_scanner_preview(DISPLAY_MAX_DIM) {
                detail.preview_raw = Some(raw.into_rgb16());
                detail.display_stride = 0;
                self.histogram_needs_update = true;
                self.rebuild_texture_from_base(ctx);
            }
            return;
        }
        let Some((w, h)) = detail.tiff.export_dimensions() else {
            return;
        };
        let fit = (viewport.x / w as f32).min(viewport.y / h as f32).min(1.0);
        let scale = if self.loupe_zoom < 0.0 {
            1.0
        } else {
            fit * self.loupe_zoom
        };
        let stride = ((1.0 / scale) as u32)
            .max(w.max(h).div_ceil(DISPLAY_MAX_DIM))
            .min(w.min(h));
        if stride == detail.display_stride {
            return;
        }
        if let Some(raw) = detail.tiff.decode_flex_display(stride) {
            detail.preview_raw = Some(raw.into_rgb16());
            detail.display_stride = stride;
            self.histogram_needs_update = true;
            self.rebuild_texture_from_base(ctx);
        }
    }

    /// 渲染放大镜主图区域，处理分割叠加和键盘导航
    pub(super) fn render_loupe_image(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if let Some(ref error) = self.error_msg {
            ui.centered_and_justified(|ui| {
                ui.colored_label(egui::Color32::RED, error);
            });
            return;
        }

        self.refresh_display_scale(ui.available_size() * ctx.pixels_per_point(), ctx);
        // 为避免后续 self 借用冲突，先取出 texture 的 id 和尺寸（只读信息）
        let texture_info = self.detail.as_ref().and_then(|d| {
            self.studio
                .edit
                .clip
                .as_ref()
                .or(self.studio.edit.before.as_ref())
                .or(d.texture.as_ref())
                .map(|t| {
                    let factor = if d.display_stride > 0 {
                        d.display_stride as f32 / ctx.pixels_per_point()
                    } else {
                        1.0 / ctx.pixels_per_point()
                    };
                    (t.id(), t.size_vec2() * factor)
                })
        });
        if self.detail.is_some() {
            if let Some((texture_id, tex_size)) = texture_info {
                let available = ui.available_size();
                let fit_scale = (available.x / tex_size.x)
                    .min(available.y / tex_size.y)
                    .max(0.0001);
                // loupe_zoom: -1.0 = sentinel 代表 "100% 实际像素"；正值 = fit 的倍率
                let scale = if self.loupe_zoom < 0.0 {
                    // 点击 "100%" 后，display_size = 图像原始像素
                    1.0
                } else {
                    fit_scale * self.loupe_zoom
                };
                let display_size = egui::vec2(tex_size.x * scale, tex_size.y * scale);

                // Allocate full area with click+drag sensing for split interaction
                let sense = if self.info_panel == InfoPanel::Split {
                    egui::Sense::click_and_drag()
                } else {
                    egui::Sense::click_and_drag() | egui::Sense::hover()
                };
                let (full_rect, response) = ui.allocate_exact_size(available, sense);

                let split_mode = self.show_info_panel && self.info_panel == InfoPanel::Split;

                // 先用当前（未更新）pan 算出 image_rect 供区域交互 hit-test
                let mut image_rect =
                    egui::Align2::CENTER_CENTER.align_size_within_rect(display_size, full_rect);
                image_rect = image_rect.translate(egui::vec2(self.loupe_pan.0, self.loupe_pan.1));

                let picking = self.studio.edit.picker.is_some();
                if !split_mode && !picking && response.double_clicked() {
                    self.loupe_zoom = if self.loupe_zoom < 0.0 { 1.0 } else { -1.0 };
                    self.loupe_pan = (0.0, 0.0);
                }
                if picking {
                    self.pick_sample(&response, image_rect, ctx);
                }
                // Split 模式：优先处理区域交互（可能在本帧 drag_started 时把 dragging 置为 Some）
                if split_mode {
                    self.handle_split_interactions(&response, image_rect, ctx);
                }

                // "是否正在操作切割框" —— 只有此刻为 true 时才阻止图像 pan/zoom；
                // 光标在空白处时即便在 Split 标签下仍允许缩放/平移
                let region_busy = split_mode && self.split_state.dragging.is_some();

                // 当 scale 超出 fit 时允许 pan（否则 pan 固定为 0）
                let can_pan =
                    display_size.x > full_rect.width() || display_size.y > full_rect.height();
                if !region_busy && can_pan && response.dragged() {
                    let delta = response.drag_delta();
                    self.loupe_pan.0 += delta.x;
                    self.loupe_pan.1 += delta.y;
                }
                if !can_pan {
                    self.loupe_pan = (0.0, 0.0);
                }

                // Clamp pan
                let max_pan_x = ((display_size.x - full_rect.width()) / 2.0).max(0.0);
                let max_pan_y = ((display_size.y - full_rect.height()) / 2.0).max(0.0);
                self.loupe_pan.0 = self.loupe_pan.0.clamp(-max_pan_x, max_pan_x);
                self.loupe_pan.1 = self.loupe_pan.1.clamp(-max_pan_y, max_pan_y);

                // 更新 image_rect（pan 可能刚被改写）
                image_rect =
                    egui::Align2::CENTER_CENTER.align_size_within_rect(display_size, full_rect);
                image_rect = image_rect.translate(egui::vec2(self.loupe_pan.0, self.loupe_pan.1));

                // 鼠标滚轮缩放（正在操作区域时跳过）
                if !region_busy && response.hovered() {
                    let scroll_y = ctx.input(|i| i.smooth_scroll_delta.y);
                    if scroll_y.abs() > 0.1 {
                        let factor = (scroll_y * 0.003).exp();
                        let new_zoom = if self.loupe_zoom < 0.0 {
                            (1.0 / fit_scale) * factor
                        } else {
                            self.loupe_zoom * factor
                        };
                        self.loupe_zoom = new_zoom.clamp(0.1, 8.0);
                    }
                }

                // Draw the image
                let painter = ui.painter_at(full_rect);
                painter.image(
                    texture_id,
                    image_rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );

                // Draw split overlays（交互已在上面处理过）
                if split_mode {
                    let painter = ui.painter_at(full_rect);
                    draw_split_overlays(
                        &painter,
                        image_rect,
                        &self.split_state.regions,
                        self.split_state.selected,
                        self.split_state.dragging.map(|(i, _)| i),
                    );
                }

                // 右键菜单
                if let Some(idx) = self.selected_index.filter(|_| !picking) {
                    let path = self.fff_files[idx].clone();
                    response.context_menu(|ui| {
                        self.file_context_menu(ui, &path);
                    });
                }
            } else {
                ui.centered_and_justified(|ui| {
                    ui.label(self.s().no_preview);
                });
            }
        } else {
            ui.centered_and_justified(|ui| {
                ui.label(self.s().select_image);
            });
        }

        if ctx.wants_keyboard_input() {
            return;
        }
        // 键盘导航
        let (left, right, delete) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowLeft),
                i.key_pressed(egui::Key::ArrowRight),
                i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace),
            )
        });
        if left || right {
            let indices = self.filtered_indices();
            if !indices.is_empty() {
                let cur = indices.iter().position(|&n| Some(n) == self.selected_index);
                let count = indices.len();
                let next = match cur {
                    None => 0,
                    Some(i) if right => (i + 1) % count,
                    Some(i) => (i + count - 1) % count,
                };
                self.select_file(indices[next], ctx);
            }
        }
        // Delete/Backspace 键删除选中的分割区域
        if delete && self.show_info_panel && self.info_panel == InfoPanel::Split {
            if let Some(idx) = self.split_state.selected {
                if idx < self.split_state.regions.len() {
                    self.split_state.regions.remove(idx);
                    self.split_state.selected = None;
                    self.split_state.dragging = None;
                    self.save_sidecar();
                }
            }
        }
    }
}
