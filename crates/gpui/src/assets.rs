use crate::{DevicePixels, Pixels, Result, SharedString, Size, size};
use smallvec::SmallVec;

use image::{Delay, Frame};
use std::{
    borrow::Cow,
    fmt,
    hash::Hash,
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
};

/// A source of assets for this app to use.
pub trait AssetSource: 'static + Send + Sync {
    /// Load the given asset from the source path.
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>>;

    /// List the assets at the given path.
    fn list(&self, path: &str) -> Result<Vec<SharedString>>;
}

impl AssetSource for () {
    fn load(&self, _path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(None)
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

/// A unique identifier for the image cache
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ImageId(pub usize);

#[derive(PartialEq, Eq, Hash, Clone)]
#[expect(missing_docs)]
pub struct RenderImageParams {
    pub image_id: ImageId,
    pub frame_index: usize,
}

/// Identifies a copy of an image frame resampled to the device size it is painted at,
/// built like Chromium's default sampling for downscaled images.
#[derive(PartialEq, Eq, Hash, Clone, Debug)]
pub struct RenderScaledImageParams {
    /// The image the copy is built from.
    pub image_id: ImageId,
    /// The image frame the copy is built from.
    pub frame_index: usize,
    /// Painted size of the image in device pixels: width, height.
    pub size: [i32; 2],
}

/// Identifies the blurred alpha mask of an image's drop shadow in the sprite atlas.
#[derive(PartialEq, Eq, Hash, Clone, Debug)]
pub struct RenderImageShadowParams {
    /// The image the shadow is built from.
    pub image_id: ImageId,
    /// The image frame the shadow is built from.
    pub frame_index: usize,
    /// Visible part of the image in image pixels: left, top, width, height.
    pub crop: [i32; 4],
    /// Painted size of the visible part in device pixels: width, height.
    pub size: [i32; 2],
    /// Corner radii in device pixels: top left, top right, bottom right, bottom left.
    pub corner_radii: [u16; 4],
    /// CSS blur radius in device pixels (twice the `drop-shadow()` standard deviation).
    pub blur: u16,
}

/// A cached and processed image, in BGRA format
pub struct RenderImage {
    /// The ID associated with this image
    pub id: ImageId,
    /// The scale factor of this image on render.
    pub(crate) scale_factor: f32,
    data: SmallVec<[Frame; 1]>,
}

impl PartialEq for RenderImage {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for RenderImage {}

impl RenderImage {
    /// Create a new image from the given data.
    pub fn new(data: impl Into<SmallVec<[Frame; 1]>>) -> Self {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

        Self {
            id: ImageId(NEXT_ID.fetch_add(1, SeqCst)),
            scale_factor: 1.0,
            data: data.into(),
        }
    }

    /// Convert this image into a byte slice.
    pub fn as_bytes(&self, frame_index: usize) -> Option<&[u8]> {
        self.data
            .get(frame_index)
            .map(|frame| frame.buffer().as_raw().as_slice())
    }

    /// Get the size of this image, in pixels.
    pub fn size(&self, frame_index: usize) -> Size<DevicePixels> {
        self.data
            .get(frame_index)
            .map(|frame| {
                let (width, height) = frame.buffer().dimensions();
                size(width.into(), height.into())
            })
            .unwrap_or_default()
    }

    /// Get the size of this image, in pixels for display, adjusted for the scale factor.
    pub(crate) fn render_size(&self, frame_index: usize) -> Size<Pixels> {
        self.size(frame_index)
            .map(|v| (v.0 as f32 / self.scale_factor).into())
    }

    /// Get the delay of this frame from the previous
    pub fn delay(&self, frame_index: usize) -> Delay {
        self.data
            .get(frame_index)
            .map(|frame| frame.delay())
            .unwrap_or(Delay::from_numer_denom_ms(100, 1))
    }

    /// Get the number of frames for this image.
    pub fn frame_count(&self) -> usize {
        self.data.len()
    }

    /// A copy of this image with every frame blurred like the CSS `blur()` filter,
    /// where `sigma` is the standard deviation in image pixels.
    pub fn blurred(&self, sigma: f32) -> RenderImage {
        let frames: SmallVec<[Frame; 1]> = self
            .data
            .iter()
            .map(|frame| {
                let buffer = image::imageops::fast_blur(frame.buffer(), sigma);
                Frame::from_parts(buffer, frame.left(), frame.top(), frame.delay())
            })
            .collect();
        let mut blurred = RenderImage::new(frames);
        blurred.scale_factor = self.scale_factor;
        blurred
    }
}

impl fmt::Debug for RenderImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImageData")
            .field("id", &self.id)
            .field("size", &self.data.first().map(|f| f.buffer().dimensions()))
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blurred_images_keep_their_size_and_soften_hard_edges() {
        let mut buffer = image::RgbaImage::new(16, 16);
        for (column, _row, pixel) in buffer.enumerate_pixels_mut() {
            let value = if column < 8 { 0 } else { 255 };
            *pixel = image::Rgba([value, value, value, 255]);
        }
        let source = RenderImage::new(vec![Frame::new(buffer)]);
        let blurred = source.blurred(3.0);
        assert_eq!(blurred.size(0), source.size(0));
        assert_ne!(blurred.id, source.id);
        let bytes = blurred.as_bytes(0).expect("frame");
        let edge_value = bytes[(8 * 16 + 7) * 4];
        assert!(edge_value > 0 && edge_value < 255, "{edge_value}");
    }
    use smallvec::SmallVec;

    #[test]
    fn empty_render_image_does_not_panic() {
        let image = RenderImage::new(SmallVec::new());
        assert_eq!(image.frame_count(), 0);
        assert_eq!(image.size(0), Size::default());
        assert_eq!(image.as_bytes(0), None);
        assert_eq!(image.render_size(0), Size::default());
        assert_eq!(image.delay(0), Delay::from_numer_denom_ms(100, 1));
        let _ = format!("{image:?}");
    }
}
