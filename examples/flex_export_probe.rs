//! Emit unscaled 14-bit pipeline results for the T76–T83 comparison tool.
//! The header contains width, height, channel count and the Convert flag.
//! Little-endian u16 samples follow, with the low two bits zero, before ICC.
//! See docs/flexcolor-export-validation.md for the tested settings.
use fff_viewer::{
    color::flex::{
        curves::{ContrastCurve, Curve, GammaCurve},
        ColorCorrParams, ColorCorrection, Pipeline,
    },
    flexcolor::{EditHistory, ImageCorrection},
    tiff::TiffFile,
};
use std::{
    env,
    error::Error,
    io::{self, IsTerminal, Write},
    path::PathBuf,
};

#[path = "flex_export_probe/usm.rs"]
mod usm;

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
    assert!(a > 0.0 && a < MAX);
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
fn inversion(i: usize, enhanced: bool) -> u16 {
    let x = i as f64 / if enhanced { 17_700.0 } else { MAX };
    ((1.0 - x * x).powf(5.0) * MAX) as u16
}
// The channel controls and shared curve follow the existing NegativeCurve
// presets. Keep this experimental pipeline separate from viewer defaults.
fn negative(ic: &ImageCorrection) -> Pipeline {
    let gamma = GammaCurve::new(ic.gamma as f32);
    let contrast =
        ContrastCurve::with_enabled(ic.contrast as i8, ic.brightness as i8, ic.apply_sliders);
    // Gray[0] is not one of the three channel controls.
    let mean = (ic.gray[1] + ic.gray[2] + ic.gray[3]) / 3;
    let mut lut = Pipeline {
        channel_luts: std::array::from_fn(|_| Box::new([0; 16384])),
    };
    for (c, table) in lut.channel_luts.iter_mut().enumerate() {
        let ch = c + 1;
        let (lo, hi) = (ic.shadow[ch], ic.highlight[ch]);

        let factor = stored(MAX / (hi - lo) as f64);
        let pivot = [(107.5, 145.1), (139.9, 124.5), (146.7, 90.4)][c];
        for (i, dest) in table.iter_mut().enumerate() {
            let val = i64::from(inversion(i, ic.enhanced_shadow));
            if val <= lo {
                *dest = 0;
                continue;
            }
            if val >= hi {
                *dest = 16383;
                continue;
            }
            let mut v = ((val - lo) as f64 * factor) as u16;
            v = gamma.compute_single(v);
            if ic.film_type == 1 {
                v = quadratic(v, (158.7, 100.6));
                v = quadratic(v, pivot);
            }
            v = contrast.compute_single(v);
            *dest = quadratic(v, (ic.gray[ch] as f64, mean as f64));
        }
    }
    lut
}
fn mono(rgb: &[u16]) -> u16 {
    let g = f64::from(rgb[1]) * 0.7154;
    let r = f64::from(rgb[0]) * 0.2125;
    let b = f64::from(rgb[2]) * 0.0721;
    ((g + r) + b).min(MAX) as u16
}

