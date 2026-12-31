//! FlexColor pipeline 顶层
//!
//! 按 docs §16.5 的拓扑组装 per-channel 14-bit LUT，输入 `ImageCorrection` →
//! 输出 3 条 `[u16; 16384]` LUT，像素处理就是 3×LUT 查表。
//!
//! ## 拓扑（§16.5）
//!
//! ```text
//! outer_agg[channel] SEQUENCE:
//!   ├─ CGammaNegCurve (per-channel)
//!   └─ CHighShadowCurve (per-channel):
//!         sub_curve = inner_agg SEQUENCE:
//!              [0] CGammaCurve (shared)
//!              [1] CPointCurve[Master]      mode=Sequential
//!              [2] CNegativeCurve (shared)
//!              [3] CNegativeCurve (per-channel)
//!              [4] CPointCurve[R/G/B]       mode=AddDelta
//!              [5] CPointCurve[C/M/Y]       mode=SubClamp
//!              [6] CContrastCurve (shared)
//!              [7] CSinglePointCurve (per-channel)
//! ```
//!
//! ## Apply* 开关
//!
//! - `ApplySliders` → 对比度和亮度启用。Gamma 独立生效（T83）
//! - `ApplyCurves` → Gradations (Master + R/G/B + C/M/Y) 启用
//! - `ApplyHistogram` → HighShadow 使用 Shadow/Highlight/EndPoints（否则 identity-like）
//! - `FilmType != 0` → CGammaNegCurve 启用（否则 identity）
//!
//! 所有默认值见 docs §32.1。

use super::curves::{
    AggregateCurve, CompositionMode, ContrastCurve, Curve, GammaCurve, GammaNegCurve,
    HighShadowCurve, HighlightMode, NegativeCurve, PointCurve, ShadowMode, SinglePointCurve,
};
use crate::flexcolor::ImageCorrection;

/// Channel index: 0=R, 1=G, 2=B
pub type Channel = u8;

/// 3 通道 14-bit LUT（预计算 pipeline 的"烘焙形式"）
pub struct Pipeline {
    /// R / G / B 三条 14-bit LUT
    pub channel_luts: [Box<[u16; 16384]>; 3],
}

const MAX: f64 = 16383.0;
// These are observed single-precision storage boundaries. Keep the
// intervening arithmetic in double precision, including the final sum.
fn stored(x: f64) -> f64 {
    (x as f32) as f64
}
fn quadratic(v: u16, control: (f64, f64)) -> u16 {
    let a = stored(control.0 * 64.0);
    let b = stored(control.1 * 64.0);
    if a == b {
        return v;
    }
    if !(0.0 < a && a < MAX) {
        return v;
    }
    let u = f64::from(v);
    let y = if u < a {
        let k = stored((a - b) / (a * a));
        let linear = stored(1.0 - 2.0 * (a - b) / a);
        u * k * u + linear * u
    } else {
        let span = MAX - a;
        let k = stored((stored(MAX - b) - span) / (span * span));
        let d = stored(u - a);
        d * k * d + d + b
    };
    stored(y).clamp(0.0, MAX) as u16
}
// Fixed exponent for FilmCurve 4. EnhancedShadow changes the input scale.
pub fn scanner_input(code: u16, negative: bool, enhanced: bool) -> u16 {
    let i = code.min(16383);
    if !negative {
        return i;
    }
    let x = i as f64 / if enhanced { 17_700.0 } else { MAX };
    ((1.0 - x * x).powf(5.0) * MAX) as u16
}

