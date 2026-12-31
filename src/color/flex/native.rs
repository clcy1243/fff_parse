//! Common scanner path for previews and TIFF exports.
pub use super::pipeline::BatchCurves;
use super::{sharpen, ColorCorrParams, ColorCorrection, LightnessCurve, Pipeline};
use crate::flexcolor::ImageCorrection;

pub fn apply_rgb14(px: &mut [u16], width: usize, ic: &ImageCorrection) {
    apply_with_pipeline(px, width, ic, &Pipeline::build(ic));
}

fn apply_with_pipeline(px: &mut [u16], width: usize, ic: &ImageCorrection, pipe: &Pipeline) {
    prepare_samples(px, width, ic);
    pipe.apply_14bit_rgb(px);
    ColorCorrection::compile(&ColorCorrParams::from_image_correction(
        &ic.color_corr,
        ic.saturation,
        ic.apply_cc,
    ))
    .apply_14bit_rgb(px);
    let lightness = LightnessCurve::new(ic.lightness.clamp(0, 100) as i16, ic.apply_sliders);
    lightness.apply_14bit_rgb(px);
    sharpen::sharpen(px, width, ic, pipe, &lightness);
}

fn prepare_samples(px: &mut [u16], width: usize, ic: &ImageCorrection) {
    for v in px.iter_mut() {
        *v >>= 2;
    }
    if ic.apply_dust {
        let ppi = ic.geometry.scanner_ppi.unwrap_or(1600);
        let radius = (usize::from(ppi) + 225) / 450;
        super::dust::clean(px, width, ic.dust_level, radius);
    }
}
pub fn mono(p: &[u16]) -> u16 {
    (f64::from(p[1]) * 0.7154 + f64::from(p[0]) * 0.2125 + f64::from(p[2]) * 0.0721) as u16
}

/// Crop and resample in scanner space before the tone and spatial filters.
pub fn scanner(img: image::DynamicImage, ic: &ImageCorrection) -> image::DynamicImage {
    scanner_in_batch(img, ic, &mut BatchCurves::default())
}

pub fn scanner_in_batch(
    img: image::DynamicImage,
    ic: &ImageCorrection,
    batch: &mut BatchCurves,
) -> image::DynamicImage {
    let mut img = crop_samples(img, ic);
    let width = img.width() as usize;
    apply_with_pipeline(img.as_mut(), width, ic, &batch.build(ic));
    for v in img.as_mut() {
        *v <<= 2;
    }
    image::DynamicImage::ImageRgb16(orient(img, ic))
}

type SampleImage = image::ImageBuffer<image::Rgb<u16>, Vec<u16>>;

/// Histogram and eyedropper share the scanner's pre-level samples and
/// the screen coordinate system, including the legacy column packing.
/// Values are 14-bit, after polarity conversion and before normalization.
pub fn level_samples(img: image::DynamicImage, ic: &ImageCorrection) -> SampleImage {
    let mut img = crop_samples(img, ic);
    let width = img.width() as usize;
    prepare_samples(img.as_mut(), width, ic);
    let table: Vec<_> = (0..16384)
        .map(|i| super::pipeline::scanner_input(i, ic.film_type != 0, ic.enhanced_shadow))
        .collect();
    for code in img.as_mut() {
        *code = table[usize::from((*code).min(16383))];
    }
    orient(img, ic)
}

fn crop_samples(img: image::DynamicImage, ic: &ImageCorrection) -> SampleImage {
    let mut img = img.into_rgb16();
    let geometry = &ic.geometry;
    let [l, t, r, b] = geometry.crop_cm;
    if r > l && b > t && geometry.resolution > 0. && img.width() > 0 && img.height() > 0 {
        let scale = geometry.resolution / 2.54;
        let x = ((l * scale).round() as u32).min(img.width() - 1);
        let y = ((t * scale).round() as u32).min(img.height() - 1);
        let w = (((r - l) * scale).round() as u32).clamp(1, img.width() - x);
        let h = (((b - t) * scale).round() as u32).clamp(1, img.height() - y);
        img = image::imageops::crop_imm(&img, x, y, w, h).to_image();
    }
    if geometry.zoom == 50. && img.width() >= 2 && img.height() >= 2 {
        let src = &img;
        img = image::ImageBuffer::from_fn(src.width() / 2, src.height() / 2, |x, y| {
            let p = [
                src.get_pixel(x * 2, y * 2),
                src.get_pixel(x * 2 + 1, y * 2),
                src.get_pixel(x * 2, y * 2 + 1),
                src.get_pixel(x * 2 + 1, y * 2 + 1),
            ];
            image::Rgb(std::array::from_fn(|i| {
                p.iter().map(|q| u32::from(q[i] >> 2)).sum::<u32>() as u16 & !3
            }))
        });
    }

    img
}

