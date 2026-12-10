use crate::{DevicePixels, Size, size};

const CHANNELS: usize = 4;
const ALPHA: usize = 3;

pub(crate) fn mip_level(source: Size<DevicePixels>, target: Size<DevicePixels>) -> u32 {
    if source.width.0 <= 0 || source.height.0 <= 0 || target.width.0 <= 0 || target.height.0 <= 0 {
        return 0;
    }
    let width_scale = target.width.0 as f32 / source.width.0 as f32;
    let height_scale = target.height.0 as f32 / source.height.0 as f32;
    let scale = width_scale.min(height_scale);
    if scale >= 1.0 {
        return 0;
    }
    let level = (-scale.log2()).round();
    if level <= 0.0 { 0 } else { level as u32 }
}

pub(crate) fn downscale_image(
    bytes: &[u8],
    source: Size<DevicePixels>,
    target: Size<DevicePixels>,
) -> Vec<u8> {
    let source_width = source.width.0.max(1) as usize;
    let source_height = source.height.0.max(1) as usize;
    let target_width = target.width.0.max(1) as usize;
    let target_height = target.height.0.max(1) as usize;

    let mut level_pixels = premultiplied(bytes);
    let mut level_width = source_width;
    let mut level_height = source_height;
    for _ in 0..mip_level(source, target) {
        if level_width == 1 && level_height == 1 {
            break;
        }
        let (pixels, width, height) = halve(&level_pixels, level_width, level_height);
        level_pixels = pixels;
        level_width = width;
        level_height = height;
    }

    let resampled = bilinear(
        &level_pixels,
        level_width,
        level_height,
        target_width,
        target_height,
    );
    straight(&resampled)
}

pub(crate) fn scaled_size(
    image_size: Size<crate::Pixels>,
    scale_factor: f32,
) -> Size<DevicePixels> {
    size(
        DevicePixels((image_size.width.0 * scale_factor).round().max(1.0) as i32),
        DevicePixels((image_size.height.0 * scale_factor).round().max(1.0) as i32),
    )
}

fn premultiplied(bytes: &[u8]) -> Vec<f32> {
    let mut pixels = Vec::with_capacity(bytes.len());
    for pixel in bytes.chunks_exact(CHANNELS) {
        let alpha = pixel[ALPHA] as f32 / 255.0;
        pixels.push(pixel[0] as f32 * alpha);
        pixels.push(pixel[1] as f32 * alpha);
        pixels.push(pixel[2] as f32 * alpha);
        pixels.push(pixel[ALPHA] as f32);
    }
    pixels
}

fn straight(pixels: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(pixels.len());
    for pixel in pixels.chunks_exact(CHANNELS) {
        let alpha = pixel[ALPHA];
        let unpremultiply = |channel: f32| {
            if alpha <= 0.0 {
                0
            } else {
                (channel * 255.0 / alpha).round().clamp(0.0, 255.0) as u8
            }
        };
        bytes.push(unpremultiply(pixel[0]));
        bytes.push(unpremultiply(pixel[1]));
        bytes.push(unpremultiply(pixel[2]));
        bytes.push(alpha.round().clamp(0.0, 255.0) as u8);
    }
    bytes
}

fn taps(source_length: usize) -> &'static [(usize, f32)] {
    const SINGLE: [(usize, f32); 1] = [(0, 1.0)];
    const EVEN: [(usize, f32); 2] = [(0, 0.5), (1, 0.5)];
    const ODD: [(usize, f32); 3] = [(0, 0.25), (1, 0.5), (2, 0.25)];
    if source_length == 1 {
        &SINGLE
    } else if source_length.is_multiple_of(2) {
        &EVEN
    } else {
        &ODD
    }
}

fn halve(pixels: &[f32], width: usize, height: usize) -> (Vec<f32>, usize, usize) {
    let next_width = (width / 2).max(1);
    let next_height = (height / 2).max(1);
    let mut next = vec![0.0; next_width * next_height * CHANNELS];
    for destination_y in 0..next_height {
        let row_start = if height == 1 { 0 } else { destination_y * 2 };
        for destination_x in 0..next_width {
            let column_start = if width == 1 { 0 } else { destination_x * 2 };
            let destination = (destination_y * next_width + destination_x) * CHANNELS;
            for &(row_offset, row_weight) in taps(height) {
                let source_y = (row_start + row_offset).min(height - 1);
                for &(column_offset, column_weight) in taps(width) {
                    let source_x = (column_start + column_offset).min(width - 1);
                    let source = (source_y * width + source_x) * CHANNELS;
                    let weight = row_weight * column_weight;
                    for channel in 0..CHANNELS {
                        next[destination + channel] += pixels[source + channel] * weight;
                    }
                }
            }
        }
    }
    (next, next_width, next_height)
}

