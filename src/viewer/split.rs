//! 底片分割与导出模块
//!
//! 实现底片分割功能：分割面板 UI、区域交互（移动/缩放/旋转）、
//! 分割区域叠加绘制、裁切导出及双线性插值采样。

use super::types::*;

use eframe::egui;
use std::path::Path;

use fff_viewer::color;
use fff_viewer::tiff::TiffFile;

use fff_viewer::{
    color::flex::native,
    flexcolor::{EditHistory, ImageCorrection},
};
use image::DynamicImage;

// Manual display-only controls are not part of the scanner LUT.
pub(super) fn finish_adjustments(img: DynamicImage, a: &color::ManualAdjust) -> DynamicImage {
    if (a.apply_exposure && a.exposure != 0.)
        || (a.apply_color_temp && (a.tint != 0. || a.color_temperature != 0.))
        || (a.apply_midtone && a.midtone != 0.)
        || (a.apply_highlights && a.highlights != 0.)
        || (a.apply_shadows && a.shadows != 0.)
        || (a.apply_shadow_depth && a.lightness < 0.)
        || (a.apply_color_balance && [a.r_shift, a.g_shift, a.b_shift] != [0.; 3])
    {
        color::apply_display_adjust(&img, a)
    } else {
        img
    }
}

pub(super) fn display_target(
    img: DynamicImage,
    corr: &ImageCorrection,
    icc: Option<&[u8]>,
    target: color::TargetColorSpace,
) -> DynamicImage {
    let mut img = if let Some(data) = icc {
        color::apply_icc_transform_ex(&img, data, target, Default::default()).unwrap_or(img)
    } else {
        img
    };
    if matches!(corr.mode, 2 | 3 | 5) {
        let mut c = corr.clone();
        c.convert = false;
        img = native::preview(img.clone(), &c).unwrap_or(img);
    }
    img
}

fn render_profile(
    img: DynamicImage,
    corr: &ImageCorrection,
    p: &ExportPipeline,
    curves: &mut native::BatchCurves,
) -> DynamicImage {
    let img = finish_adjustments(native::scanner_in_batch(img, corr, curves), &p.manual_adjust);
    if p.follow_flex_output {
        img
    } else {
        display_target(img, corr, p.icc_data.as_deref(), p.target_color_space)
    }
}

fn save_profile(
    img: DynamicImage,
    dst: &Path,
    p: &ExportPipeline,
    create_new: bool,
) -> Result<(), String> {
    if let Some(corr) = p.correction.as_ref().filter(|_| p.follow_flex_output) {
        native::write_tiff(img, corr, dst, create_new)
    } else {
        img.save(dst).map_err(|e| e.to_string())
    }
}

impl FffViewerApp {
    /// Same TIFF path as a viewer export with the current embedded entry
    /// selected and no manual overrides. Never overwrite an existing file.
    pub(crate) fn export_embedded(
        src: &Path,
        dst: &Path,
        curves: &mut native::BatchCurves,
    ) -> Result<(), String> {
        let t = TiffFile::open(src).map_err(|e| e.to_string())?;
        let h = EditHistory::parse_from_tiff(&t).ok_or("Missing FlexColor history")?;
        let correction = h
            .settings
            .get(h.current_index)
            .ok_or("Invalid FlexColor history index")?
            .correction
            .clone();
        drop(t);
        let pipeline = ExportPipeline {
            correction: Some(correction),
            icc_data: None,
            target_color_space: Default::default(),
            follow_flex_output: true,
            manual_adjust: Default::default(),
            film_lut: None,
            curve_points: Vec::new(),
        };
        Self::export_impl(src, dst, &pipeline, true, curves)
    }

    // ── 导出 ─────────────────────────────────────────────────────────

    /// 导出当前选中的单个文件为标准 TIFF（应用当前色彩调整）
    pub(super) fn export_current_file(&mut self) {
        let Some(detail) = &self.detail else { return };
        let src_path = detail.path.clone();
        log::info!("Export single: {}", src_path.display());
        let default_name = src_path
            .file_stem()
            .map(|n| format!("{}.tiff", n.to_string_lossy()))
            .unwrap_or_else(|| "export.tiff".to_string());

        let pipeline = self.build_export_pipeline();

        if let Some(save_path) = rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter("TIFF", &["tiff", "tif"])
            .save_file()
        {
            log::info!("Exporting to: {}", save_path.display());
            match Self::export_fff_to_tiff(&src_path, &save_path, &pipeline) {
                Ok(()) => {
                    log::info!("Export OK: {}", save_path.display());
                    self.export_state.status = ExportStatus::Done {
                        count: 1,
                        dir: save_path.parent().unwrap_or(Path::new(".")).to_path_buf(),
                    };
                }
                Err(e) => {
                    log::error!("Export failed: {} — {}", src_path.display(), e);
                    self.export_state.status = ExportStatus::Error(format!("{}: {}", src_path.display(), e));
                }
            }
        }
    }

    /// 批量导出当前目录下所有文件为标准 TIFF（应用当前色彩调整）
    pub(super) fn export_all_files(&mut self) {
        if self.fff_files.is_empty() {
            return;
        }

        let Some(out_dir) = rfd::FileDialog::new()
            .set_title("Select output directory")
            .pick_folder()
        else {
            return;
        };

        let pipeline = self.build_export_pipeline();
        let files = self.fff_files.clone();
        let total = files.len();
        log::info!("Export all: {} files → {}", total, out_dir.display());

        let mut curves = native::BatchCurves::default();
        for (i, src_path) in files.iter().enumerate() {
            let name = src_path
                .file_stem()
                .map(|n| format!("{}.tiff", n.to_string_lossy()))
                .unwrap_or_else(|| format!("export_{}.tiff", i));

            self.export_state.status = ExportStatus::Exporting {
                current: i + 1,
                total,
                current_name: name.clone(),
            };

            let dst = out_dir.join(&name);
            log::info!(
                "Batch export [{}/{}]: {} → {}",
                i + 1,
                total,
                src_path.display(),
                dst.display()
            );
            let result = if self.follow_flex_output
                && self.use_embedded_correction
                && self.manual_adjust == self.baseline_adjust
                && self.curve_points == self.baseline_curve_points
            {
                Self::export_embedded(src_path, &dst, &mut curves)
            } else {
                Self::export_fff_to_tiff(src_path, &dst, &pipeline)
            };
            if let Err(e) = result {
                log::error!("Batch export failed at [{}/{}]: {}", i + 1, total, e);
                self.export_state.status = ExportStatus::Error(format!("{}: {}", src_path.display(), e));
                return;
            }
        }

        log::info!("Batch export complete: {} files", total);
        self.export_state.status = ExportStatus::Done {
            count: total,
            dir: out_dir,
        };
    }