/// Input abscissa at the selected gradation stage of a scanner display.
/// The RGB curve receives gamma-adjusted values. The six individual curves
/// receive the output of the RGB curve and any C-41 channel compensation.
pub fn gradation_input(ic: &ImageCorrection, sample: [u16; 3], channel: usize) -> u16 {
    let gamma = GammaCurve::new(ic.gamma as f32);
    let master = gradation_point_curve(ic, 0, ic.apply_curves);
    let input = |c: usize| {
        let (lo, hi) = if ic.apply_histogram {
            (
                ic.shadow[c + 1].clamp(0, 16383) & !63,
                ic.highlight[c + 1].clamp(0, 16383) & !63,
            )
        } else {
            (0, 16383)
        };
        let factor = stored(MAX / (hi - lo).max(1) as f64);
        gamma.uncapped(((i64::from(sample[c]) - lo).max(0) as f64 * factor).min(MAX) as u16)
    };
    if channel == 0 {
        return super::native::mono(&[input(0), input(1), input(2)]);
    }
    let c = (channel - 1) % 3;
    negative_channel(master.compute_single(input(c)), c, ic.film_type)
}

fn negative_channel(mut v: u16, c: usize, film_type: i64) -> u16 {
    if film_type == 1 {
        let pivot = [(107.5, 145.1), (139.9, 124.5), (146.7, 90.4)][c];
        v = quadratic(v, (158.7, 100.6));
        v = quadratic(v, pivot);
    }
    v
}

/// Per-batch curve memory. The original two-point editor writes only
/// the closed interval between its X coordinates. Never reuse pixel data
/// or carry settings across independent batches or standalone exports.
#[derive(Default)]
pub struct BatchCurves {
    previous: [Option<PointCurve>; 7],
}

impl BatchCurves {
    fn update(&mut self, ic: &ImageCorrection) -> [PointCurve; 7] {
        std::array::from_fn(|i| {
            let mut curve = gradation_point_curve(ic, i, ic.apply_curves);
            if let ([left, right], Some(old)) = (curve.points.as_slice(), &self.previous[i]) {
                if left.x < right.x {
                    let first = left.x_14bit() as usize;
                    curve.lut[..first].copy_from_slice(&old.lut[..first]);
                    if right.x != 255 {
                        let after = right.x_14bit() as usize + 1;
                        curve.lut[after..].copy_from_slice(&old.lut[after..]);
                    }
                }
            }
            curve
        })
    }

    pub fn build(&mut self, ic: &ImageCorrection) -> Pipeline {
        if ic.film_type != 0 && !(0..=4).contains(&ic.film_curve) {
            self.previous = Default::default();
            return Pipeline::legacy(ic);
        }
        let pts = self.update(ic);
        let pipe = Pipeline::scanner(ic, &pts);
        self.previous = pts.map(Some);
        pipe
    }
}

impl Pipeline {
    /// 按 §16.5 拓扑从 ImageCorrection 构造 pipeline 并预计算 3 条 LUT
    pub fn build(ic: &ImageCorrection) -> Self {
        BatchCurves::default().build(ic)
    }

