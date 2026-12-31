//! 信息面板模块
//!
//! 实现右侧所有信息面板的渲染：元数据、编辑历史、标签浏览、
//! 色彩调整、ICC 色彩配置、分割导出和应用设置面板。

use super::types::*;
use super::helpers::*;

use eframe::egui;
use std::collections::HashSet;

use fff_viewer::color::{self, SettingsPreset, TargetColorSpace};
use fff_viewer::config;
use fff_viewer::flexcolor;
use fff_viewer::i18n::{self, Language};
use fff_viewer::sidecar::{self, SidecarAdjustOverrides, SidecarConfig, SidecarRegion as SidecarRegionData};

// ─── 校正参数 ─────────────────────────────────────────────────────────────────

impl FffViewerApp {
    /// 从 correction 的 shadow/highlight/gray 加载色阶手柄值。
    /// shadow/highlight 值始终在后处理空间（对负片已是反转后的值）。
    /// FlexColor 模式：Master shadow = min(R,G,B)，Master highlight = max(R,G,B)。
    fn load_levels_from_correction(
        adj: &mut color::ManualAdjust,
        corr: &flexcolor::ImageCorrection,
    ) {
        // 先加载 per-channel (R=1, G=2, B=3) shadow/highlight
        for i in 0..4 {
            adj.levels_black[i] = (corr.shadow[i] as f32 / 16383.0 * 255.0).clamp(0.0, 255.0);
            adj.levels_white[i] = (corr.highlight[i] as f32 / 16383.0 * 255.0).clamp(0.0, 255.0);
        }
        // Preserve the legacy sidecar offset. The scanner UI adds 1 to display the actual Gamma.
        adj.levels_gamma[0] = ((corr.gamma as f32) - 1.0).clamp(-0.99, 9.00);
        for i in 1..4 {
            adj.levels_gamma[i] = (corr.gray[i] as f32 / 128.).clamp(0.01, 3.);
        }
        // Master shadow/highlight 从 per-channel 派生（仅用于 UI 显示，不参与图像计算）
        adj.levels_black[0] = adj.levels_black[1].min(adj.levels_black[2]).min(adj.levels_black[3]);
        adj.levels_white[0] = adj.levels_white[1].max(adj.levels_white[2]).max(adj.levels_white[3]);
        // 输出色阶 (DotColor) — per-channel
        if corr.dot_color.len() >= 14 {
            // DotColor 格式: [0-6]=shadow(R,G,B,...), [7-13]=highlight(R,G,B,...)
            // 每组只有前三个通道有效，对应 R、G、B
            adj.output_shadow[1] = corr.dot_color[0] as f32;  // R
            adj.output_shadow[2] = corr.dot_color[1] as f32;  // G
            adj.output_shadow[3] = corr.dot_color[2] as f32;  // B
            adj.output_shadow[0] = adj.output_shadow[1].min(adj.output_shadow[2]).min(adj.output_shadow[3]);
            adj.output_highlight[1] = corr.dot_color[7] as f32;   // R
            adj.output_highlight[2] = corr.dot_color[8] as f32;   // G
            adj.output_highlight[3] = corr.dot_color[9] as f32;   // B
            adj.output_highlight[0] = adj.output_highlight[1].max(adj.output_highlight[2]).max(adj.output_highlight[3]);
        }
    }

    pub(super) fn selected_correction(&self) -> Option<flexcolor::ImageCorrection> {
        if self.use_embedded_correction {
            let emb_idx = self.embedded_correction_index;
            self.detail.as_ref().and_then(|d| {
                d.edit_history.as_ref().and_then(|h| {
                    if h.settings.is_empty() {
                        None
                    } else {
                        let idx = emb_idx.unwrap_or(h.current_index.min(h.settings.len() - 1));
                        h.settings.get(idx).map(|s| s.correction.clone())
                    }
                })
            })
        } else {
            self.selected_preset.and_then(|idx| {
                self.available_presets.get(idx).and_then(|p| {
                    std::fs::read_to_string(&p.path)
                        .ok()
                        .and_then(|xml| flexcolor::parse_settings_xml(&xml))
                })
            })
        }
    }

    fn histogram_boundary_14bit(v: f32) -> i64 {
        ((v.clamp(0.0, 255.0) / 255.0) * 16383.0).round() as i64
    }

    pub(super) fn effective_correction(&self) -> Option<flexcolor::ImageCorrection> {
        let mut corr = self.selected_correction()?;

        let adj = &self.manual_adjust;
        let base = &self.baseline_adjust;
        if adj == base && self.curve_points == self.baseline_curve_points {
            return Some(corr);
        }
        if adj.film_type != corr.film_type {
            if adj.film_type == 2 {
                corr.mode = 5;
            } else if corr.film_type == 2 {
                corr.mode = 1;
            }
        }
        if (0..=5).contains(&adj.flex_mode) {
            corr.mode = adj.flex_mode;
        }
        corr.threshold = adj.flex_threshold;
        corr.convert = adj.flex_convert;
        corr.embed_profile = adj.flex_embed;
        if adj.black_end != base.black_end || adj.white_end != base.white_end {
            if corr.end_points.len() < 2 { corr.end_points.resize(2, 1); }
            corr.end_points[..2].copy_from_slice(&[adj.black_end, adj.white_end]);
        }
        corr.apply_usm = adj.apply_usm;
        corr.usm_radius = adj.usm_radius;
        corr.usm_amount = adj.usm_amount;
        corr.usm_dark_limit = adj.usm_dark_limit;
        corr.usm_noise_limit = adj.usm_noise_limit;
        corr.usm_col_factor = adj.usm_col_factor.to_vec();
        corr.enhanced_shadow = adj.enhanced_shadow;
        corr.apply_dust = adj.apply_dust;
        corr.dust_level = adj.dust_level;
        corr.apply_cn_filter = adj.apply_cn_filter;
        corr.color_noise_radius = adj.color_noise_radius;
        corr.noise_filter_bias = adj.noise_filter_bias;
        corr.film_type = self.manual_adjust.film_type;
        corr.film_curve = self.manual_adjust.film_curve;
        corr.apply_histogram = self.manual_adjust.apply_levels;
        corr.apply_curves = self.manual_adjust.apply_curves;
        corr.apply_cc = self.manual_adjust.apply_saturation || self.manual_adjust.apply_color_corr;
        corr.apply_sliders = self.manual_adjust.apply_contrast
            || self.manual_adjust.apply_brightness
            || (self.manual_adjust.apply_shadow_depth && self.manual_adjust.lightness > 0.0);

        if adj.levels_gamma[0] != base.levels_gamma[0] {
            corr.gamma = (adj.levels_gamma[0] + 1.).clamp(0.01, 10.) as f64;
        }
        corr.contrast = if self.manual_adjust.apply_contrast {
            self.manual_adjust.contrast.round() as i64
        } else {
            0
        };
        corr.brightness = if self.manual_adjust.apply_brightness {
            self.manual_adjust.brightness.round() as i64
        } else {
            0
        };
        corr.lightness = if self.manual_adjust.apply_shadow_depth && self.manual_adjust.lightness > 0.0 {
            self.manual_adjust.lightness.round() as i64
        } else {
            0
        };
        corr.saturation = if self.manual_adjust.apply_saturation {
            self.manual_adjust.saturation.round() as i64
        } else {
            0
        };
        corr.color_temperature = if self.manual_adjust.apply_color_temp {
            self.manual_adjust.color_temperature.round() as i64
        } else {
            0
        };
        corr.tint = if self.manual_adjust.apply_color_temp {
            self.manual_adjust.tint.round() as i64
        } else {
            0
        };
        corr.ev = if self.manual_adjust.apply_exposure {
            2.0_f64.powf(self.manual_adjust.exposure as f64)
        } else {
            1.0
        };
        corr.color_corr = if adj.apply_color_corr {
            adj.color_corr.to_vec()
        } else {
            vec![0; 36]
        };
        corr.gradations = self.curve_points.clone();

        for ch in 0..4 {
            if adj.levels_black[ch] != base.levels_black[ch] {
                corr.shadow[ch] = Self::histogram_boundary_14bit(adj.levels_black[ch]);
            }
            if adj.levels_white[ch] != base.levels_white[ch] {
                corr.highlight[ch] = Self::histogram_boundary_14bit(adj.levels_white[ch]);
            }
            if ch > 0 && adj.levels_gamma[ch] != base.levels_gamma[ch] {
                corr.gray[ch] = (adj.levels_gamma[ch] * 128.).round().clamp(1., 255.) as i64;
            }
        }

        if corr.dot_color.len() < 14 {
            corr.dot_color = vec![0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255];
        }
        corr.dot_color[0] = self.manual_adjust.output_shadow[1].round() as i64;
        corr.dot_color[1] = self.manual_adjust.output_shadow[2].round() as i64;
        corr.dot_color[2] = self.manual_adjust.output_shadow[3].round() as i64;
        corr.dot_color[7] = self.manual_adjust.output_highlight[1].round() as i64;
        corr.dot_color[8] = self.manual_adjust.output_highlight[2].round() as i64;
        corr.dot_color[9] = self.manual_adjust.output_highlight[3].round() as i64;

        Some(corr)
    }