    /// 构建当前色彩处理管线参数，供导出使用
    fn build_export_pipeline(&self) -> ExportPipeline {
        // ICC 配置文件数据
        let icc_data = if self.use_embedded_icc {
            self.detail
                .as_ref()
                .and_then(|d| d.embedded_icc.clone())
        } else if let Some(idx) = self.selected_input_profile {
            self.available_profiles
                .get(idx)
                .and_then(|p| std::fs::read(&p.path).ok())
        } else {
            None
        };

        let correction = self.effective_correction();
        let manual_adjust = if correction.is_some() {
            self.residual_display_adjust()
        } else {
            self.manual_adjust.clone()
        };
        ExportPipeline {
            correction,
            icc_data,
            target_color_space: self.target_color_space,
            follow_flex_output: self.follow_flex_output,
            manual_adjust,
            film_lut: self.extracted_film_lut.clone(),
            curve_points: self.curve_points.clone(),
        }
    }

    /// 将单个 FFF 文件导出为标准 TIFF。
    /// 解码全分辨率 16-bit 图像，应用与预览相同的色彩处理管线，写入新文件。
    pub(super) fn export_fff_to_tiff(
        src: &Path,
        dst: &Path,
        pipeline: &ExportPipeline,
    ) -> Result<(), String> {
        Self::export_impl(src, dst, pipeline, false, &mut Default::default())
    }

    fn export_impl(
        src: &Path,
        dst: &Path,
        pipeline: &ExportPipeline,
        create_new: bool,
        curves: &mut native::BatchCurves,
    ) -> Result<(), String> {
        // Guard: never overwrite the source file
        if let (Ok(src_canon), Ok(dst_canon)) = (src.canonicalize(), dst.canonicalize()) {
            if src_canon == dst_canon {
                return Err("Cannot overwrite source file".to_string());
            }
        }

        log::info!("export_fff_to_tiff: {} → {}", src.display(), dst.display());
        let tiff = TiffFile::open(src).map_err(|e| {
            log::error!("export: failed to open {}: {}", src.display(), e);
            e.to_string()
        })?;

        let mut img = tiff
            .decode_for_export()
            .ok_or_else(|| {
                log::error!("export: failed to decode {}", src.display());
                "Failed to decode image data".to_string()
            })?;

        log::info!("export: decoded {}x{} {:?}", img.width(), img.height(), img.color());

        // 应用与预览相同的色彩处理管线（全分辨率）

        if let Some(ref correction) = pipeline.correction {
            log::info!(
                "export: applying flex pipeline (film_type={})",
                correction.film_type
            );
            img = render_profile(img, correction, pipeline, curves);
        } else {
            // 无 active correction 时回退到旧路径
            img = color::apply_color_pipeline(
                img,
                &pipeline.manual_adjust,
                &pipeline.curve_points,
                pipeline.film_lut.as_ref(),
                pipeline.icc_data.as_deref(),
                pipeline.target_color_space,
            );
        }

        save_profile(img, dst, pipeline, create_new).map_err(|e| {
            log::error!("export: failed to save {}: {}", dst.display(), e);
            e.to_string()
        })?;

        log::info!("export: saved {}", dst.display());
        Ok(())
    }

    // ── 分割与导出 ─────────────────────────────────────────────────

