use crate::text_system::glyph_blur::blur_alpha_mask;
use crate::{DevicePixels, Size, size};

pub(crate) struct ShadowSource<'a> {
    pub bytes: &'a [u8],
    pub image_size: Size<DevicePixels>,
    pub crop: [i32; 4],
}

pub(crate) fn image_shadow_mask(
    source: &ShadowSource<'_>,
    target_size: Size<DevicePixels>,
    corner_radii: [u16; 4],
    blur: u16,
) -> (Size<DevicePixels>, Vec<u8>) {
    let alpha = resample_alpha(source, target_size);
    let rounded = round_corners(alpha, target_size, corner_radii);
    blur_alpha_mask(target_size, &rounded, blur)
}

fn resample_alpha(source: &ShadowSource<'_>, target_size: Size<DevicePixels>) -> Vec<u8> {
    let target_width = target_size.width.0.max(0) as usize;
    let target_height = target_size.height.0.max(0) as usize;
    let image_width = source.image_size.width.0.max(0) as usize;
    let image_height = source.image_size.height.0.max(0) as usize;
    let mut alpha = vec![0u8; target_width * target_height];
    let [crop_left, crop_top, crop_width, crop_height] = source.crop;
    if target_width == 0
        || target_height == 0
        || crop_width <= 0
        || crop_height <= 0
        || source.bytes.len() < image_width * image_height * 4
    {
        return alpha;
    }
    let step_x = crop_width as f32 / target_width as f32;
    let step_y = crop_height as f32 / target_height as f32;
    let alpha_at = |column: usize, row: usize| -> f32 {
        f32::from(source.bytes[(row * image_width + column) * 4 + 3])
    };
    for target_row in 0..target_height {
        let top = crop_top as f32 + target_row as f32 * step_y;
        let bottom = top + step_y;
        for target_column in 0..target_width {
            let left = crop_left as f32 + target_column as f32 * step_x;
            let right = left + step_x;
            let mut covered = 0.0f32;
            let mut total = 0.0f32;
            let first_row = (top.floor().max(0.0) as usize).min(image_height.saturating_sub(1));
            let last_row = (bottom.ceil() as usize).clamp(first_row + 1, image_height);
            let first_column = (left.floor().max(0.0) as usize).min(image_width.saturating_sub(1));
            let last_column = (right.ceil() as usize).clamp(first_column + 1, image_width);
            for row in first_row..last_row {
                let row_weight = (bottom.min(row as f32 + 1.0) - top.max(row as f32)).max(0.0);
                if row_weight == 0.0 {
                    continue;
                }
                for column in first_column..last_column {
                    let column_weight =
                        (right.min(column as f32 + 1.0) - left.max(column as f32)).max(0.0);
                    let weight = row_weight * column_weight;
                    covered += alpha_at(column, row) * weight;
                    total += weight;
                }
            }
            if total > 0.0 {
                alpha[target_row * target_width + target_column] =
                    (covered / total).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    alpha
}

fn round_corners(
    mut alpha: Vec<u8>,
    target_size: Size<DevicePixels>,
    corner_radii: [u16; 4],
) -> Vec<u8> {
    if corner_radii.iter().all(|radius| *radius == 0) {
        return alpha;
    }
    let width = target_size.width.0.max(0) as usize;
    let height = target_size.height.0.max(0) as usize;
    let half_width = width as f32 / 2.0;
    let half_height = height as f32 / 2.0;
    let [top_left, top_right, bottom_right, bottom_left] =
        corner_radii.map(|radius| f32::from(radius).min(half_width).min(half_height));
    for row in 0..height {
        for column in 0..width {
            let center_x = column as f32 + 0.5 - half_width;
            let center_y = row as f32 + 0.5 - half_height;
            let radius = match (center_x < 0.0, center_y < 0.0) {
                (true, true) => top_left,
                (false, true) => top_right,
                (false, false) => bottom_right,
                (true, false) => bottom_left,
            };
            if radius == 0.0 {
                continue;
            }
            let corner_x = center_x.abs() - (half_width - radius);
            let corner_y = center_y.abs() - (half_height - radius);
            if corner_x <= 0.0 || corner_y <= 0.0 {
                continue;
            }
            let distance = (corner_x * corner_x + corner_y * corner_y).sqrt() - radius;
            let coverage = (0.5 - distance).clamp(0.0, 1.0);
            let index = row * width + column;
            alpha[index] = (f32::from(alpha[index]) * coverage).round() as u8;
        }
    }
    alpha
}

pub(crate) fn blur_for_std_deviation(std_deviation: f32) -> u16 {
    (std_deviation * 2.0)
        .round()
        .clamp(0.0, f32::from(u16::MAX)) as u16
}

pub(crate) fn device_size(width: f32, height: f32) -> Size<DevicePixels> {
    size(
        DevicePixels(width.round().max(0.0) as i32),
        DevicePixels(height.round().max(0.0) as i32),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_system::glyph_blur::blur_padding;

    fn opaque_image(width: usize, height: usize) -> Vec<u8> {
        [0u8, 0, 0, 255].repeat(width * height)
    }

    #[test]
    fn opaque_image_downscales_to_a_full_mask() {
        let bytes = opaque_image(64, 64);
        let source = ShadowSource {
            bytes: &bytes,
            image_size: size(DevicePixels(64), DevicePixels(64)),
            crop: [0, 0, 64, 64],
        };
        let (mask_size, mask) = image_shadow_mask(&source, device_size(16.0, 16.0), [0; 4], 0);
        assert_eq!(mask_size, device_size(16.0, 16.0));
        assert!(mask.iter().all(|value| *value == 255));
    }

    #[test]
    fn transparent_half_stays_out_of_the_shadow() {
        let mut bytes = opaque_image(4, 2);
        for column in 2..4 {
            for row in 0..2 {
                bytes[(row * 4 + column) * 4 + 3] = 0;
            }
        }
        let source = ShadowSource {
            bytes: &bytes,
            image_size: size(DevicePixels(4), DevicePixels(2)),
            crop: [0, 0, 4, 2],
        };
        let (_, mask) = image_shadow_mask(&source, device_size(2.0, 1.0), [0; 4], 0);
        assert_eq!(mask, vec![255, 0]);
    }

    #[test]
    fn crop_reads_only_the_visible_part() {
        let mut bytes = opaque_image(4, 1);
        bytes[3] = 0;
        bytes[7] = 0;
        let source = ShadowSource {
            bytes: &bytes,
            image_size: size(DevicePixels(4), DevicePixels(1)),
            crop: [2, 0, 2, 1],
        };
        let (_, mask) = image_shadow_mask(&source, device_size(2.0, 1.0), [0; 4], 0);
        assert_eq!(mask, vec![255, 255]);
    }

    #[test]
    fn rounded_corners_clear_the_corner_pixels() {
        let bytes = opaque_image(20, 20);
        let source = ShadowSource {
            bytes: &bytes,
            image_size: size(DevicePixels(20), DevicePixels(20)),
            crop: [0, 0, 20, 20],
        };
        let (_, mask) = image_shadow_mask(&source, device_size(20.0, 20.0), [10; 4], 0);
        assert_eq!(mask[0], 0);
        assert_eq!(mask[10 * 20 + 10], 255);
        assert_eq!(mask[19 * 20 + 19], 0);
    }

    #[test]
    fn blurred_shadow_grows_by_the_padding() {
        let bytes = opaque_image(8, 8);
        let source = ShadowSource {
            bytes: &bytes,
            image_size: size(DevicePixels(8), DevicePixels(8)),
            crop: [0, 0, 8, 8],
        };
        let blur = blur_for_std_deviation(4.0);
        assert_eq!(blur, 8);
        let (mask_size, mask) = image_shadow_mask(&source, device_size(8.0, 8.0), [0; 4], blur);
        let padding = blur_padding(blur);
        assert_eq!(mask_size.width.0, 8 + padding * 2);
        assert_eq!(mask[0], 0);
        assert!(
            mask[(mask_size.width.0 as usize) * (padding as usize + 4) + padding as usize + 4] > 0
        );
    }
}