    pub(super) fn residual_display_adjust(&self) -> color::ManualAdjust {
        let mut adj = self.manual_adjust.clone();
        // Only apply viewer overrides. Embedded camera metadata in a scanner
        // document does not supply another exposure or color transform.
        let base = &self.baseline_adjust;
        if base.exposure == adj.exposure {
            adj.apply_exposure = false;
        }
        if base.tint == adj.tint && base.color_temperature == adj.color_temperature {
            adj.apply_color_temp = false;
        }
        adj.apply_levels = false;
        adj.apply_film_curve = false;
        adj.apply_curves = false;
        adj.apply_contrast = false;
        adj.apply_brightness = false;
        adj.apply_saturation = false;
        adj.apply_color_corr = false;
        adj.apply_shadow_depth = adj.apply_shadow_depth && adj.lightness < 0.0;
        adj.apply_usm = false;
        adj
    }

    /// 渲染元数据面板：显示选中文件的关键 TIFF/EXIF 元数据
    pub(super) fn render_metadata_panel(&mut self, ui: &mut egui::Ui) {
        let s = self.s();

        if let Some(detail) = &self.detail {
            ui.label(
                egui::RichText::new(
                    detail
                        .path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default(),
                )
                .strong()
                .color(ui.visuals().hyperlink_color),
            );
            ui.add_space(4.0);

            egui::ScrollArea::vertical()
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    for (key, value) in &detail.metadata {
                        ui.colored_label(super::studio::MUTED, key);
                        ui.add(egui::Label::new(egui::RichText::new(value).monospace()).wrap());
                        ui.separator();
                    }
                });
        } else {
            ui.label(s.select_file_metadata);
        }
    }

    /// 渲染编辑历史面板：展示 FlexColor 的编辑设置记录
    pub(super) fn render_edit_history_panel(&mut self, ui: &mut egui::Ui) {
        let s = self.s();

        let history = match &self.detail {
            Some(detail) => match &detail.edit_history {
                Some(h) => h.clone(),
                None => {
                    ui.label(s.no_edit_history);
                    return;
                }
            },
            None => {
                ui.label(s.select_file_history);
                return;
            }
        };

        let s = self.s();
        ui.label(
            egui::RichText::new(format!(
                "{} {} #{}",
                history.settings.len(),
                s.settings_count,
                history.current_index
            ))
            .small()
            .color(ui.visuals().weak_text_color()),
        );
        ui.add_space(4.0);

        let lang = self.language;
        egui::ScrollArea::vertical()
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                for (idx, setting) in history.settings.iter().enumerate() {
                    let is_current = idx == history.current_index;
                    let is_expanded = self.expanded_setting == Some(idx);

                    let header_text = format!(
                        "{}{}  \"{}\"",
                        if is_current { "▶ " } else { "   " },
                        idx,
                        setting.name
                    );

                    let header = ui.add(
                        egui::Label::new(
                            egui::RichText::new(&header_text)
                                .strong()
                                .size(14.0)
                                .color(if is_current {
                                    ui.visuals().hyperlink_color
                                } else {
                                    ui.visuals().text_color()
                                }),
                        )
                        .sense(egui::Sense::click()),
                    );

                    if header.clicked() {
                        self.expanded_setting = if is_expanded { None } else { Some(idx) };
                    }

                    let s = i18n::strings(lang);
                    ui.indent(format!("setting_basic_{}", idx), |ui| {
                        ui.label(
                            egui::RichText::new(format!("{}: {}", s.created, setting.created))
                                .small()
                                .color(ui.visuals().weak_text_color()),
                        );
                        if setting.modified.is_valid() {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{}: {}",
                                    s.modified, setting.modified
                                ))
                                .small()
                                .color(ui.visuals().weak_text_color()),
                            );
                        }

                        let c = &setting.correction;
                        ui.horizontal_wrapped(|ui| {
                            Self::param_chip(ui, "γ", &format!("{}", c.gamma), c.gamma != 2.0);
                            Self::param_chip(ui, "EV", &format!("{}", c.ev), c.ev != 1.0);
                            Self::param_chip(
                                ui,
                                s.contrast,
                                &format!("{}", c.contrast),
                                c.contrast != 0,
                            );
                            Self::param_chip(
                                ui,
                                s.brightness,
                                &format!("{}", c.brightness),
                                c.brightness != 0,
                            );
                            Self::param_chip(
                                ui,
                                s.saturation,
                                &format!("{}", c.saturation),
                                c.saturation != 0,
                            );
                        });
                    });

                    if is_expanded {
                        ui.indent(format!("setting_detail_{}", idx), |ui| {
                            ui.add_space(4.0);
                            Self::render_correction_details(ui, &setting.correction, lang);
                        });
                    }

                    ui.add_space(8.0);
                    if idx + 1 < history.settings.len() {
                        ui.separator();
                    }
                }
            });
    }

    /// 渲染所有标签面板：可搜索过滤的完整 TIFF/IFD 标签表
    pub(super) fn render_all_tags_panel(&mut self, ui: &mut egui::Ui) {
        let s = self.s();
        ui.horizontal(|ui| {
            ui.label(s.filter);
            ui.text_edit_singleline(&mut self.tag_filter);
        });
        ui.separator();

        let Some(detail) = &self.detail else {
            ui.label(s.select_file_tags);
            return;
        };

        let filter = self.tag_filter.to_lowercase();
        egui::ScrollArea::vertical().id_salt("tags").show(ui, |ui| {
            for (ifd, hex, name, value) in &detail.all_tags {
                if !filter.is_empty() && ![ifd, hex, name, value].iter()
                    .any(|v| v.to_lowercase().contains(&filter)) {
                    continue;
                }
                ui.horizontal(|ui| {
                    ui.colored_label(super::studio::TEAL, hex);
                    ui.add(egui::Label::new(name).truncate()).on_hover_text(ifd);
                });
                ui.add(egui::Label::new(egui::RichText::new(value).monospace()
                    .color(super::studio::MUTED)).truncate()).on_hover_text(value);
                ui.separator();
            }
        });
    }

    pub(super) fn render_color_profile_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let s = self.s();
        let l = super::studio::Labels(self.language);
        ui.strong(l.t("色彩管理", "Color management"));
        ui.separator();
        let mut profile_changed = false;

        // ── Input Profile ──
        ui.strong(s.input_profile);
        ui.add_space(2.0);

        let has_embedded_icc = self
            .detail
            .as_ref()
            .and_then(|d| d.embedded_icc.as_ref())
            .map(|d| !d.is_empty())
            .unwrap_or(false);

        let profile_names: Vec<String> = self
            .available_profiles
            .iter()
            .map(|p| format!("{} ({})", p.name, p.color_space))
            .collect();

        // 当前选中标签：内嵌 ICC、外部配置文件或无
        let current_label = if self.use_embedded_icc && has_embedded_icc {
            format!("· {}", s.use_embedded_icc)
        } else {
            self.selected_input_profile
                .and_then(|i| profile_names.get(i))
                .cloned()
                .unwrap_or_else(|| "—".to_string())
        };

        egui::ComboBox::from_id_salt("input_profile_combo")
            .selected_text(&current_label)
            .width(ui.available_width() - 16.0)
            .show_ui(ui, |ui| {
                // "— None —" 选项
                let is_none = !self.use_embedded_icc && self.selected_input_profile.is_none();
                if ui.selectable_label(is_none, "— None —").clicked() && !is_none {
                    self.selected_input_profile = None;
                    self.use_embedded_icc = false;
                    self.color_status = None;
                    profile_changed = true;
                }
                // · 内嵌 ICC 选项（仅当文件有内嵌 ICC 时显示）
                if has_embedded_icc {
                    if ui.selectable_label(
                        self.use_embedded_icc,
                        format!("· {}", s.use_embedded_icc),
                    ).clicked() && !self.use_embedded_icc {
                        self.use_embedded_icc = true;
                        self.selected_input_profile = None;
                        self.color_status = None;
                        profile_changed = true;
                    }
                }
                // 外部 ICC 配置文件
                for (i, name) in profile_names.iter().enumerate() {
                    let cs = &self.available_profiles[i].color_space;
                    let is_rgb = cs == "RGB" || cs == "RGB ";
                    ui.add_enabled_ui(is_rgb, |ui| {
                        let label = if is_rgb {
                            name.clone()
                        } else {
                            format!("{} ⛔", name)
                        };
                        let is_selected = !self.use_embedded_icc
                            && self.selected_input_profile == Some(i);
                        if ui.selectable_label(is_selected, label).clicked() && !is_selected {
                            self.selected_input_profile = Some(i);
                            self.use_embedded_icc = false;
                            self.color_status = None;
                            profile_changed = true;
                        }
                    });
                }
            });

        // 显示选中的 ICC 配置详情（内嵌或外部）
        {
            let icc_detail = if self.use_embedded_icc {
                self.detail.as_ref()
                    .and_then(|d| d.embedded_icc.as_ref())
                    .and_then(|bytes| color::parse_icc_detail(bytes))
            } else if let Some(idx) = self.selected_input_profile {
                self.available_profiles.get(idx)
                    .and_then(|p| std::fs::read(&p.path).ok())
                    .and_then(|bytes| color::parse_icc_detail(&bytes))
            } else {
                None
            };

            if let Some(detail) = icc_detail {
                egui::CollapsingHeader::new(
                    egui::RichText::new(if detail.description.is_empty() {
                        format!("ℹ ICC ({} {})", detail.color_space, detail.device_class_name)
                    } else {
                        format!("ℹ {}", detail.description)
                    }).small()
                )
                .id_salt("input_icc_detail")
                .show(ui, |ui| {
                    egui::Grid::new("input_icc_grid")
                        .num_columns(2)
                        .spacing([8.0, 2.0])
                        .show(ui, |ui| {
                            let row = |ui: &mut egui::Ui, label: &str, value: &str| {
                                ui.label(egui::RichText::new(label).small());
                                ui.label(egui::RichText::new(value).small().monospace());
                                ui.end_row();
                            };
                            if !detail.description.is_empty() {
                                row(ui, s.icc_detail_name, &detail.description);
                            }
                            row(ui, s.icc_detail_version, &detail.version);
                            row(ui, s.icc_detail_class,
                                &format!("{} ({})", detail.device_class_name, detail.device_class));
                            row(ui, s.icc_detail_color_space, &detail.color_space);
                            row(ui, s.icc_detail_pcs, &detail.pcs);
                            row(ui, s.icc_detail_intent, &detail.rendering_intent);
                            row(ui, s.icc_detail_date, &detail.date_time);
                            if !detail.cmm_type.is_empty() {
                                row(ui, s.icc_detail_cmm, &detail.cmm_type);
                            }
                            row(ui, s.icc_detail_illuminant, &detail.illuminant);
                            row(ui, s.icc_detail_size,
                                &format!("{} bytes", detail.size));
                            row(ui, s.icc_detail_tags, &detail.tag_count.to_string());
                        });

                    if !detail.tags.is_empty() {
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new(
                            detail.tags.iter()
                                .map(|(sig, _, sz)| format!("{sig}({sz})"))
                                .collect::<Vec<_>>()
                                .join("  ")
                        ).small().weak());
                    }
                });
            }
        }

        ui.add_space(12.0);
        ui.separator();
        ui.add_space(4.0);

        let input_changed = profile_changed;
        profile_changed = false;
        // ── Target Color Space ──
        ui.strong(s.target_color_space);
        ui.add_space(2.0);

        if input_changed {
            self.follow_flex_output = false;
        }
        let old_target = self.target_color_space;
        let old_follow = self.follow_flex_output;
        if self.selected_correction().is_some() {
            ui.checkbox(
                &mut self.follow_flex_output,
                l.t("使用 FlexColor 输出设置", "Use FlexColor output settings"),
            );
        }
        if self.follow_flex_output && self.selected_correction().is_some() {
            self.output_controls(ui, ctx, l);
        } else {
            let current_target_label = self.target_color_space.label();
            egui::ComboBox::from_id_salt("target_colorspace_combo")
                .selected_text(current_target_label)
                .width(ui.available_width() - 16.0)
                .show_ui(ui, |ui| {
                    for &space in TargetColorSpace::ALL {
                        if ui
                            .selectable_value(&mut self.target_color_space, space, space.label())
                            .clicked()
                        {
                            self.color_status = None;
                        }
                    }
                });
        }
        if self.target_color_space != old_target {
            self.follow_flex_output = false;
        }

        ui.add_space(12.0);
        ui.separator();
        ui.add_space(4.0);

        // ── Settings Preset ──
        ui.strong(s.settings_preset);
        ui.add_space(2.0);

        // 收集内嵌编辑历史条目
        let embedded_entries: Vec<(usize, String)> = self.detail.as_ref()
            .and_then(|d| d.edit_history.as_ref())
            .map(|h| {
                h.settings.iter().enumerate().map(|(i, setting)| {
                    let label = if setting.name.is_empty() {
                        format!("· #{}", i)
                    } else {
                        format!("· {}", setting.name)
                    };
                    (i, label)
                }).collect()
            })
            .unwrap_or_default();

        // Category filter
        let categories: Vec<String> = {
            let mut cats: Vec<String> = self
                .available_presets
                .iter()
                .map(|p| p.category.clone())
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            cats.sort();
            cats
        };

        if !categories.is_empty() {
            egui::ComboBox::from_id_salt("preset_category_combo")
                .selected_text(if self.preset_category_filter.is_empty() {
                    s.category_all
                } else {
                    &self.preset_category_filter
                })
                .width(ui.available_width() - 16.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(self.preset_category_filter.is_empty(), s.category_all)
                        .clicked()
                    {
                        self.preset_category_filter.clear();
                    }
                    for cat in &categories {
                        let label = if cat.is_empty() { "Standard" } else { cat.as_str() };
                        if ui
                            .selectable_label(self.preset_category_filter == *cat, label)
                            .clicked()
                        {
                            self.preset_category_filter = cat.clone();
                        }
                    }
                });

            ui.add_space(4.0);
        }

        // Filtered presets
        let filtered_presets: Vec<(usize, &SettingsPreset)> = self
            .available_presets
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                self.preset_category_filter.is_empty()
                    || p.category == self.preset_category_filter
            })
            .collect();

        // 当前选中标签
        let preset_label = if self.use_embedded_correction {
            self.embedded_correction_index
                .and_then(|idx| embedded_entries.iter().find(|(i, _)| *i == idx))
                .map(|(_, label)| label.clone())
                .unwrap_or_else(|| format!("· #{}", self.embedded_correction_index.unwrap_or(0)))
        } else {
            self.selected_preset
                .and_then(|i| self.available_presets.get(i))
                .map(|p| p.name.clone())
                .unwrap_or_else(|| "—".to_string())
        };

        egui::ComboBox::from_id_salt("preset_combo")
            .selected_text(&preset_label)
            .width(ui.available_width() - 16.0)
            .show_ui(ui, |ui| {
                // "— None —" 选项
                let is_none = !self.use_embedded_correction && self.selected_preset.is_none();
                if ui.selectable_label(is_none, "— None —").clicked() && !is_none {
                    self.selected_preset = None;
                    self.use_embedded_correction = false;
                    self.embedded_correction_index = None;
                    self.color_status = None;
                    profile_changed = true;
                }

                // 内嵌编辑历史条目
                if !embedded_entries.is_empty() {
                    ui.separator();
                    for (idx, label) in &embedded_entries {
                        let is_selected = self.use_embedded_correction
                            && self.embedded_correction_index == Some(*idx);
                        if ui.selectable_label(is_selected, label).clicked() && !is_selected {
                            self.use_embedded_correction = true;
                            self.embedded_correction_index = Some(*idx);
                            self.selected_preset = None;
                            self.color_status = None;
                            profile_changed = true;
                        }
                    }
                    if !filtered_presets.is_empty() {
                        ui.separator();
                    }
                }

                // 外部预设
                for (global_idx, preset) in &filtered_presets {
                    let label = if preset.category.is_empty() {
                        preset.name.clone()
                    } else {
                        format!("{}/{}", preset.category, preset.name)
                    };
                    let is_selected = !self.use_embedded_correction
                        && self.selected_preset == Some(*global_idx);
                    if ui.selectable_label(is_selected, &label).clicked() && !is_selected {
                        self.selected_preset = Some(*global_idx);
                        self.use_embedded_correction = false;
                        self.embedded_correction_index = None;
                        self.color_status = None;
                        profile_changed = true;
                    }
                }
            });

        if profile_changed {
            self.apply_color_profile(ctx);
            self.save_sidecar();
        } else if input_changed || old_target != self.target_color_space || old_follow != self.follow_flex_output {
            // Switching input or output profile keeps all current adjustments.
            if input_changed {
                self.active_icc_data = self.input_profile_bytes();
            }
            self.rebuild_texture_from_base(ctx);
            self.save_sidecar();
        }

        ui.add_space(12.0);
        ui.separator();
        ui.add_space(4.0);

        if ui.button(s.reset_profile).clicked() {
            self.reset_color_profile(ctx);
            self.save_sidecar();
        }

        // Status message
        if let Some(status) = &self.color_status {
            ui.add_space(8.0);
            let is_error = status.starts_with('❌');
            let color = if is_error { egui::Color32::LIGHT_RED } else { super::studio::TEAL };
            ui.label(egui::RichText::new(status).color(color));
        }

        if let Some(correction) = self.effective_correction() {
            ui.separator();
            let title = super::studio::Labels(self.language).t("当前生效参数", "Effective settings");
            ui.collapsing(title, |ui| {
                Self::render_correction_details(ui, &correction, self.language);
            });
        }
    }

    /// 从 sidecar XML 恢复保存的配置到当前状态
    ///
    /// 流程：
    /// 1. 应用 sidecar 的 color 选择（preset/profile/embedded）
    /// 2. 调 `apply_color_profile` 以 preset 值重建 baseline
    /// 3. 将 sidecar `adjust` 里 `Some(...)` 的字段叠加到 `manual_adjust`
    /// 4. 若有曲线 override 也叠加
    /// 5. 重建纹理
    pub(super) fn apply_sidecar(&mut self, config: &SidecarConfig, ctx: &egui::Context) {
        log::info!("Applying sidecar config");
        self.use_embedded_correction = config.use_embedded_correction;
        self.use_embedded_icc = config.use_embedded_icc;
        self.embedded_correction_index = config.embedded_correction_index;
        self.target_color_space = TargetColorSpace::from_str(&config.target_color_space);
        self.follow_flex_output = config.follow_flex_output;

        // Look up profile by name
        self.selected_input_profile = config.input_profile_name.as_ref().and_then(|name| {
            self.available_profiles.iter().position(|p| &p.name == name)
        });

        // Look up preset by name
        self.selected_preset = config.preset_name.as_ref().and_then(|name| {
            self.available_presets.iter().position(|p| &p.name == name)
        });

        // Restore split state
        self.split_state.format = FilmFormat::from_str(&config.split_format);
        self.split_state.portrait = config.split_portrait;
        self.split_state.naming_pattern = config.split_naming_pattern.clone();
        self.split_state.regions = config.split_regions.iter().map(|r| {
            SplitRegion { cx: r.cx, cy: r.cy, w: r.w, h: r.h, angle: r.angle }
        }).collect();
        self.split_state.selected = None;
        self.split_state.dragging = None;

        // 先 apply preset/embedded 建立 baseline（会把 preset 值写入 manual_adjust，
        // 并在最后把 manual_adjust 快照为 baseline_adjust）
        let has_profile_selection = self.selected_input_profile.is_some()
            || self.selected_preset.is_some()
            || self.use_embedded_icc
            || self.use_embedded_correction;
        if has_profile_selection {
            self.apply_color_profile(ctx);
        }

        // 叠加 sidecar 的 adjust overrides（仅 Some 字段）
        config.adjust.apply_to(&mut self.manual_adjust);

        // 叠加曲线 override
        if let Some(ref curves) = config.curve_points_override {
            for (dst, src) in self.curve_points.iter_mut().zip(curves) {
                if src.len() >= 2 { *dst = src.clone(); }
            }
        }

        self.histogram_needs_update = true;
        self.rebuild_texture_from_base(ctx);
    }

    /// 将当前状态保存为 sidecar XML 文件（仅写与 baseline 不同的字段）
    pub(super) fn save_sidecar(&mut self) {
        let path = match &self.detail {
            Some(d) => &d.path,
            None => return,
        };

        let input_profile_name = self.selected_input_profile
            .and_then(|i| self.available_profiles.get(i))
            .map(|p| p.name.clone());
        let preset_name = self.selected_preset
            .and_then(|i| self.available_presets.get(i))
            .map(|p| p.name.clone());

        // Adjust 只保存 delta：vs preset/embedded 加载后的 baseline_adjust
        let adjust = SidecarAdjustOverrides::from_diff(
            &self.manual_adjust,
            &self.baseline_adjust,
        );

        // 曲线：任一条 ≠ identity 默认则全量写 7 条（delta 语义）
        let curve_points_override = if self.curve_points != self.baseline_curve_points {
            Some(self.curve_points.clone())
        } else {
            None
        };

        let config = SidecarConfig {
            use_embedded_correction: self.use_embedded_correction,
            use_embedded_icc: self.use_embedded_icc,
            embedded_correction_index: self.embedded_correction_index,
            input_profile_name,
            preset_name,
            target_color_space: self.target_color_space.to_str().to_string(),
            follow_flex_output: self.follow_flex_output,
            split_format: self.split_state.format.to_str().to_string(),
            split_portrait: self.split_state.portrait,
            split_naming_pattern: self.split_state.naming_pattern.clone(),
            split_regions: self.split_state.regions.iter().map(|r| {
                SidecarRegionData { cx: r.cx, cy: r.cy, w: r.w, h: r.h, angle: r.angle }
            }).collect(),
            adjust,
            curve_points_override,
        };

        if let Err(e) = sidecar::save(path, &config) {
            log::error!("Failed to save sidecar: {}", e);
            self.color_status = Some(format!("❌ {} · {e}", super::studio::Labels(self.language)
                .t("调整未能保存到本机", "Could not save local adjustments")));
        } else {
            log::debug!("Saved sidecar: {}", sidecar::sidecar_path(path).display());
        }
    }

    /// 根据嵌入校正的 InputProfile 字段自动选择输入 ICC 配置文件
    pub(super) fn auto_select_input_profile(&mut self) {
        // 1. 优先使用色彩方案中的 InputProfile 名称
        let profile_name = self.detail.as_ref()
            .and_then(|d| d.edit_history.as_ref())
            .and_then(|h| {
                let idx = h.current_index.min(h.settings.len().saturating_sub(1));
                h.settings.get(idx)
            })
            .and_then(|s| s.correction.input_profile_name.clone());

        if let Some(ref name) = profile_name {
            if let Some(pos) = self.available_profiles.iter().position(|p| {
                p.name == *name || p.name == format!("{}.icc", name)
            }) {
                log::info!("Auto-selected input profile: {} (index {})", name, pos);
                self.selected_input_profile = Some(pos);
                return;
            }
            log::info!("InputProfile='{}' not found, trying scanner model match", name);
        }

        // 2. 回退：根据扫描仪型号从 ICC 名称中匹配
        let scanner_model = self.detail.as_ref()
            .and_then(|d| d.metadata.iter().find(|(k, _)| k == "Model").map(|(_, v)| v.clone()));

        if let Some(ref model) = scanner_model {
            // 从型号中提取关键字（如 "Flextight X5" → 搜索 "X5"）
            let model_lower = model.to_lowercase();
            if let Some(pos) = self.available_profiles.iter().position(|p| {
                let name_lower = p.name.to_lowercase();
                // 匹配策略：ICC 名称包含扫描仪型号关键部分
                if model_lower.contains("x5") && name_lower.contains("x5") { return true; }
                if model_lower.contains("x1") && name_lower.contains("x1") { return true; }
                if model_lower.contains("848") && name_lower.contains("848") { return true; }
                if model_lower.contains("949") && name_lower.contains("949") { return true; }
                if model_lower.contains("flextight") && name_lower.contains("flextight") { return true; }
                false
            }) {
                log::info!("Auto-selected input profile by scanner model '{}': {} (index {})",
                    model, self.available_profiles[pos].name, pos);
                self.selected_input_profile = Some(pos);
                return;
            }
            log::warn!("No ICC profile matching scanner model '{}'", model);
        }
    }

    fn input_profile_bytes(&self) -> Option<Vec<u8>> {
        if self.use_embedded_icc {
            self.detail
                .as_ref()
                .and_then(|d| d.embedded_icc.clone())
        } else if let Some(idx) = self.selected_input_profile {
            self.available_profiles
                .get(idx)
                .and_then(|p| std::fs::read(&p.path).ok())
        } else {
            None
        }
    }

    /// 应用色彩配置：先做底片处理（负片反转+色阶），再做 ICC 色彩空间转换
    pub(super) fn apply_color_profile(&mut self, ctx: &egui::Context) {
        let s = self.s();

        self.studio.edit.clear();
        // Determine input ICC data
        let input_icc = self.input_profile_bytes();

        // Load preset correction: either from embedded edit history or from selected preset file
        let preset_correction = self.selected_correction();

        let Some(detail) = &self.detail else {
            return;
        };

        // 第1步：解码原始预览图像
        let display_stride = if self.follow_flex_output && preset_correction.is_some() {
            detail.tiff.export_dimensions()
                .map(|(w,h)| w.max(h).div_ceil(DISPLAY_MAX_DIM).min(w.min(h))).unwrap_or(0)
        } else { 0 };
        let preview = if display_stride > 0 {
            detail.tiff.decode_flex_display(display_stride)
        } else if preset_correction.is_some() {
            detail.tiff.decode_scanner_preview(DISPLAY_MAX_DIM)
        } else {
            detail.tiff.decode_preview_downscaled(DISPLAY_MAX_DIM)
        };
        let preview_img = match preview {
            Some(img) => img,
            None => {
                self.color_status = Some(format!("❌ {}: no preview", s.profile_error));
                return;
            }
        };

        // 保存原始预览（用于切换胶片类型时重新处理）
        let preview_raw = to_rgb16(&preview_img);
        let mut result = preview_img;

        // 第2步：应用胶片处理（负片反转 + B&W 去色）— 在 scanner 空间中进行
        // 始终使用内嵌校正的 highlight 值进行胶片反转和曲线提取，
        // 因为这些值是扫描仪针对该底片基底密度校准的。
        // 外部预设的 highlight/shadow/gray 仅用于色阶显示调整。
        let embedded_correction = self.detail.as_ref().and_then(|d| {
            d.edit_history.as_ref().and_then(|h| {
                if h.settings.is_empty() {
                    None
                } else {
                    let idx = h.current_index.min(h.settings.len() - 1);
                    Some(h.settings[idx].correction.clone())
                }
            })
        });
        // 用于胶片处理的校正：优先使用内嵌校正（扫描仪校准），外部预设仅作后备
        let film_correction = if self.use_embedded_correction {
            preset_correction.as_ref()
        } else {
            embedded_correction.as_ref().or(preset_correction.as_ref())
        };

        if let Some(film_corr) = film_correction {
            let film_type = preset_correction.as_ref().map_or(0, |c| c.film_type);
            // 使用内嵌校正的 highlight 但采用预设的 film_type
            let mut inversion_corr = film_corr.clone();
            inversion_corr.film_type = film_type;
            log::info!(
                "Applying film processing: FilmType={} ({}), Shadow={:?}, Highlight={:?}, Gray={:?}, \
                 FilmCurve={}, Gamma={}",
                inversion_corr.film_type,
                flexcolor::film_type_name(inversion_corr.film_type),
                inversion_corr.shadow,
                inversion_corr.highlight,
                inversion_corr.gray,
                inversion_corr.film_curve,
                inversion_corr.gamma,
            );

            result = color::apply_film_processing(&result, &inversion_corr);

            // 提取负片胶片曲线（从 8-bit 缩略图 + 16-bit 预览逆向）
            // 负片胶片曲线提取（从 8-bit 缩略图 + 16-bit 预览逆向）
            // C-41 (film_type=1) 和 BW (film_type=2) 都从缩略图提取
            if inversion_corr.film_type == 1 || inversion_corr.film_type == 2 {
                let label = if inversion_corr.film_type == 1 { "C-41" } else { "BW" };
                if let Some((thumb_8, preview_16)) = detail.tiff.decode_thumbnail_pair() {
                    self.extracted_film_lut = color::extract_film_curve(
                        &thumb_8, &preview_16, film_corr,
                    );
                    if self.extracted_film_lut.is_some() {
                        log::info!("Film curve extracted from thumbnail pair ({})", label);
                    } else {
                        log::warn!("Film curve extraction returned None ({})", label);
                    }
                } else {
                    log::warn!("No thumbnail pair found for film curve extraction");
                    self.extracted_film_lut = None;
                }
            } else {
                self.extracted_film_lut = None;
            }
        } else if let Some(ref correction) = preset_correction {
            // 没有内嵌校正（不应发生），回退到预设
            result = color::apply_film_processing(&result, correction);
            self.extracted_film_lut = None;
        }

        if let Some(ref correction) = preset_correction {
            self.manual_adjust.flex_convert = correction.convert;
            self.manual_adjust.flex_embed = correction.embed_profile;
            self.manual_adjust.flex_threshold = correction.threshold;
            self.manual_adjust.black_end = correction.end_points.first().copied().unwrap_or(1);
            self.manual_adjust.white_end = correction.end_points.get(1).copied().unwrap_or(1);
            self.manual_adjust.apply_levels = correction.apply_histogram;
            self.manual_adjust.apply_saturation = correction.apply_cc;
            self.manual_adjust.apply_contrast = correction.apply_sliders;
            self.manual_adjust.apply_brightness = correction.apply_sliders;
            self.manual_adjust.apply_shadow_depth = correction.apply_sliders;
            self.manual_adjust.saturation = correction.saturation as f32;
            self.manual_adjust.exposure = 0.;
            self.manual_adjust.contrast = correction.contrast as f32;
            self.manual_adjust.brightness = correction.brightness as f32;
            self.manual_adjust.lightness = correction.lightness as f32;
            // 从色彩方案加载色阶到手柄
            Self::load_levels_from_correction(&mut self.manual_adjust, correction);

            // 提取胶片类型、胶片曲线、Gamma
            self.manual_adjust.film_type = correction.film_type;
            self.manual_adjust.film_curve = correction.film_curve;
            self.manual_adjust.film_gamma = correction.gamma;

            // Scanner exposure and white balance are viewer offsets, independent
            // of embedded camera metadata. The neutral values must be zero.
            // 提取色彩校正矩阵
            if correction.color_corr.len() == 36 {
                let mut arr = [0i64; 36];
                for (i, &v) in correction.color_corr.iter().enumerate() {
                    arr[i] = v;
                }
                self.manual_adjust.color_corr = arr;
                self.manual_adjust.apply_color_corr = correction.apply_cc;
            } else {
                self.manual_adjust.color_corr = [0i64; 36];
                self.manual_adjust.apply_color_corr = false;
            }
            // 提取渐变曲线开关
            self.manual_adjust.apply_curves = correction.apply_curves;
            // 提取 USM 锐化参数
            self.manual_adjust.apply_usm = correction.apply_usm;
            self.manual_adjust.usm_amount = correction.usm_amount;
            self.manual_adjust.usm_radius = correction.usm_radius;
            self.manual_adjust.usm_dark_limit = correction.usm_dark_limit;
            self.manual_adjust.usm_noise_limit = correction.usm_noise_limit;
            if correction.usm_col_factor.len() >= 3 {
                self.manual_adjust.usm_col_factor = [
                    correction.usm_col_factor[0],
                    correction.usm_col_factor[1],
                    correction.usm_col_factor[2],
                ];
            }
            // 提取除尘参数
            self.manual_adjust.apply_dust = correction.apply_dust;
            self.manual_adjust.dust_level = correction.dust_level;
            // 提取色彩噪声滤镜参数
            self.manual_adjust.apply_cn_filter = correction.apply_cn_filter;
            self.manual_adjust.color_noise_radius = correction.color_noise_radius;
            self.manual_adjust.noise_filter_bias = correction.noise_filter_bias;
            // 提取镜头/暗角校正参数
            self.manual_adjust.lens_correction = correction.lens_correction;
            self.manual_adjust.vignette_amount = correction.vignette_amount;
            // 提取阴影增强与色偏去除参数
            self.manual_adjust.enhanced_shadow = correction.enhanced_shadow;
            self.manual_adjust.remove_cast_highlight = correction.remove_cast_highlight;
            self.manual_adjust.remove_cast_shadow = correction.remove_cast_shadow;
            // 加载渐变曲线控制点到编辑器
            if !correction.gradations.is_empty() {
                self.curve_points = correction.gradations.clone();
                while self.curve_points.len() < 7 {
                    self.curve_points.push(vec![(0, 0, 0), (255, 255, 0)]);
                }
                // 确保每个通道至少有 2 个控制点
                for ch_pts in &mut self.curve_points {
                    if ch_pts.len() < 2 {
                        *ch_pts = vec![(0, 0, 0), (255, 255, 0)];
                    }
                }
            } else {
                self.curve_points = Self::default_curve_points();
            }
            self.curve_channel = 0;
            self.curve_dragging = None;
        }

        // 第3步：保存各阶段 16-bit 基准图像
        // preview_raw: 原始解码预览（用于切换胶片类型重新处理）
        // raw_rgb: 反转后的 scanner 空间数据（rebuild 起点）
        let scanner_rgb = to_rgb16(&result);
        if let Some(detail) = &mut self.detail {
            detail.preview_raw = Some(preview_raw);
            detail.display_stride = display_stride;
            detail.raw_rgb = Some(scanner_rgb);
            detail.base_rgb = detail.raw_rgb.clone();
        }

        // 缓存 ICC 数据（供 rebuild_texture_from_base 使用）
        self.active_icc_data = input_icc;

        // 保存当前调整状态为基线（重置按钮恢复到此状态）
        self.baseline_adjust = self.manual_adjust.clone();
        self.baseline_curve_points = self.curve_points.clone();

        self.histogram_needs_update = true;
        let status_parts: Vec<&str> = [
            self.active_icc_data.as_ref().map(|_| "ICC"),
            preset_correction.as_ref().map(|c| {
                if c.film_type == 1 { "Neg→Pos" }
                else if c.film_type == 2 { "B&W Neg→Pos" }
                else { "Levels" }
            }),
        ]
        .into_iter()
        .flatten()
        .collect();

        self.color_status = Some(format!("✅ {} ({})", s.profile_applied, status_parts.join(" + ")));
        log::info!("Color profile applied: {}", status_parts.join(" + "));
        self.rebuild_texture_from_base(ctx);
    }

    /// 重置色彩配置到默认状态，重新解码预览并应用嵌入校正
    pub(super) fn reset_color_profile(&mut self, ctx: &egui::Context) {
        self.follow_flex_output = cfg!(windows);
        self.use_embedded_correction = false;
        self.selected_input_profile = None;
        self.selected_preset = None;
        self.use_embedded_icc = false;
        self.embedded_correction_index = None;
        self.color_status = None;
        self.extracted_film_lut = None;

        // Re-decode preview with downscaling, auto-apply embedded correction if available
        if let Some(detail) = &mut self.detail {
            if let Some(ref eh) = detail.edit_history {
                if !eh.settings.is_empty() {
                    let idx = eh.current_index.min(eh.settings.len() - 1);
                    self.use_embedded_correction = true;
                    self.embedded_correction_index = Some(idx);
                }
            }
        }

        // 根据嵌入校正的 InputProfile 自动匹配 ICC 配置文件
        self.auto_select_input_profile();

        self.apply_color_profile(ctx);
        log::info!("Color profile reset");
    }

    pub(super) fn preview_correction(&self) -> Option<flexcolor::ImageCorrection> {
        let mut corr = self.effective_correction()?;
        let detail = self.detail.as_ref()?;
        if let Some(raw) = detail.preview_raw.as_ref() {
            // Crop coordinates are in centimetres at the original resolution.
            if let Some((w, h)) = detail.tiff.export_dimensions() {
                let sx = raw.width() as f64 / f64::from(w);
                let sy = raw.height() as f64 / f64::from(h);
                for (v, scale) in corr.geometry.crop_cm.iter_mut().zip([sx, sy, sx, sy]) {
                    *v *= scale;
                }
            }
        }
        Some(corr)
    }

    /// 新管线：raw_rgb（scanner 空间）→ 渐变曲线 → 扫描仪色阶 → ICC → 显示调整 → 纹理。
    /// 色阶（film_curve + levels + gamma）在 ICC 之前应用，确保正确的色彩映射。
    pub(super) fn rebuild_texture_from_base(&mut self, ctx: &egui::Context) {
        let Some(detail) = &self.detail else { return };
        let Some(legacy) = detail.raw_rgb.as_ref().or(detail.base_rgb.as_ref()) else {
            return;
        };
        let adjusted = if let Some(corr) = self.preview_correction() {
            let raw = detail.preview_raw.as_ref().unwrap_or(legacy);
            let flex_base_img = image::DynamicImage::ImageRgb16(raw.clone());
            log::debug!(
                "[viewer] flex path | film_type={} gamma={} contrast={} brightness={} lightness={} sat={} hist={} curves={} cc={}",
                corr.film_type,
                corr.gamma,
                corr.contrast,
                corr.brightness,
                corr.lightness,
                corr.saturation,
                corr.apply_histogram,
                corr.apply_curves,
                corr.apply_cc
            );
            let img = if self.follow_flex_output {
                color::flex::native::display_scanner(flex_base_img, &corr)
            } else {
                color::flex::native::scanner(flex_base_img, &corr)
            };
            let out = super::split::finish_adjustments(img, &self.residual_display_adjust());
            if self.follow_flex_output {
                match color::flex::native::display(out.clone(), &corr) {
                    Ok(v) => v,
                    Err(e) => {
                        log::warn!("FlexColor preview: {e}");
                        self.color_status = Some(format!("❌ {e}"));
                        out
                    }
                }
            } else {
                super::split::display_target(
                    out,
                    &corr,
                    self.active_icc_data.as_deref(),
                    self.target_color_space,
                )
            }
        } else {
            log::debug!("[viewer] legacy path (no correction)");
            color::apply_color_pipeline(
                image::DynamicImage::ImageRgb16(legacy.clone()),
                &self.manual_adjust,
                &self.curve_points,
                self.extracted_film_lut.as_ref(),
                self.active_icc_data.as_deref(),
                self.target_color_space,
            )
        };
        let rgb16 = to_rgb16(&adjusted);

        // 从最终渲染结果计算处理后直方图
        let mut proc_hist = Box::new([[0u32; 256]; 4]);
        for pixel in rgb16.pixels() {
            let [r16, g16, b16] = pixel.0;
            proc_hist[0][r16 as usize >> 8] += 1;
            proc_hist[1][g16 as usize >> 8] += 1;
            proc_hist[2][b16 as usize >> 8] += 1;
        }
        // RGB 合成：三通道叠加，每个 bin 取 max(R,G,B)
        for i in 0..256 {
            proc_hist[3][i] = proc_hist[0][i].max(proc_hist[1][i]).max(proc_hist[2][i]);
        }
        self.histogram_processed = Some(proc_hist);

        if let Some(detail) = &mut self.detail {
            detail.texture = Some(texture_from_16bit(&rgb16, ctx));
        }
    }

    /// 根据输入直方图按指定百分位计算黑白点（返回 0-255 浮点精度值）。
    /// `black_pct`：黑点裁切百分比（如 0.05 表示 0.05%）。
    /// `white_pct`：白点裁切百分比（如 0.1 表示 0.1%）。
    pub(super) fn auto_percentile_levels(hist: &[u32], black_pct: f32, white_pct: f32) -> (f32, f32) {
        let total: u64 = hist.iter().map(|&c| c as u64).sum();
        if total == 0 { return (0.0, 255.0); }
        let bins = hist.len() as f32;
        let scale = 255.0 / (bins - 1.0); // 映射到 0-255 空间

        let lo_target = ((total as f64 * black_pct as f64 / 100.0) as u64).max(1);
        let hi_target = ((total as f64 * white_pct as f64 / 100.0) as u64).max(1);

        let mut b = 0.0f32;
        let mut cumsum = 0u64;
        for (i, &count) in hist.iter().enumerate() {
            cumsum += count as u64;
            if cumsum >= lo_target { b = i as f32 * scale; break; }
        }

        let mut w = 255.0f32;
        cumsum = 0;
        for (i, &count) in hist.iter().enumerate().rev() {
            cumsum += count as u64;
            if cumsum >= hi_target { w = i as f32 * scale; break; }
        }
        (b.min(254.9), w.max(b + 0.1).min(255.0))
    }

    // ── 设置 ─────────────────────────────────────────────────────────

    /// 渲染应用设置面板：GPU 加速、渲染线程数、界面语言
    pub(super) fn render_settings_panel(&mut self, ui: &mut egui::Ui) {
        let s = self.s();
        ui.heading(super::studio::Labels(self.language).t("偏好设置", "Preferences"));
        ui.separator();
        ui.add_space(8.0);

        // ── GPU Acceleration ──
        let old_gpu = self.app_config.gpu_enabled;
        ui.checkbox(&mut self.app_config.gpu_enabled, s.gpu_acceleration);

        ui.add_space(4.0);
        ui.strong(s.gpu_device_label);
        ui.add_space(2.0);
        let old_device = self.app_config.gpu_device.clone();
        ui.text_edit_singleline(&mut self.app_config.gpu_device);
        ui.label(
            egui::RichText::new(s.gpu_auto_select)
                .small()
                .color(ui.visuals().weak_text_color()),
        );

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);

        // ── Render Threads ──
        ui.strong(s.render_threads);
        ui.add_space(2.0);
        let max_cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(16);
        let old_threads = self.app_config.render_threads;
        let mut threads = self.app_config.render_threads as u32;
        ui.add(egui::Slider::new(&mut threads, 1..=(max_cpus as u32)).suffix(" threads"));
        self.app_config.render_threads = threads as usize;
        ui.label(
            egui::RichText::new(s.render_threads_hint)
                .small()
                .color(ui.visuals().weak_text_color()),
        );

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);

        // ── Language ──
        ui.strong(s.ui_language);
        ui.add_space(2.0);
        let old_lang = self.language;
        egui::ComboBox::from_id_salt("settings_lang_selector")
            .selected_text(self.language.label())
            .width(ui.available_width() - 16.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.language, Language::English, Language::English.label());
                ui.selectable_value(&mut self.language, Language::Chinese, Language::Chinese.label());
            });

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);

        // ── Auto Levels Clipping ──
        ui.strong(s.auto_levels_clip);
        ui.add_space(2.0);
        let old_black_pct = self.app_config.auto_levels_black_pct;
        let old_white_pct = self.app_config.auto_levels_white_pct;
        ui.horizontal(|ui| {
            ui.label(s.auto_levels_black_pct);
            ui.add(egui::DragValue::new(&mut self.app_config.auto_levels_black_pct)
                .range(0.0..=5.0)
                .speed(0.01)
                .suffix("%")
                .max_decimals(2));
        });
        ui.horizontal(|ui| {
            ui.label(s.auto_levels_white_pct);
            ui.add(egui::DragValue::new(&mut self.app_config.auto_levels_white_pct)
                .range(0.0..=5.0)
                .speed(0.01)
                .suffix("%")
                .max_decimals(2));
        });

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);

        // ── Histogram Scale ──
        ui.strong(s.histogram_scale_label);
        ui.add_space(2.0);
        let old_hist_scale = self.app_config.histogram_scale.clone();
        let cur_scale = config::HistogramScale::from_str(&self.app_config.histogram_scale);
        let scale_label = match cur_scale {
            config::HistogramScale::Linear => s.histogram_scale_linear,
            config::HistogramScale::Sqrt   => s.histogram_scale_sqrt,
            config::HistogramScale::Log    => s.histogram_scale_log,
            config::HistogramScale::Cbrt   => s.histogram_scale_cbrt,
        };
        egui::ComboBox::from_id_salt("settings_hist_scale")
            .selected_text(scale_label)
            .width(ui.available_width() - 16.0)
            .show_ui(ui, |ui| {
                for &sc in config::HistogramScale::ALL {
                    let (label, desc) = match sc {
                        config::HistogramScale::Linear => (s.histogram_scale_linear, s.histogram_scale_linear_desc),
                        config::HistogramScale::Sqrt   => (s.histogram_scale_sqrt,   s.histogram_scale_sqrt_desc),
                        config::HistogramScale::Log    => (s.histogram_scale_log,    s.histogram_scale_log_desc),
                        config::HistogramScale::Cbrt   => (s.histogram_scale_cbrt,   s.histogram_scale_cbrt_desc),
                    };
                    let mut selected = cur_scale == sc;
                    let resp = ui.selectable_label(selected, format!("{label}  {desc}"));
                    if resp.clicked() && !selected {
                        selected = true;
                        self.app_config.histogram_scale = sc.to_str().to_string();
                    }
                    let _ = selected;
                }
            });

        // Detect changes and save
        let gpu_changed = self.app_config.gpu_enabled != old_gpu
            || self.app_config.gpu_device != old_device;
        let threads_changed = self.app_config.render_threads != old_threads;
        let lang_changed = self.language != old_lang;
        let levels_pct_changed = self.app_config.auto_levels_black_pct != old_black_pct
            || self.app_config.auto_levels_white_pct != old_white_pct;
        let hist_scale_changed = self.app_config.histogram_scale != old_hist_scale;

        if gpu_changed || threads_changed || lang_changed || levels_pct_changed || hist_scale_changed {
            if lang_changed {
                self.app_config.language = self.language.to_config().to_string();
            }
            let _ = config::save(&self.app_config);

            if gpu_changed || threads_changed {
                self.settings_needs_restart = true;
            }
        }

        // Restart hint
        if self.settings_needs_restart {
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new(s.restart_required)
                    .color(egui::Color32::from_rgb(255, 180, 0)),
            );
        }

        ui.add_space(12.0);
        ui.separator();
        ui.add_space(4.0);

        // Data directory info
        ui.label(
            egui::RichText::new(config::app_data_dir().display().to_string())
                .small()
                .color(ui.visuals().weak_text_color()),
        );
    }

    /// 文件右键菜单：复制路径、复制文件名、在 Finder 中显示、用默认应用打开。
    pub(super) fn file_context_menu(&self, ui: &mut egui::Ui, path: &std::path::Path) {
        let s = self.s();

        if ui.button(s.ctx_copy_path).clicked() {
            ui.ctx().copy_text(path.to_string_lossy().into_owned());
            ui.close_menu();
        }
        if ui.button(s.ctx_copy_filename).clicked() {
            let name = path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            ui.ctx().copy_text(name);
            ui.close_menu();
        }
        ui.separator();
        if ui.button(s.ctx_reveal_in_file_manager).clicked() {
            #[cfg(target_os = "macos")]
            {
                let _ = std::process::Command::new("open")
                    .arg("-R")
                    .arg(path)
                    .spawn();
            }
            #[cfg(target_os = "windows")]
            {
                let target_dir = if path.is_dir() {
                    Some(path)
                } else {
                    path.parent()
                };
                if let Some(dir) = target_dir {
                    let _ = std::process::Command::new("explorer").arg(dir).spawn();
                }
            }
            #[cfg(target_os = "linux")]
            {
                let target_dir = if path.is_dir() {
                    Some(path)
                } else {
                    path.parent()
                };
                if let Some(dir) = target_dir {
                    let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
                }
            }
            ui.close_menu();
        }
        if ui.button(s.ctx_open_default).clicked() {
            #[cfg(target_os = "macos")]
            {
                let _ = std::process::Command::new("open").arg(path).spawn();
            }
            #[cfg(target_os = "windows")]
            {
                let _ = std::process::Command::new("cmd")
                    .arg("/c")
                    .arg("start")
                    .arg("")
                    .arg(path)
                    .spawn();
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                let _ = std::process::Command::new("xdg-open").arg(path).spawn();
            }
            ui.close_menu();
        }
    }

    // ── 辅助函数 ─────────────────────────────────────────────────────

    /// 渲染参数标签芯片（label:value 格式），已修改时高亮显示
    pub(super) fn param_chip(ui: &mut egui::Ui, label: &str, value: &str, modified: bool) {
        let color = if modified {
            if ui.visuals().dark_mode {
                egui::Color32::from_rgb(255, 200, 100)
            } else {
                egui::Color32::from_rgb(180, 120, 0)
            }
        } else {
            ui.visuals().weak_text_color()
        };
        ui.label(
            egui::RichText::new(format!("{}:{}", label, value))
                .small()
                .monospace()
                .color(color),
        );
    }

    /// 渲染 FlexColor ImageCorrection 的详细参数：调整、胶片、锐化、处理标志等
    pub(super) fn render_correction_details(
        ui: &mut egui::Ui,
        corr: &flexcolor::ImageCorrection,
        lang: Language,
    ) {
        let s = i18n::strings(lang);

        egui::CollapsingHeader::new(egui::RichText::new(s.image_adjustments).small().strong())
            .default_open(true)
            .show(ui, |ui| {
                egui::Grid::new("adj_grid")
                    .striped(true)
                    .num_columns(2)
                    .show(ui, |ui| {
                        Self::detail_row(ui, s.gamma, &format!("{}", corr.gamma));
                        Self::detail_row(ui, s.midtone_adj, &format!("{:.1}", corr.gamma - 1.0));
                        Self::detail_row(ui, s.ev, &format!("{}", corr.ev));
                        Self::detail_row(ui, s.contrast, &format!("{}", corr.contrast));
                        Self::detail_row(ui, s.brightness, &format!("{}", corr.brightness));
                        Self::detail_row(ui, s.lightness, &format!("{}", corr.lightness));
                        Self::detail_row(ui, s.saturation, &format!("{}", corr.saturation));
                        Self::detail_row(
                            ui,
                            s.color_temp,
                            &format!("{}", corr.color_temperature),
                        );
                        Self::detail_row(ui, s.tint, &format!("{}", corr.tint));
                    });
            });

        egui::CollapsingHeader::new(egui::RichText::new(s.film_settings).small().strong())
            .default_open(true)
            .show(ui, |ui| {
                egui::Grid::new("film_grid")
                    .striped(true)
                    .num_columns(2)
                    .show(ui, |ui| {
                        Self::detail_row(
                            ui,
                            s.film_curve,
                            flexcolor::film_curve_name(corr.film_curve),
                        );
                        Self::detail_row(
                            ui,
                            s.film_type,
                            flexcolor::film_type_name(corr.film_type),
                        );
                        Self::detail_row(
                            ui,
                            s.color_model,
                            flexcolor::color_model_name(corr.color_model),
                        );
                    });
            });

        egui::CollapsingHeader::new(egui::RichText::new(s.sharpening_usm).small().strong())
            .default_open(false)
            .show(ui, |ui| {
                egui::Grid::new("usm_grid")
                    .striped(true)
                    .num_columns(2)
                    .show(ui, |ui| {
                        Self::detail_row(
                            ui,
                            s.enabled,
                            if corr.apply_usm { s.yes } else { s.no },
                        );
                        Self::detail_row(ui, s.amount, &format!("{}", corr.usm_amount));
                        Self::detail_row(ui, s.radius, &format!("{}", corr.usm_radius));
                        Self::detail_row(ui, s.dark_limit, &format!("{}", corr.usm_dark_limit));
                        Self::detail_row(ui, s.threshold, &format!("{}", corr.threshold));
                    });
            });

        egui::CollapsingHeader::new(egui::RichText::new(s.processing_flags).small().strong())
            .default_open(false)
            .show(ui, |ui| {
                egui::Grid::new("flags_grid")
                    .striped(true)
                    .num_columns(2)
                    .show(ui, |ui| {
                        Self::detail_row(
                            ui,
                            s.apply_sliders,
                            &Self::bool_icon(corr.apply_sliders),
                        );
                        Self::detail_row(
                            ui,
                            s.apply_curves,
                            &Self::bool_icon(corr.apply_curves),
                        );
                        Self::detail_row(
                            ui,
                            s.apply_histogram,
                            &Self::bool_icon(corr.apply_histogram),
                        );
                        Self::detail_row(ui, s.apply_cc, &Self::bool_icon(corr.apply_cc));

                        // 色彩校正矩阵 6×6
                        if !corr.color_corr.is_empty() {
                            ui.label(egui::RichText::new("CC Matrix").small());
                            ui.end_row();
                            let cols = 6;
                            for row in 0..(corr.color_corr.len() / cols) {
                                let start = row * cols;
                                let end = (start + cols).min(corr.color_corr.len());
                                let vals: Vec<String> = corr.color_corr[start..end]
                                    .iter()
                                    .map(|v| format!("{}", v))
                                    .collect();
                                Self::detail_row(ui, &format!("  R{}", row + 1), &vals.join(", "));
                            }
                        }
                        Self::detail_row(
                            ui,
                            s.noise_filter,
                            &Self::bool_icon(corr.apply_cn_filter),
                        );
                        Self::detail_row(
                            ui,
                            s.dust_removal,
                            &Self::bool_icon(corr.apply_dust),
                        );
                        Self::detail_row(
                            ui,
                            s.embed_profile,
                            &Self::bool_icon(corr.embed_profile),
                        );
                        Self::detail_row(
                            ui,
                            s.enhanced_shadow,
                            &Self::bool_icon(corr.enhanced_shadow),
                        );
                        Self::detail_row(
                            ui,
                            s.rm_cast_highlight,
                            &Self::bool_icon(corr.remove_cast_highlight),
                        );
                        Self::detail_row(
                            ui,
                            s.rm_cast_shadow,
                            &Self::bool_icon(corr.remove_cast_shadow),
                        );
                    });
            });

        egui::CollapsingHeader::new(egui::RichText::new(s.lens_other).small().strong())
            .default_open(false)
            .show(ui, |ui| {
                egui::Grid::new("lens_grid")
                    .striped(true)
                    .num_columns(2)
                    .show(ui, |ui| {
                        Self::detail_row(
                            ui,
                            s.lens_correction,
                            &format!("{}", corr.lens_correction),
                        );
                        Self::detail_row(
                            ui,
                            s.vignette_amount,
                            &format!("{}", corr.vignette_amount),
                        );
                        Self::detail_row(ui, s.dust_level, &format!("{}", corr.dust_level));
                        Self::detail_row(
                            ui,
                            s.noise_radius,
                            &format!("{}", corr.color_noise_radius),
                        );
                        Self::detail_row(
                            ui,
                            s.auto_highlight,
                            &format!("{}", corr.auto_highlight),
                        );
                        Self::detail_row(
                            ui,
                            s.auto_shadow,
                            &format!("{}", corr.auto_shadow),
                        );
                    });
            });

        if !corr.gradations.is_empty() {
            egui::CollapsingHeader::new(
                egui::RichText::new(s.gradation_curves).small().strong(),
            )
            .default_open(false)
            .show(ui, |ui| {
                let channel_names = ["RGB", "R", "G", "B", "C", "M", "Y"];
                for (ch_idx, points) in corr.gradations.iter().enumerate() {
                    let ch_name = channel_names.get(ch_idx).unwrap_or(&"?");
                    let points_str: Vec<String> = points
                        .iter()
                        .map(|(x, y, _)| format!("({},{})", x, y))
                        .collect();
                    ui.label(
                        egui::RichText::new(format!(
                            "{}: {}",
                            ch_name,
                            points_str.join(" → ")
                        ))
                        .small()
                        .monospace(),
                    );
                }
            });
        }

        // ── Histogram Levels (shadow / gray / highlight per channel) ──
        {
            egui::CollapsingHeader::new(
                egui::RichText::new(s.histogram_levels).small().strong(),
            )
            .default_open(true)
            .show(ui, |ui| {
                let ch = ["RGB", "R", "G", "B"];
                egui::Grid::new("hist_levels_grid")
                    .striped(true)
                    .num_columns(4)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("").small());
                        ui.label(egui::RichText::new(s.levels_shadow).small().strong());
                        ui.label(egui::RichText::new(s.levels_midtone).small().strong());
                        ui.label(egui::RichText::new(s.levels_highlight).small().strong());
                        ui.end_row();
                        for i in 0..4 {
                            ui.label(egui::RichText::new(ch[i]).small().strong());
                            // Shadow/Highlight: raw × 4 = 16-bit value, show mapped to 0-255
                            let s_val = corr.shadow[i] as f64 * 4.0 / 65535.0 * 255.0;
                            let h_val = corr.highlight[i] as f64 * 4.0 / 65535.0 * 255.0;
                            // Gray: 128 = gamma 1.0
                            let g_gamma = 1.0 / (corr.gray[i] as f64 / 128.0).clamp(0.01, 10.0);
                            ui.label(egui::RichText::new(
                                format!("{} (≈{:.1})", corr.shadow[i], s_val)
                            ).small().monospace());
                            ui.label(egui::RichText::new(
                                format!("{} (γ{:.2})", corr.gray[i], g_gamma)
                            ).small().monospace());
                            ui.label(egui::RichText::new(
                                format!("{} (≈{:.1})", corr.highlight[i], h_val)
                            ).small().monospace());
                            ui.end_row();
                        }
                    });
            });
        }
    }

    /// 渲染一行参数详情（标签 + 值）
    pub(super) fn detail_row(ui: &mut egui::Ui, label: &str, value: &str) {
        ui.label(egui::RichText::new(label).small());
        ui.label(egui::RichText::new(value).small().monospace());
        ui.end_row();
    }

    /// 布尔值转图标：✅ 或 —
    pub(super) fn bool_icon(v: bool) -> String {
        if v { "✅".into() } else { "—".into() }
    }
}