    /// 渲染分割面板：画幅选择、区域列表、命名模式和导出按钮
    pub(super) fn render_split_panel(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        let s = self.s();
        ui.strong(super::studio::Labels(self.language).t("分割导出", "Split export"));
        ui.separator();

        // Film format selector
        ui.strong(s.film_format);
        ui.add_space(2.0);
        let old_format = self.split_state.format;
        egui::ComboBox::from_id_salt("film_format_combo")
            .selected_text(self.split_state.format.label())
            .width(ui.available_width() - 16.0)
            .show_ui(ui, |ui| {
                for &fmt in FilmFormat::ALL {
                    ui.selectable_value(&mut self.split_state.format, fmt, fmt.label());
                }
            });

        // Orientation toggle (only for non-free, non-square formats)
        let old_portrait = self.split_state.portrait;
        if let Some(ratio) = self.split_state.format.ratio() {
            if (ratio - 1.0).abs() > 0.01 {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(s.orientation_label);
                    ui.selectable_value(&mut self.split_state.portrait, false, s.landscape_label);
                    ui.selectable_value(&mut self.split_state.portrait, true, s.portrait_label);
                });
            }
        }
        if self.split_state.format != old_format || self.split_state.portrait != old_portrait {
            self.save_sidecar();
        }

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);

        // Add / Clear buttons
        let has_detail = self.detail.is_some();
        ui.horizontal(|ui| {
            if ui.add_enabled(has_detail, egui::Button::new(s.add_region)).clicked() {
                self.add_split_region();
                self.save_sidecar();
            }
            if ui.add_enabled(!self.split_state.regions.is_empty(), egui::Button::new(s.clear_all)).clicked() {
                self.split_state.regions.clear();
                self.split_state.dragging = None;
                self.split_state.selected = None;
                self.save_sidecar();
            }
        });

        ui.add_space(8.0);

        // Region list
        if self.split_state.regions.is_empty() {
            ui.label(
                egui::RichText::new(s.no_regions)
                    .small()
                    .color(ui.visuals().weak_text_color()),
            );
        } else {
            // 全分辨率像素尺寸（用于将归一化 w/h 换算成像素显示/编辑）
            let full_dims = self.detail.as_ref().and_then(|d| d.tiff.export_dimensions());
            let mut remove_idx = None;
            let mut copy_idx = None;
            let mut commit = false;
            let n_regions = self.split_state.regions.len();
            for i in 0..n_regions {
                let color = REGION_COLORS[i % REGION_COLORS.len()];
                let is_active = self.split_state.selected == Some(i);

                ui.horizontal_wrapped(|ui| {
                    // Color swatch
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 2.0, color);

                    let label = format!("{} #{}", s.region_label, i + 1);
                    let rt = if is_active {
                        egui::RichText::new(&label).strong()
                    } else {
                        egui::RichText::new(&label)
                    };
                    if ui.selectable_label(is_active, rt).clicked() {
                        self.split_state.selected = Some(i);
                    }

                    if let Some((fw, fh)) = full_dims {
                        // 可编辑：像素宽 × 高 + 旋转角度（拖动或键入）
                        let r = &self.split_state.regions[i];
                        let mut w_px = (r.w * fw as f32).round();
                        let mut h_px = (r.h * fh as f32).round();
                        let mut ang = r.angle.to_degrees();
                        let mut live = false;

                        let rw = ui.add(
                            egui::DragValue::new(&mut w_px)
                                .speed(2.0)
                                .range(1.0..=fw as f32)
                                .fixed_decimals(0),
                        );
                        live |= rw.changed();
                        commit |= rw.drag_stopped() || rw.lost_focus();
                        ui.label("×");
                        let rh = ui.add(
                            egui::DragValue::new(&mut h_px)
                                .speed(2.0)
                                .range(1.0..=fh as f32)
                                .fixed_decimals(0),
                        );
                        live |= rh.changed();
                        commit |= rh.drag_stopped() || rh.lost_focus();
                        let ra = ui.add(
                            egui::DragValue::new(&mut ang)
                                .speed(0.2)
                                .range(-180.0..=180.0)
                                .fixed_decimals(1)
                                .suffix("°"),
                        );
                        live |= ra.changed();
                        commit |= ra.drag_stopped() || ra.lost_focus();

                        if live {
                            let region = &mut self.split_state.regions[i];
                            region.w = (w_px / fw as f32).clamp(0.001, 1.0);
                            region.h = (h_px / fh as f32).clamp(0.001, 1.0);
                            region.angle = ang.to_radians();
                            region.clamp_to_image();
                        }
                    } else {
                        // 无全分辨率信息：回退显示百分比
                        let r = &self.split_state.regions[i];
                        let angle_deg = r.angle.to_degrees();
                        let info = if angle_deg.abs() > 0.1 {
                            format!("{:.0}%×{:.0}% ∠{:.1}°", r.w * 100.0, r.h * 100.0, angle_deg)
                        } else {
                            format!("{:.0}%×{:.0}%", r.w * 100.0, r.h * 100.0)
                        };
                        ui.label(
                            egui::RichText::new(info)
                                .small()
                                .color(ui.visuals().weak_text_color()),
                        );
                    }

                    if ui.small_button(super::studio::Labels(self.language).t("复制", "Copy")).on_hover_text(s.copy_region).clicked() {
                        copy_idx = Some(i);
                    }
                    if ui.small_button("×").clicked() {
                        remove_idx = Some(i);
                    }
                });
            }

            // 编辑提交（拖动结束/失焦）才写 sidecar，避免拖动过程中频繁写盘
            if commit {
                self.save_sidecar();
            }

            // 复制区域：克隆并轻微偏移，选中新区域
            if let Some(idx) = copy_idx {
                let mut clone = self.split_state.regions[idx].clone();
                clone.cx = (clone.cx + 0.02).min(0.99);
                clone.cy = (clone.cy + 0.02).min(0.99);
                clone.clamp_to_image();
                self.split_state.regions.push(clone);
                self.split_state.selected = Some(self.split_state.regions.len() - 1);
                self.save_sidecar();
            }

            if let Some(idx) = remove_idx {
                self.split_state.regions.remove(idx);
                // Fix selected index
                if let Some(sel) = self.split_state.selected {
                    if sel == idx {
                        self.split_state.selected = None;
                    } else if sel > idx {
                        self.split_state.selected = Some(sel - 1);
                    }
                }
                // Fix dragging index
                if let Some((drag_idx, _)) = &self.split_state.dragging {
                    if *drag_idx == idx {
                        self.split_state.dragging = None;
                    } else if *drag_idx > idx {
                        self.split_state.dragging = Some((*drag_idx - 1, DragKind::Move));
                    }
                }
                self.save_sidecar();
            }
        }

        ui.add_space(12.0);
        ui.separator();
        ui.add_space(4.0);

        // Naming pattern
        ui.strong(s.naming_pattern);
        ui.add_space(2.0);
        let old_pattern = self.split_state.naming_pattern.clone();
        let resp = ui.text_edit_singleline(&mut self.split_state.naming_pattern);
        if resp.lost_focus() && self.split_state.naming_pattern != old_pattern {
            self.save_sidecar();
        }
        ui.label(
            egui::RichText::new("{name} = filename, {n} = index")
                .small()
                .color(ui.visuals().weak_text_color()),
        );

        // Preview of naming
        if !self.split_state.regions.is_empty() {
            if let Some(detail) = &self.detail {
                let stem = detail.path.file_stem()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "file".to_string());
                let preview = self.split_state.naming_pattern
                    .replace("{name}", &stem)
                    .replace("{n}", "1");
                ui.label(
                    egui::RichText::new(format!("→ {}.tif", preview))
                        .small()
                        .color(ui.visuals().weak_text_color()),
                );
            }
        }

        ui.add_space(12.0);

        // Export button
        let can_export = has_detail && !self.split_state.regions.is_empty();
        if ui.add_enabled(can_export, egui::Button::new(s.export_splits)).clicked() {
            self.export_split_regions();
        }

        // Show export status
        if let ExportStatus::Done { count, ref dir } = self.export_state.status {
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(format!("✅ {} {} → {}", s.split_exported, count, dir.display()))
                    .color(if ui.visuals().dark_mode {
                        egui::Color32::from_rgb(100, 255, 100)
                    } else {
                        egui::Color32::from_rgb(0, 140, 0)
                    }),
            );
        }
        if let ExportStatus::Error(ref e) = self.export_state.status {
            ui.add_space(4.0);
            ui.colored_label(egui::Color32::RED, format!("❌ {}", e));
        }
    }

    /// 添加一个新的分割区域，根据画幅格式计算初始大小
    pub(super) fn add_split_region(&mut self) {
        let effective_ratio = self.split_state.format.ratio().map(|r| {
            if self.split_state.portrait { 1.0 / r } else { r }
        });

        // Default region: centered, ~30% of image height
        let h = 0.3_f32.min(1.0);
        let w = if let Some(ratio) = effective_ratio {
            let img_aspect = self.detail.as_ref()
                .and_then(|d| d.texture.as_ref())
                .map(|t| t.size_vec2().x / t.size_vec2().y)
                .unwrap_or(1.0);
            (h * ratio / img_aspect).min(0.95)
        } else {
            0.3
        };

        let n = self.split_state.regions.len();
        let y_offset = (n as f32 * 0.05) % 0.5;
        let mut region = SplitRegion {
            cx: 0.5,
            cy: (0.1 + y_offset + h / 2.0).min(1.0 - h / 2.0),
            w: w.min(1.0),
            h: h.min(1.0),
            angle: 0.0,
        };
        region.clamp_to_image();
        let new_idx = self.split_state.regions.len();
        self.split_state.selected = Some(new_idx);
        self.split_state.regions.push(region);
    }

    /// 处理分割区域的鼠标交互：悬停光标、拖拽开始/进行/结束
    pub(super) fn handle_split_interactions(&mut self, response: &egui::Response, image_rect: egui::Rect, ctx: &egui::Context) {
        let handle_radius = 10.0_f32;
        // 与绘制时的视觉半径一致（见 draw_split_overlays），命中区域贴合所见
        let rot_handle_radius = 7.0_f32;

        // --- Hover cursor ---
        if response.hovered() && self.split_state.dragging.is_none() {
            if let Some(mouse_pos) = response.hover_pos() {
                let mut cursor = None;
                'outer: for (_i, region) in self.split_state.regions.iter().enumerate().rev() {
                    let corners = region.corners_screen(image_rect);

                    // Check rotation handle
                    let rot_pos = region.rotation_handle_screen(image_rect);
                    if mouse_pos.distance(rot_pos) <= rot_handle_radius + 3.0 {
                        cursor = Some(egui::CursorIcon::Alias);
                        break;
                    }

                    // Check corner handles [TL, TR, BR, BL]
                    for (ci, corner) in corners.iter().enumerate() {
                        if mouse_pos.distance(*corner) <= handle_radius + 2.0 {
                            cursor = Some(resize_cursor_for_corner(ci, region.angle));
                            break 'outer;
                        }
                    }

                    // Check body
                    if region.contains_screen_point(mouse_pos, image_rect) {
                        cursor = Some(egui::CursorIcon::Grab);
                        break;
                    }
                }
                if let Some(c) = cursor {
                    ctx.set_cursor_icon(c);
                }
            }
        }

        // --- Drag start ---
        if response.drag_started() {
            if let Some(mouse_pos) = response.interact_pointer_pos() {
                let mut found = None;
                for (i, region) in self.split_state.regions.iter().enumerate().rev() {
                    let corners = region.corners_screen(image_rect);

                    // Rotation handle
                    let rot_pos = region.rotation_handle_screen(image_rect);
                    if mouse_pos.distance(rot_pos) <= rot_handle_radius + 3.0 {
                        found = Some((i, DragKind::Rotate));
                        break;
                    }

                    // Corner handles [TL, TR, BR, BL]
                    let corner_kinds = [
                        DragKind::ResizeTopLeft,
                        DragKind::ResizeTopRight,
                        DragKind::ResizeBottomRight,
                        DragKind::ResizeBottomLeft,
                    ];
                    let mut hit_corner = false;
                    for (ci, corner) in corners.iter().enumerate() {
                        if mouse_pos.distance(*corner) <= handle_radius + 2.0 {
                            found = Some((i, corner_kinds[ci]));
                            hit_corner = true;
                            break;
                        }
                    }
                    if hit_corner {
                        break;
                    }

                    // Body
                    if region.contains_screen_point(mouse_pos, image_rect) {
                        found = Some((i, DragKind::Move));
                        break;
                    }
                }
                self.split_state.dragging = found;
                self.split_state.selected = found.map(|(i, _)| i);
                // 旋转起手：记录「指针角度 − 当前区域角度」，后续按此偏移平滑旋转
                if let Some((i, DragKind::Rotate)) = found {
                    let region = &self.split_state.regions[i];
                    let cx_s = image_rect.min.x + region.cx * image_rect.width();
                    let cy_s = image_rect.min.y + region.cy * image_rect.height();
                    let pointer_angle = (mouse_pos.x - cx_s).atan2(-(mouse_pos.y - cy_s));
                    self.split_state.rotate_offset = pointer_angle - region.angle;
                }
            }
        }

        // --- Dragging ---
        if response.dragged() {
            if let Some((idx, kind)) = self.split_state.dragging {
                if idx < self.split_state.regions.len() {
                    let iw = image_rect.width();
                    let ih = image_rect.height();
                    if iw > 0.0 && ih > 0.0 {
                        match kind {
                            DragKind::Move => {
                                let delta = response.drag_delta();
                                let dx = delta.x / iw;
                                let dy = delta.y / ih;
                                let region = &mut self.split_state.regions[idx];
                                region.cx += dx;
                                region.cy += dy;
                                region.clamp_to_image();
                                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                            }
                            DragKind::Rotate => {
                                if let Some(mouse_pos) = response.interact_pointer_pos() {
                                    let cx_s = image_rect.min.x + self.split_state.regions[idx].cx * iw;
                                    let cy_s = image_rect.min.y + self.split_state.regions[idx].cy * ih;
                                    let pointer_angle = (mouse_pos.x - cx_s).atan2(-(mouse_pos.y - cy_s));
                                    // 减去起手偏移，使框从当前角度平滑旋转，而非跳到指针绝对角度
                                    self.split_state.regions[idx].angle = pointer_angle - self.split_state.rotate_offset;
                                    self.split_state.regions[idx].clamp_to_image();
                                    ctx.set_cursor_icon(egui::CursorIcon::Alias);
                                }
                            }
                            resize_kind => {
                                let delta = response.drag_delta();
                                let dx = delta.x / iw;
                                let dy = delta.y / ih;
                                let from_left = matches!(resize_kind, DragKind::ResizeTopLeft | DragKind::ResizeBottomLeft);
                                let from_top = matches!(resize_kind, DragKind::ResizeTopLeft | DragKind::ResizeTopRight);
                                self.resize_region(idx, dx, dy, from_left, from_top, image_rect);
                                let ci = match resize_kind {
                                    DragKind::ResizeTopLeft => 0,
                                    DragKind::ResizeTopRight => 1,
                                    DragKind::ResizeBottomRight => 2,
                                    DragKind::ResizeBottomLeft => 3,
                                    _ => 0,
                                };
                                ctx.set_cursor_icon(resize_cursor_for_corner(ci, self.split_state.regions[idx].angle));
                            }
                        }
                    }
                }
            }
        }

        if response.drag_stopped() {
            if self.split_state.dragging.is_some() {
                self.save_sidecar();
            }
            self.split_state.dragging = None;
        }
    }

    /// 调整分割区域大小，支持宽高比锁定和旋转坐标变换
    pub(super) fn resize_region(
        &mut self,
        idx: usize,
        dx: f32,
        dy: f32,
        from_left: bool,
        from_top: bool,
        image_rect: egui::Rect,
    ) {
        let effective_ratio = self.split_state.format.ratio().map(|r| {
            if self.split_state.portrait { 1.0 / r } else { r }
        });
        let img_aspect = image_rect.width() / image_rect.height();

        let region = &mut self.split_state.regions[idx];

        // Transform the screen-space delta into the region's local (rotated) space
        let (sin_a, cos_a) = region.angle.sin_cos();
        let local_dx = dx * cos_a + dy * sin_a;
        let local_dy = -dx * sin_a + dy * cos_a;

        // Determine sign: left/top edges move opposite to right/bottom
        let sx = if from_left { -1.0 } else { 1.0 };
        let dw = sx * local_dx;

        let new_w = (region.w + dw).max(0.01);
        let actual_dw = new_w - region.w;

        // Shift center: when resizing from one side, center moves by half the delta
        // in the region's local coordinate system, then rotated back
        let shift_local_x = actual_dw / 2.0 * sx;
        region.w = new_w;

        if let Some(ratio) = effective_ratio {
            // Constrain aspect ratio: h = w * img_aspect / ratio
            let new_h = region.w * img_aspect / ratio;
            let actual_dh = new_h - region.h;
            let sy = if from_top { -1.0 } else { 1.0 };
            let shift_local_y = actual_dh / 2.0 * sy;
            region.h = new_h;
            // Rotate shift back to image coordinate system
            region.cx += shift_local_x * cos_a - shift_local_y * sin_a;
            region.cy += shift_local_x * sin_a + shift_local_y * cos_a;
        } else {
            let sy = if from_top { -1.0 } else { 1.0 };
            let dh_local = sy * local_dy;
            let new_h = (region.h + dh_local).max(0.01);
            let actual_dh = new_h - region.h;
            let shift_local_y = actual_dh / 2.0 * sy;
            region.h = new_h;
            region.cx += shift_local_x * cos_a - shift_local_y * sin_a;
            region.cy += shift_local_x * sin_a + shift_local_y * cos_a;
        }

        region.clamp_to_image();
    }

    /// 导出所有分割区域为独立的 TIFF 文件（应用当前色彩调整）
    pub(super) fn export_split_regions(&mut self) {
        let s = self.s();
        let Some(detail) = &self.detail else { return };
        if self.split_state.regions.is_empty() {
            return;
        }

        let Some(out_dir) = rfd::FileDialog::new()
            .set_title("Select output directory")
            .pick_folder()
        else {
            return;
        };

        let src_path = detail.path.clone();
        let stem = src_path.file_stem()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "file".to_string());

        // Decode full-resolution image for export
        let mut img = match detail.tiff.decode_for_export() {
            Some(img) => img,
            None => {
                self.export_state.status = ExportStatus::Error("Failed to decode image".into());
                return;
            }
        };

        // 应用色彩处理管线（全分辨率）：胶片处理 → 色阶 → ICC → 显示调整
        let pipeline = self.build_export_pipeline();

        if let Some(ref correction) = pipeline.correction {
            img = render_profile(img, correction, &pipeline, &mut Default::default());
        } else {
            img = color::apply_color_pipeline(
                img,
                &pipeline.manual_adjust,
                &pipeline.curve_points,
                pipeline.film_lut.as_ref(),
                pipeline.icc_data.as_deref(),
                pipeline.target_color_space,
            );
        }

        let img_w = img.width();
        let img_h = img.height();
        let mut exported = 0;

        for (i, region) in self.split_state.regions.iter().enumerate() {
            let name = self.split_state.naming_pattern
                .replace("{name}", &stem)
                .replace("{n}", &(i + 1).to_string());
            let out_path = out_dir.join(format!("{}.tif", name));

            // Guard: never overwrite source
            if let (Ok(src_c), Ok(dst_c)) = (src_path.canonicalize(), out_path.canonicalize()) {
                if src_c == dst_c {
                    self.export_state.status = ExportStatus::Error(s.cannot_overwrite_source.to_string());
                    return;
                }
            }

            let cropped = crop_rotated_region(&img, region, img_w, img_h);

            let (cw, ch) = (cropped.width(), cropped.height());
            match save_profile(cropped, &out_path, &pipeline, false) {
                Ok(()) => {
                    log::info!("Split export: {} ({}x{})", out_path.display(), cw, ch);
                    exported += 1;
                }
                Err(e) => {
                    log::error!("Split export failed: {} — {}", out_path.display(), e);
                    self.export_state.status = ExportStatus::Error(format!("{}: {}", out_path.display(), e));
                    return;
                }
            }
        }

        self.export_state.status = ExportStatus::Done {
            count: exported,
            dir: out_dir,
        };
        log::info!("Split export: {} files", exported);
    }


}