fn validate(ic: &ImageCorrection) -> Result<ColorCorrection, &'static str> {
    if !matches!((ic.mode, ic.film_type), (1, 0) | (1, 1) | (5, 0) | (5, 2)) {
        return Err("unsupported mode or film type");
    }
    let cc = ColorCorrection::compile(&ColorCorrParams::from_image_correction(
        &ic.color_corr,
        ic.saturation,
        ic.apply_cc,
    ));
    if (ic.apply_usm && !usm::supported(ic))
        || ic.apply_cn_filter
        || ic.apply_dust
        || (ic.enhanced_shadow && ic.film_type == 0)
        || !ic.apply_histogram
        || !(1.0..=3.0).contains(&ic.gamma)
        || ic.film_curve != 4
        || ic.lightness != 0
        || !(-100..=100).contains(&ic.contrast)
        || !(-100..=100).contains(&ic.brightness)
        || (ic.apply_usm && (ic.contrast != 0 || ic.brightness != 0 || ic.gamma != 2.0))
        || (cc.enabled && (ic.mode != 1 || ic.apply_usm))
        || (ic.apply_cc
            && (!(-100..=100).contains(&ic.saturation)
                || ic.color_corr.len() != 36
                || ic.color_corr.iter().any(|v| !(-100..=100).contains(v))))
    {
        return Err("unsupported corrections for this experiment");
    }
    if ic.dot_color.get(..3) != Some(&[0; 3]) || ic.dot_color.get(7..10) != Some(&[255; 3]) {
        return Err("expected full-range output levels");
    }
    for c in 1..=3 {
        if !(0..ic.highlight[c]).contains(&ic.shadow[c])
            || ic.highlight[c] > 16383
            || !(1..=255).contains(&ic.gray[c])
        {
            return Err("unsupported levels or gray pivot");
        }
    }
    if ic.film_type == 0 && ic.gray[1..] != [128; 3] {
        return Err("expected neutral positive gray controls");
    }
    if !ic.apply_curves
        || ic.gradations.len() != 7
        || !ic.gradations.iter().all(|p| match p.as_slice() {
            [(0, 0, 1), (255, 255, 1)] => true,
            [(0, 0, 1), (1..=254, 0..=255, 1), (255, 255, 1)] => ic.film_type == 0 && ic.mode == 1,
            _ => false,
        })
    {
        return Err("expected straight gradations or one interior point per RGB positive curve");
    }
    Ok(cc)
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let path = PathBuf::from(args.next().ok_or("expected one FFF path")?);
    let stdout = io::stdout();
    if args.next().is_some() || stdout.is_terminal() {
        return Err("use verify_flex_export.py or pipe binary stdout".into());
    }
    let f = TiffFile::open(&path).map_err(|e| format!("cannot open FFF: {e}"))?;
    let history = EditHistory::parse_from_tiff(&f).ok_or("missing edit history")?;
    let ic = &history
        .settings
        .get(history.current_index)
        .ok_or("invalid history index")?
        .correction;
    let cc = validate(ic)?;
    let pipeline = if ic.film_type == 0 {
        Pipeline::build(ic)
    } else {
        negative(ic)
    };
    let image = f.decode_for_export().ok_or("cannot decode FFF")?;
    let native = image.as_rgb16().ok_or("expected RGB16 input")?;
    if native.is_empty() {
        return Err("empty image".into());
    }
    let channels = if ic.mode == 5 { 1 } else { 3 };
    let mut out = io::BufWriter::new(stdout.lock());
    writeln!(
        out,
        "{} {} {} {}",
        native.width(),
        native.height(),
        channels,
        u8::from(ic.convert)
    )?;
    let width = native.width() as usize;
    if ic.apply_usm && ic.usm_amount != 0 {
        usm::write_rgb(
            &mut out,
            native.as_raw(),
            width,
            &pipeline,
            ic.usm_amount,
            ic.usm_radius,
        )?;
        out.flush()?;
        return Ok(());
    }
    let mut row = vec![0; 3 * width];
    let mut packed = Vec::with_capacity(width * channels * 2);
    for line in native.as_raw().chunks_exact(width * 3) {
        for (dest, src) in row.iter_mut().zip(line) {
            *dest = src >> 2;
        }
        pipeline.apply_14bit_rgb(&mut row);
        cc.apply_14bit_rgb(&mut row);
        packed.clear();
        if channels == 1 {
            packed.extend(row.chunks(3).flat_map(|p| (mono(p) << 2).to_le_bytes()));
        } else {
            packed.extend(row.iter().flat_map(|v| (v << 2).to_le_bytes()));
        }
        out.write_all(&packed)?;
    }
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounds() {
        assert_eq!(
            (
                inversion(0, false),
                inversion(1, false),
                inversion(16383, false)
            ),
            (16383, 16382, 0)
        );
    }
    #[test]
    fn enhanced_shadow_uses_extended_scale() {
        assert_eq!(inversion(8192, false), 3886);
        assert_eq!(inversion(8192, true), 4908);
        assert_eq!(inversion(12288, true), 611);
    }
    #[test]
    fn gray_weights() {
        assert_eq!(mono(&[8854, 0, 0]), 1881);
        assert_eq!(mono(&[0, 8854, 0]), 6334);
        assert_eq!(mono(&[0, 0, 8854]), 638);
    }
    #[test]
    fn rounding() {
        assert_eq!(quadratic(16218, (146.7, 90.4)), 16050);
        assert_eq!(quadratic(5312, (83., 71.)), 4544);
    }
}
