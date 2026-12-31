//! T80 experiment for neutral RGB16 ramps, edges and impulses.
//! Apply after the channel LUTs and before scaling from 14 bits to 16.
//! This does not change the viewer's sharpening defaults.

use fff_viewer::{color::flex::Pipeline, flexcolor::ImageCorrection};
use std::io::{self, Write};

pub(super) fn supported(ic: &ImageCorrection) -> bool {
    ic.mode == 1
        && ic.film_type == 0
        && !ic.apply_cc
        && !ic.convert
        && ic.usm_dark_limit == 10
        && ic.usm_noise_limit == 0
        && ic.usm_col_factor == [100; 3]
        && matches!(
            (ic.usm_amount, ic.usm_radius),
            (0 | 50 | 100, 10) | (100, 5 | 20)
        )
}

// Observed integer weights for the tested radii, including truncation.
// The 7-tap kernel and its sum (35038) were also checked during replay.
fn kernel(radius: i64) -> &'static [i32] {
    match radius {
        5 => &[183, 10000, 183],
        10 => &[3678, 10000, 3678],
        20 => &[1053, 3678, 7788, 10000, 7788, 3678, 1053],
        _ => unreachable!("unsupported USM radius"),
    }
}

fn luma(p: &[u16]) -> i32 {
    (298 * i32::from(p[0]) + 587 * i32::from(p[1]) + 114 * i32::from(p[2])) / 1000
}

// Single-precision stores in the two quadratics matter near integer steps.
// DarkLimit = 10. A zero amount bypasses this function entirely.
fn gain_table(amount: i64) -> Vec<i32> {
    let stored = |v: f64| f64::from(v as f32);
    let scale = (100 + amount) as f64 / 16384.0;
    let x = 10.0 * 64.0;
    let y = stored((100.0 / scale).min(10000.0));
    let left = stored((3.0 * x - y) / (x * x));
    let slope = stored(2.0 * y / x - 3.0);
    let span = 16383.0 - x;
    let right = stored((16383.0 - y - 3.0 * span) / (span * span));
    (0..16384)
        .map(|i| {
            let t = f64::from(i);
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

struct Row {
    rgb: Vec<u16>,
    light: Vec<i32>,
    horizontal: Vec<i32>,
}

impl Row {
    fn load(&mut self, src: &[u16], pipeline: &Pipeline, weights: &[i32], sum: i32) {
        for (dst, sample) in self.rgb.iter_mut().zip(src) {
            *dst = sample >> 2;
        }
        pipeline.apply_14bit_rgb(&mut self.rgb);
        for (v, p) in self.light.iter_mut().zip(self.rgb.chunks_exact(3)) {
            *v = luma(p);
        }
        let last = self.light.len() - 1;
        for (x, dst) in self.horizontal.iter_mut().enumerate() {
            let mut total = 0;
            for (i, w) in weights.iter().enumerate() {
                let pos = (x + i).saturating_sub(weights.len() / 2).min(last);
                total += self.light[pos] * w;
            }
            *dst = total / sum;
        }
    }
}

pub(super) fn write_rgb(
    out: &mut impl Write,
    pixels: &[u16],
    width: usize,
    pipeline: &Pipeline,
    amount: i64,
    setting: i64,
) -> io::Result<()> {
    let weights = kernel(setting);
    let sum: i32 = weights.iter().sum();
    let gain = gain_table(amount);
    let count = weights.len();
    let radius = count / 2;
    let height = pixels.len() / (3 * width);
    // Only the rows needed by the vertical filter must stay live.
    let mut rows: Vec<_> = (0..count)
        .map(|_| Row {
            rgb: vec![0; width * 3],
            light: vec![0; width],
            horizontal: vec![0; width],
        })
        .collect();
    let mut next = 0;
    let mut vertical = vec![0; width];
    let mut packed = Vec::with_capacity(width * 6);
    for y in 0..height {
        while next < height && next <= y + radius {
            let start = next * width * 3;
            rows[next % count].load(&pixels[start..start + width * 3], pipeline, weights, sum);
            next += 1;
        }
        vertical.fill(0);
        for (i, w) in weights.iter().enumerate() {
            let pos = (y + i).saturating_sub(radius).min(height - 1);
            for (v, h) in vertical.iter_mut().zip(&rows[pos % count].horizontal) {
                *v += w * h;
            }
        }
        let row = &rows[y % count];
        packed.clear();
        for (x, rgb) in row.rgb.chunks_exact(3).enumerate() {
            let v = row.light[x];
            let delta = (v - vertical[x] / sum) * gain[v as usize] / 100;
            for sample in rgb {
                let adjusted = (i32::from(*sample) + delta).clamp(0, 16383) as u16;
                packed.extend_from_slice(&(adjusted << 2).to_le_bytes());
            }
        }
        out.write_all(&packed)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sharpening_luma_has_its_own_weights() {
        assert_eq!(luma(&[1000, 0, 0]), 298);
        assert_eq!(luma(&[0, 1000, 0]), 587);
        assert_eq!(luma(&[0, 0, 1000]), 114);
        assert_eq!(luma(&[1000; 3]), 999);
    }

    #[test]
    fn sharp_step_and_impulse_match_neutral_export() {
        let pipeline = Pipeline {
            channel_luts: std::array::from_fn(|_| Box::new(std::array::from_fn(|i| i as u16))),
        };
        let width = 15;
        let render = |pixels: &[u16], amount, radius| {
            let mut buf = Vec::new();
            write_rgb(&mut buf, pixels, width, &pipeline, amount, radius).unwrap();
            buf.chunks_exact(2)
                .map(|v| u16::from_le_bytes([v[0], v[1]]))
                .collect::<Vec<_>>()
        };

        // One row exercises both top and bottom border replication.
        let mut step = vec![20000; width * 3];
        step[7 * 3..].fill(44000);
        let mut pulse = vec![32000; width * width * 3];
        let center = (7 * width + 7) * 3;
        pulse[center..center + 3].fill(44000);
        for (amount, radius, low, high, peak) in [
            (100, 5, 19580, 44424, 44836),
            (50, 10, 17460, 46540, 48004),
            (100, 10, 14920, 49084, 52012),
            (100, 20, 11436, 52568, 55012),
        ] {
            let edge = render(&step, amount, radius);
            assert_eq!(&edge[18..24], &[low, low, low, high, high, high]);
            let impulse = render(&pulse, amount, radius);
            assert_eq!(&impulse[center..center + 3], &[peak; 3]);
            assert_eq!(&impulse[..3], &[32000; 3]);
            assert_eq!(&impulse[impulse.len() - 3..], &[32000; 3]);
        }
    }

    #[test]
    fn amount_changes_the_dark_curve() {
        let full = gain_table(100);
        let half = gain_table(50);
        assert_eq!(
            (full[0], full[640], full[3944], full[16383]),
            (-100, 0, 100, 99)
        );
        assert_eq!((half[0], half[640]), (-100, -8));
    }
}