// ─── 分割叠加层绘制 ─────────────────────────────────────────────────────────

/// 在图像上绘制所有分割区域的叠加层（边框、角点手柄、旋转手柄、编号标签）
pub(super) fn draw_split_overlays(
    painter: &egui::Painter,
    image_rect: egui::Rect,
    regions: &[SplitRegion],
    selected_idx: Option<usize>,
    dragging_idx: Option<usize>,
) {
    let handle_size = 7.0_f32;
    let rot_handle_radius = 7.0_f32;

    for (i, region) in regions.iter().enumerate() {
        let corners = region.corners_screen(image_rect);
        let color = REGION_COLORS[i % REGION_COLORS.len()];
        let is_selected = selected_idx == Some(i);
        // 正在拖动（移动/缩放/旋转）的框为实色，其余半透明，降低对画面的干扰
        let is_active = dragging_idx == Some(i);
        let line_alpha: u8 = if is_active { 255 } else { 110 };
        let white_alpha: u8 = if is_active { 255 } else { 120 };
        let stroke_width: f32 = if is_selected { 1.5 } else { 1.0 };

        let edge = egui::Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), line_alpha);
        let white = egui::Color32::from_rgba_unmultiplied(255, 255, 255, white_alpha);

        // Semi-transparent fill (rotated quad)
        let fill_alpha: u8 = if is_active { 32 } else { 16 };
        let fill = egui::Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), fill_alpha);
        let mut quad_mesh = egui::Mesh::default();
        for c in &corners {
            quad_mesh.colored_vertex(*c, fill);
        }
        quad_mesh.add_triangle(0, 1, 2);
        quad_mesh.add_triangle(0, 2, 3);
        painter.add(egui::Shape::mesh(quad_mesh));

        // Border：更细的虚线（闭合多段线一次性生成所有边的虚线）
        let stroke = egui::Stroke::new(stroke_width, edge);
        let loop_pts = [corners[0], corners[1], corners[2], corners[3], corners[0]];
        painter.extend(egui::Shape::dashed_line(&loop_pts, stroke, 6.0, 4.0));

        // Corner handles
        for corner in &corners {
            let handle_rect =
                egui::Rect::from_center_size(*corner, egui::vec2(handle_size, handle_size));
            painter.rect_filled(handle_rect, 2.0, edge);
            painter.rect_stroke(
                handle_rect,
                2.0,
                egui::Stroke::new(1.0_f32, white),
                egui::StrokeKind::Outside,
            );
        }

        // Rotation handle (circle above top edge)
        let rot_pos = region.rotation_handle_screen(image_rect);
        // Line from top-center to rotation handle
        let top_center = egui::pos2(
            (corners[0].x + corners[1].x) / 2.0,
            (corners[0].y + corners[1].y) / 2.0,
        );
        painter.line_segment(
            [top_center, rot_pos],
            egui::Stroke::new(1.0_f32, edge),
        );
        painter.circle_filled(rot_pos, rot_handle_radius, edge);
        painter.circle_stroke(
            rot_pos,
            rot_handle_radius,
            egui::Stroke::new(1.0_f32, white),
        );
        // Rotation icon: small arc arrow
        painter.text(
            rot_pos,
            egui::Align2::CENTER_CENTER,
            "↻",
            egui::FontId::proportional(10.0),
            white,
        );

        // Region number label (at first corner)
        let label_pos = egui::pos2(corners[0].x + 4.0, corners[0].y + 2.0);
        let galley = painter.layout_no_wrap(
            format!("#{}", i + 1),
            egui::FontId::proportional(14.0),
            egui::Color32::WHITE,
        );
        let label_rect = egui::Rect::from_min_size(
            label_pos,
            galley.size() + egui::vec2(6.0, 2.0),
        );
        painter.rect_filled(
            label_rect,
            3.0,
            egui::Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 180),
        );
        painter.galley(label_pos + egui::vec2(3.0, 1.0), galley, egui::Color32::WHITE);
    }
}