    /// Native 14-bit scanner path. Store the normalization factor in f32,
    /// then truncate its product before entering the nested tone curves.
    fn scanner(ic: &ImageCorrection, pts: &[PointCurve; 7]) -> Self {
        let gamma = GammaCurve::new(ic.gamma as f32);
        let contrast = ContrastCurve::with_enabled(
            clamp_i8(ic.contrast),
            clamp_i8(ic.brightness),
            ic.apply_sliders,
        );
        let mean = ic.gray[1..4].iter().map(|&v| v.clamp(0, 255)).sum::<i64>() / 3;
        let offset = if ic.film_type == 0 && ic.apply_histogram && ic.gray[1..4] != [128; 3] {
            super::icm::gray_offset(ic).unwrap_or_else(|why| {
                log::warn!("Neutral compensation unavailable: {why}");
                [0; 3]
            })
        } else {
            [0; 3]
        };
        let channel_luts = std::array::from_fn(|c| {
            let ch = c + 1;
            let (lo, hi) = if ic.apply_histogram {
                (
                    ic.shadow[ch].clamp(0, 16382),
                    ic.highlight[ch].clamp(1, 16383),
                )
            } else {
                (0, 16383)
            };
            let factor = stored(MAX / (hi - lo).max(1) as f64);
            let dot = |i: usize, d: i64| {
                if ic.apply_histogram {
                    ic.dot_color.get(i).copied().unwrap_or(d).clamp(0, 255) * 16383 / 255
                } else {
                    d * 16383 / 255
                }
            };
            let black = dot(c, 0);
            let white = dot(c + 7, 255);
            let scale = stored((white - black) as f64 / MAX);
            let mut table = Box::new([0u16; 16384]);
            for (i, dest) in table.iter_mut().enumerate() {
                let val = i64::from(scanner_input(i as u16, ic.film_type != 0, ic.enhanced_shadow));
                if val < lo {
                    *dest = match ic.end_points.first() {
                        Some(0) => black,
                        Some(2) => 0,
                        _ => val * black / lo,
                    } as u16;
                    continue;
                }
                if val >= hi {
                    *dest = match ic.end_points.get(1) {
                        Some(2) => 16383,
                        Some(0) => white,
                        _ if hi < 16383 => white + (val - hi) * (16383 - white) / (16384 - hi),
                        _ => white,
                    } as u16;
                    continue;
                }
                let mut v = ((val - lo) as f64 * factor) as u16;
                v = pts[0].compute_single(gamma.uncapped(v));
                v = negative_channel(v, c, ic.film_type);
                v = (i32::from(v) + i32::from(pts[ch].compute_single(v))
                    - i32::from(pts[ch + 3].compute_single(v)))
                .clamp(0, 16383) as u16;
                v = contrast.compute_single(v);
                if ic.apply_histogram {
                    v = quadratic(v, (ic.gray[ch] as f64, (mean + offset[c]) as f64));
                }
                let mapped = (black + (f64::from(v) * scale) as i64).clamp(0, 16383);
                *dest = mapped as u16;
            }
            // The increment cap belongs to the composed scanner LUT.
            // Even inverted film can have upward steps at inset endpoints.
            for i in 1..table.len() {
                table[i] = table[i].min(table[i - 1] + 64);
            }
            table
        });
        Self { channel_luts }
    }

    fn legacy(ic: &ImageCorrection) -> Self {
        let mut luts: [Box<[u16; 16384]>; 3] = [
            Box::new([0u16; 16384]),
            Box::new([0u16; 16384]),
            Box::new([0u16; 16384]),
        ];
        for ch in 0..3u8 {
            let outer = Self::build_channel(ic, ch);
            outer.build_lut(&mut *luts[ch as usize]);
        }
        Self { channel_luts: luts }
    }