fn orient(mut img: SampleImage, ic: &ImageCorrection) -> SampleImage {
    let geometry = &ic.geometry;
    if geometry.mirror {
        image::imageops::flip_horizontal_in_place(&mut img);
    }
    if matches!(geometry.rotation, 2 | 3) {
        // This legacy TIFF writer keeps the pre-rotation width and height
        // even though it serializes columns from bottom to top.
        let (w, h) = img.dimensions();
        let rotated = image::imageops::rotate90(&img);
        img = image::ImageBuffer::from_raw(w, h, rotated.into_raw()).unwrap();
    }
    img
}

use super::icm;
use image::DynamicImage;
use std::path::Path;
use tiff_writer::{
    encoder::{colortype as ct, TiffEncoder},
    tags::Tag,
};

fn grayscale(ic: &ImageCorrection) -> bool {
    matches!(ic.mode, 2 | 3 | 5)
}

fn separate(px: &[u16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(px.len() / 3 * 4);
    for p in px.chunks_exact(3) {
        let mut cmy = [0u8; 3];
        for (d, v) in cmy.iter_mut().zip(p) {
            *d = 255 - (*v >> 8) as u8;
        }
        let k = cmy[0].min(cmy[1]).min(cmy[2]);
        out.extend(cmy.map(|v| v - k / 20));
        out.push(k);
    }
    out
}

fn gray_source(ic: &ImageCorrection) -> Result<Vec<u8>, String> {
    match ic.input_profile_name.as_deref() {
        Some("Flextight X5 & 949" | "Flextight X5 & 949.icc") => Ok(icm::gray_source(0x01ff)),
        Some("Flextight Input" | "Flextight Input.icc") => Ok(icm::gray_source(0x01cc)),
        _ => Err("No calibrated monochrome source for the selected profile".into()),
    }
}

fn output_profile(ic: &ImageCorrection) -> Result<Vec<u8>, String> {
    if grayscale(ic) {
        icm::profile(ic.gray_profile_name.as_deref(), b"GRAY")
    } else if ic.mode == 4 {
        icm::profile(ic.cmyk_profile_name.as_deref(), b"CMYK")
    } else {
        icm::profile(ic.rgb_profile_name.as_deref(), b"RGB ")
    }
}

fn finish(
    img: DynamicImage,
    ic: &ImageCorrection,
    preview: bool,
) -> Result<(DynamicImage, Option<Vec<u8>>, Option<Vec<u8>>), String> {
    let mono_out = grayscale(ic);
    let cmyk = ic.mode == 4 && !preview;
    let mut im = img.into_rgb16();
    let (w, h) = im.dimensions();
    let mut pixels = if mono_out {
        im.as_mut()
            .chunks_exact_mut(3)
            .map(|p| {
                for v in p.iter_mut() {
                    *v >>= 2;
                }
                mono(p) << 2
            })
            .collect()
    } else {
        im.into_raw()
    };
    let mut inks = None;
    let input = || {
        if mono_out {
            gray_source(ic)
        } else {
            icm::profile(ic.input_profile_name.as_deref(), b"RGB ")
        }
    };
    let mut embed = None;
    let gray_target_missing = mono_out && ic.gray_profile_name.as_deref().unwrap_or("").is_empty();
    if ic.convert && !gray_target_missing && (!preview || ic.mode != 4) && ic.mode != 3 {
        let source = input()?;
        let target = output_profile(ic)?;
        let n = if mono_out { 1 } else { 3 };
        inks = icm::translate(&mut pixels, n, if cmyk { 4 } else { n }, &source, &target)?;
        if !preview && ic.embed_profile {
            embed = Some(target);
        }
    } else if !preview && ic.embed_profile && !cmyk && ic.mode != 3 {
        embed = input().ok();
    }
    if cmyk && inks.is_none() {
        inks = Some(separate(&pixels));
    }
    let out = match ic.mode {
        0 => DynamicImage::ImageRgb8(
            image::ImageBuffer::from_raw(w, h, pixels.iter().map(|x| (x >> 8) as u8).collect())
                .unwrap(),
        ),
        2 | 3 => DynamicImage::ImageLuma8(
            image::ImageBuffer::from_raw(
                w,
                h,
                pixels
                    .iter()
                    .map(|x| {
                        let y = (x >> 8) as u8;
                        if ic.mode == 3 {
                            if i64::from(y) > ic.threshold {
                                255
                            } else {
                                0
                            }
                        } else {
                            y
                        }
                    })
                    .collect(),
            )
            .unwrap(),
        ),
        5 => DynamicImage::ImageLuma16(image::ImageBuffer::from_raw(w, h, pixels).unwrap()),
        1 | 4 => DynamicImage::ImageRgb16(image::ImageBuffer::from_raw(w, h, pixels).unwrap()),
        _ => return Err(format!("Unsupported FlexColor mode {}", ic.mode)),
    };
    Ok((out, inks, embed))
}

/// Histogram handles on the screen are bytes. Exports keep the full
/// 14-bit endpoints from the embedded history.
pub fn display_scanner(img: DynamicImage, ic: &ImageCorrection) -> DynamicImage {
    let mut display = ic.clone();
    for level in display
        .shadow
        .iter_mut()
        .chain(display.highlight.iter_mut())
    {
        *level = (*level).clamp(0, 16383) & !63;
    }
    scanner(img, &display)
}

/// Convert adjusted scanner values to monitor RGB before uploading a
/// texture. Export conversion and embedding flags do not select the monitor.
pub fn display(img: DynamicImage, ic: &ImageCorrection) -> Result<DynamicImage, String> {
    #[cfg(windows)]
    if matches!(ic.mode, 0 | 1 | 2 | 5)
        && ic
            .input_profile_name
            .as_deref()
            .is_some_and(|s| !s.is_empty())
    {
        let target = icm::display_profile()?;
        let mut rgb = img.into_rgb16();
        if grayscale(ic) {
            let mut gray: Vec<_> = rgb
                .as_raw()
                .chunks_exact(3)
                .map(|p| mono(&[p[0] >> 2, p[1] >> 2, p[2] >> 2]) << 2)
                .collect();
            let converted = icm::gray_to_display(&mut gray, &gray_source(ic)?, &target)?;
            for (pixel, converted) in rgb
                .as_mut()
                .chunks_exact_mut(3)
                .zip(converted.chunks_exact(3))
            {
                pixel.fill(mono(&[converted[0] >> 2, converted[1] >> 2, converted[2] >> 2]) << 2);
            }
        } else {
            let source = icm::profile(ic.input_profile_name.as_deref(), b"RGB ")?;
            icm::translate(rgb.as_mut(), 3, 3, &source, &target)?;
        }
        return Ok(DynamicImage::ImageRgb16(rgb));
    }
    preview(img, ic)
}

pub fn preview(img: DynamicImage, ic: &ImageCorrection) -> Result<DynamicImage, String> {
    let (v, _, _) = finish(img, ic, true)?;
    Ok(v)
}

/// Write a single TIFF. 'img' already contains the scanner and manual adjustments.
pub fn write_tiff(
    img: DynamicImage,
    ic: &ImageCorrection,
    dst: &Path,
    create_new: bool,
) -> Result<(), String> {
    let (image, inks, icc) = finish(img, ic, false)?;
    let (w, h) = (image.width(), image.height());
    let f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .create_new(create_new)
        .open(dst)
        .map_err(|e| e.to_string())?;
    let mut file = std::io::BufWriter::new(f);
    let dpi = ic.geometry.resolution;
    let density = if dpi.is_finite() && dpi > 0. && dpi < 262144. {
        Some(tiff_writer::encoder::Rational {
            n: (dpi * 16384.).round() as u32,
            d: 16384,
        })
    } else {
        None
    };
    {
        let mut enc = TiffEncoder::new(&mut file).map_err(|e| e.to_string())?;
        macro_rules! write {
            ($ct:ty,$bytes:expr) => {{
                let mut im = enc.new_image::<$ct>(w, h).map_err(|e| e.to_string())?;
                if let Some(d) = density {
                    im.resolution(tiff_writer::tags::ResolutionUnit::Inch, d);
                }
                if let Some(b) = icc.as_deref() {
                    im.encoder()
                        .write_tag(Tag::IccProfile, b)
                        .map_err(|e| e.to_string())?;
                }
                im.write_data($bytes).map_err(|e| e.to_string())?;
            }};
        }
        if ic.mode == 3 {
            let row_bytes = (w as usize).div_ceil(8);
            let mut bits = vec![0u8; row_bytes * h as usize];
            for (y, row) in image.as_luma8().unwrap().rows().enumerate() {
                for (x, p) in row.enumerate() {
                    if p[0] != 0 {
                        bits[y * row_bytes + x / 8] |= 128 >> (x % 8);
                    }
                }
            }
            let mut d = enc.image_directory().map_err(|e| e.to_string())?;
            let offset = d.write_data(bits.as_slice()).map_err(|e| e.to_string())?;
            let off = u32::try_from(offset).map_err(|e| e.to_string())?;
            let count = u32::try_from(bits.len()).map_err(|e| e.to_string())?;
            for (tag, v) in [
                (Tag::ImageWidth, w),
                (Tag::ImageLength, h),
                (Tag::StripOffsets, off),
                (Tag::RowsPerStrip, h),
                (Tag::StripByteCounts, count),
            ] {
                d.write_tag(tag, v).map_err(|e| e.to_string())?;
            }
            for tag in [
                Tag::BitsPerSample,
                Tag::PhotometricInterpretation,
                Tag::SamplesPerPixel,
                Tag::Compression,
            ] {
                d.write_tag(tag, 1u16).map_err(|e| e.to_string())?;
            }
            if let Some(v) = density {
                d.write_tag(Tag::XResolution, v.clone())
                    .map_err(|e| e.to_string())?;
                d.write_tag(Tag::YResolution, v)
                    .map_err(|e| e.to_string())?;
                d.write_tag(Tag::ResolutionUnit, 2u16)
                    .map_err(|e| e.to_string())?;
            }
            d.finish().map_err(|e| e.to_string())?;
        } else if let Some(v) = inks {
            write!(ct::CMYK8, &v);
        } else {
            match image {
                DynamicImage::ImageRgb8(v) => write!(ct::RGB8, v.as_raw()),
                DynamicImage::ImageRgb16(v) => write!(ct::RGB16, v.as_raw()),
                DynamicImage::ImageLuma8(v) => write!(ct::Gray8, v.as_raw()),
                DynamicImage::ImageLuma16(v) => write!(ct::Gray16, v.as_raw()),
                _ => return Err("Unexpected native raster".into()),
            }
        }
    }
    std::io::Write::flush(&mut file).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};

    fn neutral(mode: i64) -> ImageCorrection {
        ImageCorrection {
            mode,
            gamma: 2.,
            ..ImageCorrection::default()
        }
    }
    fn row(v: &[u16]) -> DynamicImage {
        DynamicImage::ImageRgb16(ImageBuffer::from_fn(v.len() as u32, 1, |x, _| {
            Rgb([v[x as usize]; 3])
        }))
    }
    #[test]
    fn level_samples_keep_display_coordinates_and_negative_polarity() {
        let values = [0, 4000, 16000, 32000];
        let mut ic = neutral(1);
        ic.geometry.mirror = true;
        let v = level_samples(row(&values), &ic);
        assert_eq!(
            v.pixels().map(|p| p[1]).collect::<Vec<_>>(),
            [8000, 4000, 1000, 0]
        );
        ic.film_type = 1;
        let n = level_samples(row(&values), &ic);
        assert_eq!(n[(3, 0)][0], 16383);
        assert!(n[(0, 0)][0] < n[(1, 0)][0]);
    }

    #[test]
    fn scanner_preserves_two_low_zero_bits() {
        let x = scanner(row(&[0, 3, 4, 12345, 65535]), &neutral(1)).into_rgb16();
        assert_eq!(
            x.pixels().map(|p| p[1]).collect::<Vec<_>>(),
            [0, 0, 4, 12344, 65532]
        );
    }
    #[test]
    fn display_histogram_does_not_change_export_levels() {
        let mut ic = neutral(1);
        ic.apply_histogram = true;
        ic.gray = [128; 4];
        ic.highlight = [16383; 4];
        let src = row(&[32768, 65280]);
        let display = display_scanner(src.clone(), &ic).into_rgb16();
        let export = scanner(src, &ic).into_rgb16();
        assert_eq!(display.get_pixel(0, 0)[0], 8223 << 2);
        assert_eq!(display.get_pixel(1, 0)[0], 16383 << 2);
        assert_eq!(export.get_pixel(0, 0)[0], 32768);
    }
    #[test]
    fn clockwise_stream_preserves_the_output_shape() {
        let src = DynamicImage::ImageRgb16(ImageBuffer::from_fn(3, 2, |x, y| {
            Rgb([((x + y * 3) * 4) as u16; 3])
        }));
        for code in [2, 3] {
            let mut ic = neutral(1);
            ic.geometry.rotation = code;
            let img = scanner(src.clone(), &ic).into_rgb16();
            assert_eq!(img.dimensions(), (3, 2));
            assert_eq!(
                img.pixels().map(|p| p[0]).collect::<Vec<_>>(),
                [12, 0, 16, 4, 20, 8]
            );
        }
    }
    #[test]
    fn binary_threshold_is_strict() {
        let mut ic = neutral(3);
        ic.threshold = 100;
        let img = preview(row(&[99 << 8, 100 << 8, 101 << 8]), &ic)
            .unwrap()
            .into_luma8();
        assert_eq!(img.as_raw(), &[0, 0, 255]);
    }
    #[test]
    fn cmyk_without_conversion_uses_black_component() {
        assert_eq!(
            separate(&[0xffff, 0xffff, 0xffff, 0, 0, 0, 0xff00, 0, 0]),
            [0, 0, 0, 0, 243, 243, 243, 255, 0, 255, 255, 0]
        );
    }
}