/// 根据角点索引和区域旋转角度选择合适的缩放光标图标
fn resize_cursor_for_corner(corner_idx: usize, angle: f32) -> egui::CursorIcon {
    // Base diagonal angles for corners [TL, TR, BR, BL]
    // TL/BR → NwSe (\), TR/BL → NeSw (/)
    let base_deg = [-45.0_f32, 45.0, 135.0, 225.0];
    let total = base_deg[corner_idx] + angle.to_degrees();
    // Normalize to [0, 180)
    let norm = ((total % 180.0) + 180.0) % 180.0;
    if norm < 22.5 || norm >= 157.5 {
        egui::CursorIcon::ResizeHorizontal
    } else if norm < 67.5 {
        egui::CursorIcon::ResizeNeSw
    } else if norm < 112.5 {
        egui::CursorIcon::ResizeVertical
    } else {
        egui::CursorIcon::ResizeNwSe
    }
}

/// 从源图像中裁切旋转区域，使用双线性插值保证质量
fn crop_rotated_region(
    img: &image::DynamicImage,
    region: &SplitRegion,
    img_w: u32,
    img_h: u32,
) -> image::DynamicImage {
    let out_w = (region.w * img_w as f32).round() as u32;
    let out_h = (region.h * img_h as f32).round() as u32;
    let out_w = out_w.max(1);
    let out_h = out_h.max(1);

    let cx_px = region.cx * img_w as f32;
    let cy_px = region.cy * img_h as f32;
    let (sin_a, cos_a) = region.angle.sin_cos();

    // For angle ≈ 0, use fast axis-aligned crop
    if region.angle.abs() < 0.001 {
        let px = ((cx_px - out_w as f32 / 2.0).round() as u32).min(img_w.saturating_sub(out_w));
        let py = ((cy_px - out_h as f32 / 2.0).round() as u32).min(img_h.saturating_sub(out_h));
        return img.crop_imm(px, py, out_w.min(img_w - px), out_h.min(img_h - py));
    }

    // Use 16-bit path if source is 16-bit
    match img {
        image::DynamicImage::ImageRgb16(src) => {
            let mut out = image::ImageBuffer::<image::Rgb<u16>, Vec<u16>>::new(out_w, out_h);
            let hw = out_w as f32 / 2.0;
            let hh = out_h as f32 / 2.0;
            for oy in 0..out_h {
                for ox in 0..out_w {
                    let lx = ox as f32 - hw + 0.5;
                    let ly = oy as f32 - hh + 0.5;
                    let sx = cx_px + lx * cos_a - ly * sin_a;
                    let sy = cy_px + lx * sin_a + ly * cos_a;
                    let pixel = bilinear_sample_rgb16(src, sx, sy);
                    out.put_pixel(ox, oy, pixel);
                }
            }
            image::DynamicImage::ImageRgb16(out)
        }
        _ => {
            let src = img.to_rgb8();
            let mut out = image::ImageBuffer::<image::Rgb<u8>, Vec<u8>>::new(out_w, out_h);
            let hw = out_w as f32 / 2.0;
            let hh = out_h as f32 / 2.0;
            for oy in 0..out_h {
                for ox in 0..out_w {
                    let lx = ox as f32 - hw + 0.5;
                    let ly = oy as f32 - hh + 0.5;
                    let sx = cx_px + lx * cos_a - ly * sin_a;
                    let sy = cy_px + lx * sin_a + ly * cos_a;
                    let pixel = bilinear_sample_rgb8(&src, sx, sy);
                    out.put_pixel(ox, oy, pixel);
                }
            }
            image::DynamicImage::ImageRgb8(out)
        }
    }
}