    /// 构造单个通道的完整曲线链（outer_agg）
    ///
    /// 返回 `AggregateCurve`（实现 `Curve` trait）。
    pub fn build_channel(ic: &ImageCorrection, ch: Channel) -> AggregateCurve {
        let ch_idx = ch as usize;

        // --- inner_agg: 8 个 children ---
        let mut inner = AggregateCurve::new();

        // [0] CGammaCurve (shared)
        let gamma = GammaCurve::new(ic.gamma as f32);
        inner
            .children
            .push((Box::new(gamma), CompositionMode::Sequential));

        // [1] CPointCurve Master (shared)
        let master_pc = gradation_point_curve(ic, 0, ic.apply_curves);
        inner
            .children
            .push((Box::new(master_pc), CompositionMode::Sequential));

        // [2] CNegativeCurve (shared default)
        // T21 勘误：FUN_70266ac0 严格 `FilmType == 1` 才启用（不是 != 0）
        // BW negative (film_type=2) 应走 identity，由 Mode=2 的 RGB→Gray collapse 处理
        let neg_shared = if ic.film_type == 1 {
            NegativeCurve::default_shared()
        } else {
            NegativeCurve::disabled()
        };
        inner
            .children
            .push((Box::new(neg_shared), CompositionMode::Sequential));

        // [3] CNegativeCurve (per-channel)
        // film_type=1 (color neg): per-channel 有 X5 orange mask 补偿（R/G/B 不同参数）
        // film_type=2 (BW neg):    跳过 per-channel 变量，只用共享 neg curve（BW 不需要通道差异）
        // film_type=0 (positive):  禁用
        let neg_ch = match ic.film_type {
            1 => match ch {
                0 => NegativeCurve::default_r(),
                1 => NegativeCurve::default_g(),
                _ => NegativeCurve::default_b(),
            },
            _ => NegativeCurve::disabled(),
        };
        inner
            .children
            .push((Box::new(neg_ch), CompositionMode::Sequential));

        // [4] CPointCurve User A [ch] — mode = AddDelta
        // Gradations 按原版界面排列为总曲线、红、绿、蓝、青、品红、黄。
        // 同一对曲线共用前一步的 v，输出 clamp(v + RGB(v) - CMY(v))。
        // 红配青、绿配品红、蓝配黄，三组分别生成各自的查找表。
        let user_a = gradation_point_curve(ic, 1 + ch_idx, ic.apply_curves);
        inner
            .children
            .push((Box::new(user_a), CompositionMode::AddDelta));

        // [5] CPointCurve User B [ch] — mode = SubClamp
        let user_b = gradation_point_curve(ic, 4 + ch_idx, ic.apply_curves);
        inner
            .children
            .push((Box::new(user_b), CompositionMode::SubClamp));

        // [6] CContrastCurve (shared)
        let contrast = ContrastCurve::with_enabled(
            clamp_i8(ic.contrast),
            clamp_i8(ic.brightness),
            ic.apply_sliders,
        );
        inner
            .children
            .push((Box::new(contrast), CompositionMode::Sequential));

        // [7] CSinglePointCurve — 默认 identity-like
        // TODO §44.5: 需追踪 XML 向它注入非默认控制点的路径
        inner.children.push((
            Box::new(SinglePointCurve::default_enabled()),
            CompositionMode::Sequential,
        ));

        // --- CHighShadowCurve 包装 inner_agg ---
        let high_shadow = build_high_shadow(ic, ch, Box::new(inner));

        // --- outer_agg: [CGammaNegCurve, CHighShadowCurve] ---
        let gamma_neg = GammaNegCurve::from_params(
            ic.film_type as u32,
            ic.enhanced_shadow,
            None, // NegVarGamma — Rust model 里暂无此字段，用默认
            None, // StretchNegGamma — 同上
        );

        let mut outer = AggregateCurve::new();
        outer
            .children
            .push((Box::new(gamma_neg), CompositionMode::Sequential));
        outer
            .children
            .push((Box::new(high_shadow), CompositionMode::Sequential));
        outer
    }

    /// 应用 pipeline 到 interleaved RGB 16-bit 像素
    ///
    /// 输入 u16 按 14-bit (0..16383) 解释 — 若原始是 16-bit full range，
    /// 调用方应先 `>> 2` 降到 14-bit 域；输出同域。
    pub fn apply_14bit_rgb(&self, pixels: &mut [u16]) {
        assert_eq!(pixels.len() % 3, 0, "interleaved RGB 必须是 3 的倍数");
        for chunk in pixels.chunks_exact_mut(3) {
            chunk[0] = self.channel_luts[0][(chunk[0] as usize).min(16383)];
            chunk[1] = self.channel_luts[1][(chunk[1] as usize).min(16383)];
            chunk[2] = self.channel_luts[2][(chunk[2] as usize).min(16383)];
        }
    }

    /// 应用 pipeline 到 16-bit RGB 像素（先 >> 2 降到 14-bit，查表，再 << 2 升回）
    ///
    /// 便捷方法，适合外部已是 16-bit u16 的场景。精度损失 2 LSB（最低有效位被截断）。
    pub fn apply_16bit_rgb(&self, pixels: &mut [u16]) {
        assert_eq!(pixels.len() % 3, 0);
        for chunk in pixels.chunks_exact_mut(3) {
            let idx_r = (chunk[0] >> 2) as usize;
            let idx_g = (chunk[1] >> 2) as usize;
            let idx_b = (chunk[2] >> 2) as usize;
            chunk[0] = self.channel_luts[0][idx_r.min(16383)] << 2;
            chunk[1] = self.channel_luts[1][idx_g.min(16383)] << 2;
            chunk[2] = self.channel_luts[2][idx_b.min(16383)] << 2;
        }
    }
}

