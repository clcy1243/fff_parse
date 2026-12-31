//! Scanner unsharp mask. Use 14-bit luma after the tone and color stages.
//! Normalize the two sides of the separable kernel independently.
use super::{LightnessCurve, Pipeline};
use crate::flexcolor::ImageCorrection;

fn kernel(radius: i64) -> Vec<i32> {
    let radius = radius.clamp(1, 100) as f64 / 10.;
    let half = ((radius * 1.5) as i32).max(1);
    (-half..=half)
        .map(|i| ((-(f64::from(i) / radius).powi(2)).exp() * 10000.) as i32)
        .collect()
}

fn luma(p: &[u16]) -> i32 {
    (298 * i32::from(p[0]) + 587 * i32::from(p[1]) + 114 * i32::from(p[2])) / 1000
}

// For a positive scan, the gain pivot cannot fall below the processed
// shadow estimate. Evaluate that sample through the channel tables and
// Lightness only. In the full-size scanner path the linear offset is 40.
fn gain_pivot(ic: &ImageCorrection, pipe: &Pipeline, lightness: &LightnessCurve) -> i64 {
    let requested = ic.usm_dark_limit.clamp(0, 255) * 64;
    if ic.film_type != 0 {
        return requested;
    }
    let mut p: [u16; 3] = std::array::from_fn(|i| {
        let s = if ic.apply_histogram {
            ic.shadow[i + 1].clamp(0, 16383)
        } else {
            0
        };
        pipe.channel_luts[i][(s * s / 16383 + 40).min(16383) as usize]
    });
    lightness.apply_rgb_chunk(&mut p);
    requested.max(p.into_iter().map(i64::from).sum::<i64>() / 3)
}

// Single-precision stores in the two quadratics matter near integer steps.
fn gain_table(amount: i64, pivot: i64, color_negative: bool) -> Vec<i32> {
    let stored = |v: f64| f64::from(v as f32);
    if amount < 0 {
        return vec![amount as i32; 16384];
    }
    let scale = (100 + amount) as f64 / 16384.0;
    let x = pivot.clamp(1, 16382) as f64;
    let y = stored((100.0 / scale).min(10000.0));
    let left = stored((3.0 * x - y) / (x * x));
    let slope = stored(2.0 * y / x - 3.0);
    let span = 16383.0 - x;
    let right = stored((16383.0 - y - 3.0 * span) / (span * span));
    (0..16384)
        .map(|i| {
            let t = f64::from(if color_negative { 16383 - i } else { i });
            let v = if t < x {
                t * left * t + slope * t
            } else {
                let d = t - x;
                d * right * d + 3.0 * d + y
            };
            (stored(v).clamp(0.0, 16384.0) * scale - 100.0) as i32
        })
        .collect()
}

fn gate(difference: i32, gain: i32, level: i64) -> i32 {
    let delta = difference * gain;
    if level <= 0 {
        return delta / 100;
    }
    let hi = level.min(255) as i32 * 64;
    let lo = (hi * 3 / 4).min(hi - 128).max(0);
    let strength = ((difference.abs() - lo) * 255 / (hi - lo)).clamp(0, 255);
    (i64::from(delta) * i64::from(strength) / 25500) as i32
}

pub(super) fn sharpen(
    px: &mut [u16],
    width: usize,
    ic: &ImageCorrection,
    pipe: &Pipeline,
    lightness: &LightnessCurve,
) {
    if !ic.apply_usm || ic.usm_amount == 0 || width == 0 || px.is_empty() {
        return;
    }
    let weights = kernel(ic.usm_radius);
    let sum: i64 = weights.iter().map(|&w| i64::from(w)).sum();
    let radius = weights.len() / 2;
    let height = px.len() / 3 / width;
    let gain = gain_table(
        ic.usm_amount.clamp(-99, 1000),
        gain_pivot(ic, pipe, lightness),
        ic.film_type == 1,
    );
    let mut rows = vec![vec![0i32; width]; weights.len()];
    let mut next = 0;
    let mut vertical = vec![0i64; width];
    let mut light = vec![0i32; width];
    for y in 0..height {
        while next < height && next <= y + radius {
            let start = next * width * 3;
            for (v, p) in light
                .iter_mut()
                .zip(px[start..start + width * 3].chunks_exact(3))
            {
                *v = luma(p);
            }
            for (x, dst) in rows[next % weights.len()].iter_mut().enumerate() {
                let mut a = 0i64;
                for (j, &w) in weights.iter().enumerate() {
                    a += i64::from(w)
                        * i64::from(light[(x + j).saturating_sub(radius).min(width - 1)]);
                }
                *dst = (a / sum) as i32;
            }
            next += 1;
        }
        vertical.fill(0);
        for (j, &w) in weights.iter().enumerate() {
            let pos = (y + j).saturating_sub(radius).min(height - 1);
            for (v, h) in vertical.iter_mut().zip(&rows[pos % weights.len()]) {
                *v += i64::from(w) * i64::from(*h);
            }
        }
        let start = y * width * 3;
        for (x, pixel) in px[start..start + width * 3].chunks_exact_mut(3).enumerate() {
            let v = luma(pixel);
            let dif = v - (vertical[x] / sum) as i32;
            let delta = gate(dif, gain[v as usize], ic.usm_noise_limit);
            // The three USMColFactor controls have no effect in this scanner path.
            for p in pixel.iter_mut() {
                *p = (i32::from(*p) + delta).clamp(0, 16383) as u16;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn noise_gate_handles_negative_differences_symmetrically() {
        assert_eq!(gate(10, 100, 8), 0);
        assert_eq!(gate(-512, 100, 8), -512);
        assert_eq!(gate(-448, 100, 8), -gate(448, 100, 8));
        assert_eq!(gate(11, -55, 0), -6);
    }
    #[test]
    fn only_color_negatives_reverse_the_gain_axis() {
        let pos = gain_table(150, 1088, false);
        let neg = gain_table(150, 1088, true);
        assert_eq!(pos[0], -100);
        assert_eq!(neg[0], 149);
        assert!(pos.iter().eq(neg.iter().rev()));
    }
    #[test]
    fn shadow_estimate_includes_lightness() {
        let mut ic = ImageCorrection {
            film_type: 0,
            usm_dark_limit: 7,
            ..Default::default()
        };
        let pipe = Pipeline {
            channel_luts: [89, 47, 83].map(|v| Box::new([v; 16384])),
        };
        let curve = LightnessCurve::new(21, true);
        assert_eq!(gain_pivot(&ic, &pipe, &curve), 685);
        ic.film_type = 1;
        assert_eq!(gain_pivot(&ic, &pipe, &curve), 448);
        ic.film_type = 2;
        assert_eq!(gain_pivot(&ic, &pipe, &curve), 448);
    }
    #[test]
    fn constant_raster_with_large_kernel_is_unchanged() {
        let ic = ImageCorrection {
            apply_usm: true,
            usm_amount: 150,
            usm_radius: 20,
            usm_dark_limit: 15,
            ..Default::default()
        };
        let mut px = [500, 1500, 2500].repeat(10);
        let expected = px.clone();
        sharpen(
            &mut px,
            5,
            &ic,
            &Pipeline::build(&ic),
            &LightnessCurve::new(0, false),
        );
        assert_eq!(px, expected);
    }
}