/// 16 位 RGB 图像的双线性插值采样
pub(super) fn bilinear_sample_rgb16(
    img: &image::ImageBuffer<image::Rgb<u16>, Vec<u16>>,
    x: f32,
    y: f32,
) -> image::Rgb<u16> {
    let w = img.width() as f32;
    let h = img.height() as f32;
    if x < 0.0 || y < 0.0 || x >= w || y >= h {
        return image::Rgb([0, 0, 0]);
    }
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(img.width() - 1);
    let y1 = (y0 + 1).min(img.height() - 1);
    let fx = x - x.floor();
    let fy = y - y.floor();

    let p00 = img.get_pixel(x0, y0).0;
    let p10 = img.get_pixel(x1, y0).0;
    let p01 = img.get_pixel(x0, y1).0;
    let p11 = img.get_pixel(x1, y1).0;

    let mut out = [0u16; 3];
    for c in 0..3 {
        let v = p00[c] as f32 * (1.0 - fx) * (1.0 - fy)
            + p10[c] as f32 * fx * (1.0 - fy)
            + p01[c] as f32 * (1.0 - fx) * fy
            + p11[c] as f32 * fx * fy;
        out[c] = v.round().clamp(0.0, 65535.0) as u16;
    }
    image::Rgb(out)
}