/// 从 ImageCorrection.gradations[i] 构造 CPointCurve
///
/// 若索引越界（Rust model 可能缺字段）→ 返回 identity
/// 若 `enabled = false` → 返回 disabled (passthrough)
fn gradation_point_curve(ic: &ImageCorrection, index: usize, enabled: bool) -> PointCurve {
    if !enabled {
        return PointCurve::disabled();
    }
    match ic.gradations.get(index) {
        Some(pts) if !pts.is_empty() => PointCurve::from_xml_points(pts.as_slice()),
        _ => PointCurve::identity(),
    }
}

/// 构造 CHighShadowCurve（§28.2 set_params 对应）
fn build_high_shadow(
    ic: &ImageCorrection,
    ch: Channel,
    sub_curve: Box<dyn Curve>,
) -> HighShadowCurve {
    if !ic.apply_histogram {
        // §28.2 fallback：identity-like
        return HighShadowCurve::identity_like(sub_curve);
    }

    let ch_idx = ch as usize;

    // Shadow/Highlight: ushort[4]，XML byte <<6 → 14-bit（model 里已是 i64，按原值取）
    // FlexColor 用索引 1,2,3 (R,G,B)；ch_idx=0,1,2 → +1 为 shadow[1..]
    // 注意：§28.2 的 "parent.ushort[0x11e6 + ch*2]" 是 ch=1/2/3 对应 Shadow[1]/[2]/[3]
    // 在我们 Rust model 里 shadow: [i64; 4]，索引 1/2/3
    let shadow_boundary = ic.shadow.get(ch_idx + 1).copied().unwrap_or(0) as u16;
    let highlight_boundary = ic.highlight.get(ch_idx + 1).copied().unwrap_or(16383) as u16;

    // EndPoints (dot_color) — §28.3：byte[0..3] = shadow R/G/B, byte[4..7] = highlight
    // 当前 Rust model dot_color 为 Vec<i64>（14 项：前 7 shadow，后 7 highlight）
    // 但 §28.3 说真实 layout 是 byte 索引 0x4ff..0x501 shadow + 0x506..0x508 hi
    // 即在 FlexColor 里是 3 bytes per 端点。model 用 Vec<i64> 保留了冗余
    let shadow_out_byte = ic.dot_color.get(ch_idx).copied().unwrap_or(0) as u32;
    let highlight_out_byte = ic.dot_color.get(7 + ch_idx).copied().unwrap_or(255) as u32;
    let shadow_out = ((shadow_out_byte * 16383) / 255) as u16;
    let highlight_out = ((highlight_out_byte * 16383) / 255) as u16;

    // EndPoints modes: 当前 model 未单独存储 endpoint_shadow_mode/highlight_mode
    // §28 说来自 this+0x510/0x514；raw_params 里可能有，MVP 先用默认 Linear (1)
    let shadow_mode = ShadowMode::Linear;
    let highlight_mode = HighlightMode::Linear;

    HighShadowCurve::new(
        shadow_boundary,
        highlight_boundary,
        shadow_out,
        highlight_out,
        shadow_mode,
        highlight_mode,
        sub_curve,
    )
}