fn bilinear(
    pixels: &[f32],
    width: usize,
    height: usize,
    target_width: usize,
    target_height: usize,
) -> Vec<f32> {
    if width == target_width && height == target_height {
        return pixels.to_vec();
    }
    let mut output = vec![0.0; target_width * target_height * CHANNELS];
    let x_ratio = width as f32 / target_width as f32;
    let y_ratio = height as f32 / target_height as f32;
    for target_y in 0..target_height {
        let source_y = ((target_y as f32 + 0.5) * y_ratio - 0.5).clamp(0.0, (height - 1) as f32);
        let top = source_y.floor() as usize;
        let bottom = (top + 1).min(height - 1);
        let vertical = source_y - top as f32;
        for target_x in 0..target_width {
            let source_x = ((target_x as f32 + 0.5) * x_ratio - 0.5).clamp(0.0, (width - 1) as f32);
            let left = source_x.floor() as usize;
            let right = (left + 1).min(width - 1);
            let horizontal = source_x - left as f32;
            let destination = (target_y * target_width + target_x) * CHANNELS;
            for channel in 0..CHANNELS {
                let sample = |x: usize, y: usize| pixels[(y * width + x) * CHANNELS + channel];
                let upper =
                    sample(left, top) * (1.0 - horizontal) + sample(right, top) * horizontal;
                let lower =
                    sample(left, bottom) * (1.0 - horizontal) + sample(right, bottom) * horizontal;
                output[destination + channel] = upper * (1.0 - vertical) + lower * vertical;
            }
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device_size(width: i32, height: i32) -> Size<DevicePixels> {
        size(DevicePixels(width), DevicePixels(height))
    }

    #[test]
    fn mip_level_rounds_to_the_nearest_level() {
        assert_eq!(mip_level(device_size(128, 128), device_size(48, 48)), 1);
        assert_eq!(mip_level(device_size(128, 128), device_size(100, 100)), 0);
        assert_eq!(mip_level(device_size(128, 128), device_size(32, 32)), 2);
        assert_eq!(mip_level(device_size(128, 128), device_size(23, 23)), 2);
        assert_eq!(mip_level(device_size(128, 128), device_size(22, 22)), 3);
        assert_eq!(mip_level(device_size(128, 64), device_size(32, 48)), 2);
        assert_eq!(mip_level(device_size(64, 64), device_size(128, 128)), 0);
    }

    #[test]
    fn halving_even_sizes_averages_each_two_by_two_block() {
        let pixels = [
            0.0, 0.0, 0.0, 255.0, 100.0, 100.0, 100.0, 255.0, 200.0, 200.0, 200.0, 255.0, 40.0,
            40.0, 40.0, 255.0,
        ];
        let (halved, width, height) = halve(&pixels, 2, 2);
        assert_eq!((width, height), (1, 1));
        assert_eq!(halved, vec![85.0, 85.0, 85.0, 255.0]);
    }

    #[test]
    fn halving_odd_sizes_uses_the_one_two_one_kernel() {
        let row = [
            0.0, 0.0, 0.0, 255.0, 100.0, 100.0, 100.0, 255.0, 200.0, 200.0, 200.0, 255.0,
        ];
        let (halved, width, height) = halve(&row, 3, 1);
        assert_eq!((width, height), (1, 1));
        assert_eq!(halved, vec![100.0, 100.0, 100.0, 255.0]);
    }

    #[test]
    fn transparent_pixels_do_not_darken_their_neighbors() {
        let bytes = [10, 20, 30, 255, 0, 0, 0, 0, 10, 20, 30, 255, 0, 0, 0, 0];
        let downscaled = downscale_image(&bytes, device_size(2, 2), device_size(1, 1));
        assert_eq!(downscaled, vec![10, 20, 30, 128]);
    }

    #[test]
    fn a_thin_line_survives_a_large_downscale() {
        let width = 128;
        let height = 128;
        let mut bytes = vec![0u8; width * height * CHANNELS];
        for y in 0..height {
            for x in 0..width {
                let offset = (y * width + x) * CHANNELS;
                bytes[offset + ALPHA] = 255;
                if x == 70 {
                    bytes[offset] = 255;
                    bytes[offset + 1] = 255;
                    bytes[offset + 2] = 255;
                }
            }
        }
        let downscaled = downscale_image(&bytes, device_size(128, 128), device_size(48, 48));
        assert_eq!(downscaled.len(), 48 * 48 * CHANNELS);
        let brightest_column = (0..48)
            .map(|x| downscaled[(24 * 48 + x) * CHANNELS] as u32)
            .max()
            .unwrap_or_default();
        assert!(brightest_column > 0);
        let total: u32 = (0..48)
            .map(|x| downscaled[(24 * 48 + x) * CHANNELS] as u32)
            .sum();
        let expected = 255.0 * 48.0 / 128.0;
        assert!((total as f32 - expected).abs() < expected * 0.35, "{total}");
    }
}