/// 8 位 RGB 图像的双线性插值采样
pub(super) fn bilinear_sample_rgb8(
    img: &image::ImageBuffer<image::Rgb<u8>, Vec<u8>>,
    x: f32,
    y: f32,
) -> image::Rgb<u8> {
    let w = img.width() as f32;
    let h = img.height() as f32;
    if x < 0.0 || y < 0.0 || x >= w || y >= h {
        return image::Rgb([0, 0, 0]);
    }
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(img.width() - 1);
    let y1 = (y0 + 1).min(img.height() - 1);
    let fx = x - x.floor();
    let fy = y - y.floor();

    let p00 = img.get_pixel(x0, y0).0;
    let p10 = img.get_pixel(x1, y0).0;
    let p01 = img.get_pixel(x0, y1).0;
    let p11 = img.get_pixel(x1, y1).0;

    let mut out = [0u8; 3];
    for c in 0..3 {
        let v = p00[c] as f32 * (1.0 - fx) * (1.0 - fy)
            + p10[c] as f32 * fx * (1.0 - fy)
            + p01[c] as f32 * (1.0 - fx) * fy
            + p11[c] as f32 * fx * fy;
        out[c] = v.round().clamp(0.0, 255.0) as u8;
    }
    image::Rgb(out)
}

/// Exercise file selection and the actual unedited GUI state, without a
/// display or file picker. Keep private inputs and all output outside git.
#[cfg(all(test, windows))]
#[test]
#[ignore = "requires FFF_VIEWER_FIXTURES and a new FFF_VIEWER_OUTPUT directory"]
fn export_viewer_fixtures() {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    let root = PathBuf::from(std::env::var_os("FFF_VIEWER_FIXTURES").expect("fixture directory"));
    let out = PathBuf::from(std::env::var_os("FFF_VIEWER_OUTPUT").expect("new output directory"));
    assert!(root.is_absolute() && root.is_dir() && out.is_absolute());
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = FffViewerApp::new(&cc, Some(root.join("fixture.fff")), Default::default());
    assert!(!app.fff_files.is_empty());
    std::fs::create_dir(&out).expect("output directory must be new");
    for (i, src) in app.fff_files.clone().iter().enumerate() {
        assert_eq!(
            src.parent(),
            Some(root.as_path()),
            "use a flat fixture directory"
        );
        app.select_file(i, &ctx);
        let until = Instant::now() + Duration::from_secs(90);
        while app.detail.is_none() {
            app.poll_background_results(&ctx);
            assert!(app.error_msg.is_none(), "{:?}", app.error_msg);
            assert!(Instant::now() < until, "timed out loading fixture {i}");
            std::thread::sleep(Duration::from_millis(10));
        }
        if let Ok(view) = std::env::var("FFF_VIEWER_VIEWPORT") {
            let (w, h) = view.split_once('x').expect("viewport WIDTHxHEIGHT in device pixels");
            app.refresh_display_scale(egui::vec2(w.parse().unwrap(), h.parse().unwrap()), &ctx);
        }
        let detail = app.detail.as_ref().unwrap();
        assert_eq!(&detail.path, src);
        let texture = detail.texture.as_ref().unwrap();
        // Inspect the actual egui upload, including display quantization.
        let frame = ctx.run(Default::default(), |_| {});
        let (_, upload) = frame.textures_delta.set.iter().rev()
            .find(|(id, _)| *id == texture.id()).expect("preview texture upload");
        assert!(upload.pos.is_none());
        let egui::ImageData::Color(pixels) = &upload.image else { panic!("expected color image") };
        assert_eq!(pixels.size, texture.size());
        if let Some(dir) = std::env::var_os("FFF_VIEWER_REFERENCE_RGB") {
            let [w, h] = pixels.size;
            let name = src.file_name().unwrap();
            let path = PathBuf::from(dir).join(name).with_extension(format!("{w}x{h}.rgb"));
            let expected = std::fs::read(path).expect("missing display RGB at this size");
            assert_eq!(expected.len(), 3 * pixels.pixels.len());
            let mut different = 0;
            let mut max_abs = 0;
            for (p, q) in pixels.pixels.iter().zip(expected.chunks_exact(3)) {
                let rgb = [p.r(), p.g(), p.b()];
                if rgb != q {
                    different += 1;
                    for (a, b) in rgb.iter().zip(q) {
                        max_abs = max_abs.max(a.abs_diff(*b));
                    }
                }
            }
            eprintln!("preview {i} {w}x{h} different_pixels={different} max_abs={max_abs}");
            assert_eq!(different, 0);
        }
        assert!(app.follow_flex_output && app.use_embedded_correction);
        let history = detail.edit_history.as_ref().expect("embedded settings");
        assert_eq!(app.embedded_correction_index, Some(history.current_index));
        let pipeline = app.build_export_pipeline();
        assert!(pipeline.correction.is_some());
        let dst = out.join(src.file_name().unwrap()).with_extension("tif");
        FffViewerApp::export_impl(src, &dst, &pipeline, true, &mut Default::default())
            .expect("viewer TIFF export");
    }
}