/// i64 → i8 的安全钳制
fn clamp_i8(v: i64) -> i8 {
    v.clamp(-100, 100) as i8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_ic() -> ImageCorrection {
        // 手工构造一个"默认"ImageCorrection（近 identity）
        ImageCorrection {
            contrast: 0,
            brightness: 0,
            gamma: 2.0, // identity
            lightness: 0,
            saturation: 0,
            color_temperature: 0,
            tint: 0,
            ev: 1.0,
            film_curve: 4, // default per §38
            film_type: 0,  // 关负片（identity）
            color_model: 0,
            apply_sliders: true,
            apply_curves: true,
            apply_histogram: false, // 避免 Shadow/Highlight 复杂化
            apply_usm: true,
            apply_dust: false,
            apply_cc: true,
            apply_cn_filter: true,
            usm_amount: 0,
            usm_radius: 10,
            usm_dark_limit: 10,
            usm_noise_limit: 0,
            threshold: 0,
            dust_level: 0,
            color_noise_radius: 0,
            noise_filter_bias: 0,
            lens_correction: 0,
            vignette_amount: 100,
            enhanced_shadow: false,
            remove_cast_highlight: false,
            remove_cast_shadow: false,
            embed_profile: false,
            convert: true,
            soft_proof: false,
            auto_highlight: 0,
            auto_shadow: 0,
            mode: 0,
            usm_col_factor: vec![100, 100, 100],
            shadow: [0, 0, 0, 0],
            gray: [0, 0, 0, 0],
            highlight: [0, 16383, 16383, 16383],
            color_corr: vec![0i64; 36],
            gradation_sliders: [0, 0, 0],
            gradations: vec![
                vec![(0, 0, 1), (255, 255, 1)]; // Master
                7
            ], // 7 条全部 identity
            input_profile_name: None,
            rgb_profile_name: None,
            gray_profile_name: None,
            cmyk_profile_name: None,
            end_points: vec![1, 1],
            geometry: Default::default(),
            dot_color: vec![0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255],
            raw_params: vec![],
        }
    }

    #[test]
    fn positive_gradations_follow_master_and_rgb_cmy_pairs() {
        let mut ic = default_ic();
        ic.mode = 1;
        ic.apply_histogram = true;
        ic.gray = [128; 4];
        let mid = [
            (128, 160),
            (96, 64),
            (128, 180),
            (155, 104),
            (120, 168),
            (144, 92),
            (128, 172),
        ];
        ic.gradations[0].insert(1, (128, 160, 1));
        let master = Pipeline::build(&ic);
        assert_eq!(master.channel_luts[0][8192], 9216);

        // Independent full-range ramps from FlexColor, one added slot at a time.
        for (i, value) in [8254, 10853, 7585, 7718, 10873, 7831]
            .into_iter()
            .enumerate()
        {
            let mut single = ic.clone();
            let (x, y) = mid[i + 1];
            single.gradations[i + 1].insert(1, (x, y, 1));
            let result = Pipeline::build(&single);
            for ch in 0..3 {
                if ch == i % 3 {
                    assert_eq!(result.channel_luts[ch][8192], value);
                } else {
                    assert_eq!(result.channel_luts[ch], master.channel_luts[ch]);
                }
            }
        }

        for (slot, &(x, y)) in mid.iter().enumerate().skip(1) {
            ic.gradations[slot].insert(1, (x, y, 1));
        }
        let all = Pipeline::build(&ic);
        assert_eq!(
            all.channel_luts.each_ref().map(|table| table[8192]),
            [6756, 12510, 6200]
        );
        for ch in 0..3 {
            ic.gradations[4 + ch] = ic.gradations[1 + ch].clone();
        }
        let cancelled = Pipeline::build(&ic);
        assert_eq!(cancelled.channel_luts, master.channel_luts);
    }

    #[test]
    fn inset_endpoints_inherit_only_within_one_batch() {
        let mut ic = default_ic();
        let mut batch = BatchCurves::default();
        ic.gradations[0] = vec![(0, 24, 1), (255, 230, 1)];
        batch.build(&ic);
        ic.gradations[0] = vec![(18, 0, 1), (227, 255, 1)];
        let inherited = batch.build(&ic);
        assert_eq!(inherited.channel_luts[0][0], 1536);
        assert_eq!(Pipeline::build(&ic).channel_luts[0][0], 0);
    }

    #[test]
    fn default_ic_produces_near_identity_lut() {
        // FilmType=0 → CGammaNegCurve 禁用；
        // ApplyHistogram=false → HighShadow identity_like；
        // Gamma=2.0 → GammaCurve identity；
        // Contrast=0, Brightness=0 → ContrastCurve identity；
        // Gradations 都是 [(0,0),(255,255)] → PointCurve 近 identity；
        // CNegativeCurve 禁用；
        // 综合：LUT 应近 identity
        let ic = default_ic();
        let pipe = Pipeline::build(&ic);

        for ch in 0..3 {
            for i in (0..16384u16).step_by(512) {
                let out = pipe.channel_luts[ch][i as usize];
                // 容忍 ±30 LSB（多层 rounding 累积 + PointCurve 最大值 16320 不是 16383）
                let diff = (out as i32 - i as i32).abs();
                assert!(diff <= 50, "ch={} v={} out={} diff={}", ch, i, out, diff);
            }
        }
    }

    #[test]
    fn film_type_enables_negative_path() {
        let mut ic = default_ic();
        ic.film_type = 1; // 启用负片
        let pipe = Pipeline::build(&ic);

        // 启用 neg 后 LUT 应显著偏离 identity（反转亮暗）
        // 具体：v=0 应接近 max（反转）
        let r0 = pipe.channel_luts[0][0];
        let r_mid = pipe.channel_luts[0][8192];
        // GammaNeg 把 0 映射到 max（pow(1, ...) * 16383 = 16383）
        // 但后面还有 shared CNegativeCurve + per-channel + HighShadow identity_like 包装...
        // 大致应 r0 明显大于 r_mid（负片反转效果）
        // 放宽：至少 r0 > r_mid 证明 neg 生效
        assert!(r0 > r_mid, "负片应 lut[0]={} > lut[mid]={}", r0, r_mid);
    }

    #[test]
    fn contrast_20_affects_dark_and_light_asymmetrically() {
        let mut ic = default_ic();
        ic.contrast = 20;
        let pipe = Pipeline::build(&ic);

        // §13: C=20 时 v=1024 → 666（暗部压低）, v=12288 → 13107（亮部抬升）
        // 在 pipeline 中还有 gradation identity 层，可能略偏移，容差 ±100
        let out_dark = pipe.channel_luts[0][1024];
        let out_light = pipe.channel_luts[0][12288];

        assert!(out_dark < 1024, "C=20 应压低 v=1024, got {}", out_dark);
        assert!(out_light > 12288, "C=20 应抬升 v=12288, got {}", out_light);
    }

    #[test]
    fn apply_14bit_identity_passthrough() {
        let ic = default_ic();
        let pipe = Pipeline::build(&ic);

        let mut pixels = vec![4000u16, 8000, 12000];
        let before = pixels.clone();
        pipe.apply_14bit_rgb(&mut pixels);

        // 应接近 identity（但有小偏差）
        for (b, a) in before.iter().zip(pixels.iter()) {
            let diff = (*b as i32 - *a as i32).abs();
            assert!(
                diff <= 50,
                "identity passthrough {} -> {} (diff {})",
                b,
                a,
                diff
            );
        }
    }

    #[test]
    fn apply_16bit_scales_correctly() {
        let ic = default_ic();
        let pipe = Pipeline::build(&ic);

        // 16-bit input 32768 (mid) → >>2 = 8192 (14-bit mid) → LUT ≈ 8192 → <<2 = 32768
        let mut pixels = vec![32768u16, 32768, 32768];
        pipe.apply_16bit_rgb(&mut pixels);
        for &v in &pixels {
            let diff = (v as i32 - 32768).abs();
            assert!(diff <= 200, "16-bit mid after pipeline: {}", v);
        }
    }

    #[test]
    fn disabling_sliders_preserves_gamma_and_bypasses_contrast() {
        let mut ic = default_ic();
        ic.gamma = 1.6;
        let gamma = Pipeline::build(&ic);
        assert_eq!(gamma.channel_luts[0][8192], 5912);
        ic.contrast = 50;
        ic.brightness = 20;
        ic.apply_sliders = false;
        let pipe = Pipeline::build(&ic);
        assert_eq!(pipe.channel_luts, gamma.channel_luts);
    }

    #[test]
    fn three_channels_built_independently() {
        let ic = default_ic();
        let pipe = Pipeline::build(&ic);
        // 默认 identity：三通道 LUT 应相同
        for i in (0..16384usize).step_by(1024) {
            assert_eq!(pipe.channel_luts[0][i], pipe.channel_luts[1][i]);
            assert_eq!(pipe.channel_luts[1][i], pipe.channel_luts[2][i]);
        }
    }

    #[test]
    fn dotcolor_shadow_lifts_baseline() {
        // §28 + §47.3：DotColor shadow 非 0 时，低输入应被抬升到 shadow_out
        // dot_color[0..3] = 60,60,60 → shadow_out = 60 × 16383 / 255 = 3854
        let mut ic = default_ic();
        ic.apply_histogram = true;
        ic.shadow = [0, 960, 960, 960];
        ic.highlight = [0, 14400, 14400, 14400];
        ic.dot_color = vec![60, 60, 60, 0, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255];

        let pipe = Pipeline::build(&ic);

        // v=0 落入 shadow 区 (< 960 boundary)，Linear mode: out = shadow_out * 0 / 960 = 0
        // 但 v=shadow_bnd-1 = 959 (接近 boundary) 应接近 shadow_out
        // 实际测试：中间 v 应该在 [shadow_out, highlight_out] 区间
        let v_mid = 8192;
        let out = pipe.channel_luts[0][v_mid];
        assert!(
            out >= 3800,
            "DotColor shadow=60 应产生 ≥ 3800 baseline, got {} @ v={}",
            out,
            v_mid
        );
    }

    #[test]
    fn dotcolor_highlight_caps_peak() {
        // DotColor hi=180 → highlight_out = 180 × 16383 / 255 = 11564
        // 高输入不应超过 highlight_out
        let mut ic = default_ic();
        ic.apply_histogram = true;
        ic.shadow = [0, 0, 0, 0];
        ic.highlight = [0, 14400, 14400, 14400];
        ic.dot_color = vec![0, 0, 0, 0, 0, 0, 0, 180, 180, 180, 255, 255, 255, 255];

        let pipe = Pipeline::build(&ic);

        // v = 14400 (= highlight boundary) 应输出 highlight_out = 11564 左右
        // v > 14400 → highlight zone, Linear mode 下 hi_out → max 线性
        // 我们测试临界点输出 ≤ 11564（未超过 hi_out 理论上限）
        // 注意：Linear mode 在 hi zone 会从 hi_out 线性上升到 16383，所以 v=14400 ≈ hi_out
        let out_at_hi = pipe.channel_luts[0][14400];
        assert!(
            out_at_hi <= 11700 && out_at_hi >= 11400,
            "在 hi_boundary 处应 ≈ hi_out (11564), got {}",
            out_at_hi
        );
    }

    #[test]
    fn dotcolor_zero_boundaries_match_old_behavior() {
        // DotColor = all 0/255 (default) 应该和 identity-like HighShadow 一致
        let mut ic = default_ic();
        ic.apply_histogram = true;
        ic.shadow = [0, 0, 0, 0];
        ic.highlight = [0, 16383, 16383, 16383];
        ic.dot_color = vec![0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255];

        let pipe = Pipeline::build(&ic);
        // 应该接近 identity（各通道输出 ≈ 输入）
        for i in (0..16384u16).step_by(1024) {
            let out = pipe.channel_luts[0][i as usize];
            let diff = (out as i32 - i as i32).abs();
            assert!(
                diff <= 50,
                "全默认 DotColor 应近 identity, v={} out={} diff={}",
                i,
                out,
                diff
            );
        }
    }

    #[test]
    fn three_channels_differ_when_film_type_on() {
        let mut ic = default_ic();
        ic.film_type = 1; // 启用负片 → per-channel neg 不同
        let pipe = Pipeline::build(&ic);
        // 至少在 mid 区应有差异（per-ch CNegativeCurve 参数不同）
        let m0 = pipe.channel_luts[0][8192];
        let m1 = pipe.channel_luts[1][8192];
        let m2 = pipe.channel_luts[2][8192];
        let all_same = m0 == m1 && m1 == m2;
        assert!(
            !all_same,
            "per-ch neg 应产生不同 R/G/B: {}/{}/{}",
            m0, m1, m2
        );
    }
}