/// Use an independent, neutral RGB target. Exercise edits through the same
/// texture upload and full-resolution TIFF writer as the desktop UI.
/// No save_sidecar is called and the output directory must be new.
#[cfg(all(test, windows))]
#[test]
#[ignore = "requires FFF_VIEWER_CHART and a new FFF_VIEWER_OUTPUT directory"]
fn studio_adjustment_pixels() {
    use std::{
        path::PathBuf,
        time::{Duration, Instant},
    };
    let src = PathBuf::from(std::env::var_os("FFF_VIEWER_CHART").unwrap());
    let out = PathBuf::from(std::env::var_os("FFF_VIEWER_OUTPUT").unwrap());
    assert!(src.is_absolute() && src.is_file() && out.is_absolute());
    std::fs::create_dir(&out).unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = FffViewerApp::new(&cc, Some(src.clone()), Default::default());
    let until = Instant::now() + Duration::from_secs(90);
    while app.detail.is_none() {
        app.poll_background_results(&ctx);
        assert!(app.error_msg.is_none() && Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
    let render = |app: &mut FffViewerApp, label: &str| {
        app.rebuild_texture_from_base(&ctx);
        let tex = app.detail.as_ref().unwrap().texture.as_ref().unwrap().id();
        let frame = ctx.run(Default::default(), |_| {});
        let (_, upload) = frame
            .textures_delta
            .set
            .iter()
            .rev()
            .find(|(id, _)| *id == tex)
            .unwrap();
        let egui::ImageData::Color(rgb) = &upload.image else {
            panic!("missing texture")
        };
        let dst = out.join(format!("{label}.tif"));
        FffViewerApp::export_impl(
            &src,
            &dst,
            &app.build_export_pipeline(),
            true,
            &mut Default::default(),
        )
        .unwrap();
        (rgb.clone(), image::open(dst).unwrap().into_rgb16())
    };
    // Render the real workspace at the minimum and nominal viewport sizes.
    // Switching tools alone must not modify the loaded document.
    let initial = app.snapshot();
    for size in [egui::vec2(900., 590.), egui::vec2(1400., 900.)] {
        for lang in [
            fff_viewer::i18n::Language::Chinese,
            fff_viewer::i18n::Language::English,
        ] {
            app.language = lang;
            for tool in 0..10 {
                app.info_panel = match tool {
                    4 => InfoPanel::ColorProfile,
                    5 => InfoPanel::Split,
                    6 => InfoPanel::Metadata,
                    7 => InfoPanel::AllTags,
                    8 => InfoPanel::EditHistory,
                    9 => InfoPanel::Settings,
                    _ => InfoPanel::ColorAdjust,
                };
                app.studio.edit.page = tool.min(3);
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                };
                let frame = ctx.run(input, |ctx| app.render_studio(ctx));
                assert!(!frame.shapes.is_empty());
                assert!(app.snapshot() == initial, "passive change on page {tool}");
            }
        }
    }
    eprintln!("40 workspace frames rendered without changing settings");
    let baseline = render(&mut app, "base");
    for i in 0..=63 {
        app.manual_adjust = app.baseline_adjust.clone();
        app.curve_points = app.baseline_curve_points.clone();
        let a = &mut app.manual_adjust;
        let name = match i {
            0..=6 => {
                a.apply_curves = true;
                app.curve_points[i] = vec![(0, 0, 1), (112, 176, 1), (255, 255, 1)];
                format!("curve-{i}")
            }
            7 => {
                a.apply_brightness = true;
                a.brightness = 36.;
                "brightness".into()
            }
            8 => {
                a.apply_contrast = true;
                a.contrast = 45.;
                "contrast".into()
            }
            9 => {
                a.apply_shadow_depth = true;
                a.lightness = 38.;
                "depth".into()
            }
            10 => {
                a.exposure = 0.7;
                "exposure".into()
            }
            11 => {
                a.midtone = 1.5;
                "midtone".into()
            }
            12 => {
                a.highlights = 43.;
                "highlights".into()
            }
            13 => {
                a.shadows = 43.;
                "shadows".into()
            }
            14 => {
                a.apply_saturation = true;
                a.saturation = 52.;
                "saturation".into()
            }
            15 => {
                a.color_temperature = 52.;
                "temperature".into()
            }
            16 => {
                a.tint = 46.;
                "tint".into()
            }
            17 => {
                a.r_shift = 25.;
                a.b_shift = -18.;
                "balance".into()
            }
            18 => {
                a.apply_color_corr = true;
                a.color_corr[8] = 43;
                "mix".into()
            }
            19 => {
                a.apply_levels = true;
                a.levels_black[1] = 52.;
                "black".into()
            }
            20 => {
                a.apply_levels = true;
                a.levels_white[3] = 184.;
                "white".into()
            }
            21 => {
                a.apply_levels = true;
                a.levels_gamma[0] = 0.43;
                "gamma".into()
            }
            22 => {
                a.apply_levels = true;
                a.levels_gamma[1] = 0.7;
                "gray".into()
            }
            23 => {
                a.apply_levels = true;
                a.output_shadow[2] = 56.;
                a.output_highlight[3] = 221.;
                "output".into()
            }
            24 => {
                a.apply_usm = true;
                a.usm_radius = 18;
                a.usm_amount = 210;
                "usm".into()
            }
            25 => {
                a.apply_dust = true;
                a.dust_level = 93;
                "dust".into()
            }
            26 => {
                a.film_type = 1;
                "negative".into()
            }
            27 => {
                a.film_type = 2;
                "monochrome".into()
            }
            _ => {
                a.apply_color_corr = true;
                a.color_corr[i - 28] = 42;
                format!("selective-{}", i - 28)
            }
        };
        let (screen, export) = render(&mut app, &name);
        let preview_changes = screen
            .pixels
            .iter()
            .zip(&baseline.0.pixels)
            .filter(|(a, b)| a != b)
            .count();
        let export_changes = export
            .pixels()
            .zip(baseline.1.pixels())
            .filter(|(a, b)| a != b)
            .count();
        eprintln!("{name}   preview={preview_changes}   export={export_changes}");
        assert!(
            preview_changes > 0 && export_changes > 0,
            "{name} had no visible effect"
        );
    }
    for mode in 0..=5 {
        app.manual_adjust = app.baseline_adjust.clone();
        app.curve_points = app.baseline_curve_points.clone();
        app.manual_adjust.flex_mode = mode;
        app.manual_adjust.flex_convert = false;
        app.manual_adjust.flex_embed = false;
        app.manual_adjust.flex_threshold = 87;
        let pipeline = app.build_export_pipeline();
        let corr = pipeline.correction.as_ref().unwrap();
        assert_eq!(
            (corr.mode, corr.threshold, corr.convert, corr.embed_profile),
            (mode, 87, false, false)
        );
        let dst = out.join(format!("mode-{mode}.tif"));
        FffViewerApp::export_impl(&src, &dst, &pipeline, true, &mut Default::default()).unwrap();
        assert!(dst.metadata().unwrap().len() > 0);
    }
}
