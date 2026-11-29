use std::{mem, ptr};

use anyhow::{Context as _, Result};
use gpui::{BackdropBlur, Bounds, ElementFilter, ScaledPixels, point, size};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_foundation::NSString;
use objc2_metal::{
    MTLBlendFactor, MTLBlendOperation, MTLBlitCommandEncoder, MTLCommandBuffer, MTLCommandEncoder,
    MTLDevice, MTLLibrary, MTLLoadAction, MTLOrigin, MTLPixelFormat, MTLPrimitiveType,
    MTLRenderCommandEncoder, MTLRenderPassDescriptor, MTLRenderPipelineDescriptor,
    MTLRenderPipelineState, MTLSamplerAddressMode, MTLSamplerDescriptor, MTLSamplerMinMagFilter,
    MTLSamplerState, MTLSize, MTLStorageMode, MTLStoreAction, MTLTexture, MTLTextureDescriptor,
    MTLTextureUsage,
};

const PIXEL_FORMAT: MTLPixelFormat = MTLPixelFormat::BGRA8Unorm;

type Pipeline = Retained<ProtocolObject<dyn MTLRenderPipelineState>>;
type Texture = Retained<ProtocolObject<dyn MTLTexture>>;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PassParams {
    target_rect: [f32; 4],
    source_rect: [f32; 4],
    clamp_rect: [f32; 4],
    bounds: [f32; 4],
    content_mask: [f32; 4],
    corner_radii: [f32; 4],
    viewport_size: [f32; 2],
    source_size: [f32; 2],
    direction: [f32; 2],
    sigma: f32,
    saturation: f32,
    opacity: f32,
    block_size: f32,
    premultiplied_alpha: u32,
    pad: u32,
    tilt: [f32; 4],
}

struct Targets {
    width: usize,
    height: usize,
    offscreen: Texture,
    work: [Texture; 2],
    filter_saved: Texture,
}

pub(crate) struct MetalBackdrop {
    downsample: Pipeline,
    blur: Pipeline,
    composite: Pipeline,
    blit: Pipeline,
    filter_clear: Pipeline,
    filter_composite: Pipeline,
    sampler: Retained<ProtocolObject<dyn MTLSamplerState>>,
    targets: Option<Targets>,
}

impl MetalBackdrop {
    pub(crate) fn new(
        device: &ProtocolObject<dyn MTLDevice>,
        library: &ProtocolObject<dyn MTLLibrary>,
    ) -> Result<Self> {
        let pipeline = |label: &str, vertex: &str, fragment: &str, blending: bool| {
            build_pipeline(device, library, label, vertex, fragment, blending)
        };
        let sampler_descriptor = MTLSamplerDescriptor::new();
        sampler_descriptor.setMinFilter(MTLSamplerMinMagFilter::Linear);
        sampler_descriptor.setMagFilter(MTLSamplerMinMagFilter::Linear);
        sampler_descriptor.setSAddressMode(MTLSamplerAddressMode::ClampToEdge);
        sampler_descriptor.setTAddressMode(MTLSamplerAddressMode::ClampToEdge);
        let sampler = device
            .newSamplerStateWithDescriptor(&sampler_descriptor)
            .context("creating backdrop sampler")?;
        Ok(Self {
            downsample: pipeline(
                "backdrop_downsample",
                "vs_backdrop",
                "fs_backdrop_downsample",
                false,
            )?,
            blur: pipeline("backdrop_blur", "vs_backdrop", "fs_backdrop_blur", false)?,
            composite: pipeline(
                "backdrop_composite",
                "vs_backdrop",
                "fs_backdrop_composite",
                true,
            )?,
            blit: pipeline("backdrop_blit", "vs_backdrop", "fs_backdrop_blit", false)?,
            filter_clear: pipeline("filter_clear", "vs_backdrop", "fs_filter_clear", false)?,
            filter_composite: pipeline(
                "filter_composite",
                "vs_filter",
                "fs_filter_composite",
                true,
            )?,
            sampler,
            targets: None,
        })
    }

    pub(crate) fn prepare(
        &mut self,
        device: &ProtocolObject<dyn MTLDevice>,
        width: usize,
        height: usize,
    ) -> Result<Texture> {
        if let Some(targets) = &self.targets
            && targets.width == width
            && targets.height == height
        {
            return Ok(targets.offscreen.clone());
        }
        let create = || {
            let descriptor = MTLTextureDescriptor::new();
            unsafe {
                descriptor.setWidth(width);
                descriptor.setHeight(height);
            }
            descriptor.setPixelFormat(PIXEL_FORMAT);
            descriptor.setUsage(MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead);
            descriptor.setStorageMode(MTLStorageMode::Private);
            device
                .newTextureWithDescriptor(&descriptor)
                .context("allocating backdrop texture")
        };
        let targets = Targets {
            width,
            height,
            offscreen: create()?,
            work: [create()?, create()?],
            filter_saved: create()?,
        };
        let offscreen = targets.offscreen.clone();
        self.targets = Some(targets);
        Ok(offscreen)
    }

    fn targets(&self) -> Result<&Targets> {
        self.targets.as_ref().context("backdrop targets missing")
    }

    fn base_params(targets: &Targets) -> PassParams {
        let frame_size = [targets.width as f32, targets.height as f32];
        PassParams {
            viewport_size: frame_size,
            source_size: frame_size,
            ..PassParams::default()
        }
    }

    pub(crate) fn draw_blurs(
        &self,
        command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
        blurs: &[BackdropBlur],
    ) -> Result<()> {
        let targets = self.targets()?;
        let base = Self::base_params(targets);
        let [width, height] = base.viewport_size;
        for blur in blurs {
            let visible = blur.bounds.intersect(&blur.content_mask.bounds);
            if visible.is_empty() {
                continue;
            }
            let Some(plan) = BackdropPlan::new(visible, blur.radius.0, width, height) else {
                continue;
            };
            self.blur_into_work(
                command_buffer,
                targets,
                &plan,
                [0.0, 0.0, width, height],
                base,
            )?;
            let corner_radii = blur.corner_radii;
            self.pass(
                command_buffer,
                &self.composite,
                &targets.work[0],
                &targets.offscreen,
                &PassParams {
                    target_rect: plan.visible_rect,
                    source_rect: plan.visible_in_small,
                    clamp_rect: plan.small_rect,
                    bounds: rect(blur.bounds),
                    content_mask: rect(blur.content_mask.bounds),
                    corner_radii: [
                        corner_radii.top_left.0,
                        corner_radii.top_right.0,
                        corner_radii.bottom_right.0,
                        corner_radii.bottom_left.0,
                    ],
                    saturation: blur.saturation,
                    opacity: blur.opacity,
                    ..base
                },
            )?;
        }
        Ok(())
    }

    pub(crate) fn start_filter(
        &self,
        command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
        filter: &ElementFilter,
    ) -> Result<()> {
        let targets = self.targets()?;
        let Some(area) = filter_area(filter, targets.width, targets.height) else {
            return Ok(());
        };
        copy_area(
            command_buffer,
            &targets.offscreen,
            &targets.filter_saved,
            area,
        )?;
        let area_rect = area_rect(area);
        self.pass(
            command_buffer,
            &self.filter_clear,
            &targets.work[1],
            &targets.offscreen,
            &PassParams {
                target_rect: area_rect,
                source_rect: area_rect,
                clamp_rect: area_rect,
                ..Self::base_params(targets)
            },
        )
    }

    pub(crate) fn end_filter(
        &self,
        command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
        filter: &ElementFilter,
    ) -> Result<()> {
        let targets = self.targets()?;
        let Some(area) = filter_area(filter, targets.width, targets.height) else {
            return Ok(());
        };
        let area_rect = area_rect(area);
        let base = Self::base_params(targets);
        let [width, height] = base.viewport_size;
        let visible = Bounds {
            origin: point(ScaledPixels(area_rect[0]), ScaledPixels(area_rect[1])),
            size: size(ScaledPixels(area_rect[2]), ScaledPixels(area_rect[3])),
        };
        let plan = BackdropPlan::new(visible, filter.radius.0, width, height);
        let composites = plan.is_some() || filter.rotate_x != 0.0;
        match &plan {
            Some(plan) => self.blur_into_work(command_buffer, targets, plan, area_rect, base)?,
            None if composites => {
                copy_area(command_buffer, &targets.offscreen, &targets.work[0], area)?
            }
            None => {}
        }
        copy_area(
            command_buffer,
            &targets.filter_saved,
            &targets.offscreen,
            area,
        )?;
        if !composites {
            return Ok(());
        }
        let (target_rect, source_rect, clamp_rect) = plan
            .map_or((area_rect, area_rect, area_rect), |plan| {
                (plan.visible_rect, plan.visible_in_small, plan.small_rect)
            });
        self.pass(
            command_buffer,
            &self.filter_composite,
            &targets.work[0],
            &targets.offscreen,
            &PassParams {
                target_rect,
                source_rect,
                clamp_rect,
                content_mask: rect(filter.content_mask.bounds),
                opacity: 1.0,
                tilt: [
                    filter.origin.x.0,
                    filter.origin.y.0,
                    filter.rotate_x,
                    filter.perspective.0,
                ],
                ..base
            },
        )
    }

    pub(crate) fn present(
        &self,
        command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
        target: &ProtocolObject<dyn MTLTexture>,
    ) -> Result<()> {
        let targets = self.targets()?;
        let base = Self::base_params(targets);
        let [width, height] = base.viewport_size;
        let full_rect = [0.0, 0.0, width, height];
        self.pass(
            command_buffer,
            &self.blit,
            &targets.offscreen,
            target,
            &PassParams {
                target_rect: full_rect,
                source_rect: full_rect,
                clamp_rect: full_rect,
                ..base
            },
        )
    }

    fn blur_into_work(
        &self,
        command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
        targets: &Targets,
        plan: &BackdropPlan,
        clamp_rect: [f32; 4],
        base: PassParams,
    ) -> Result<()> {
        self.pass(
            command_buffer,
            &self.downsample,
            &targets.offscreen,
            &targets.work[0],
            &PassParams {
                target_rect: plan.small_rect,
                source_rect: plan.region_rect,
                clamp_rect,
                block_size: plan.factor,
                ..base
            },
        )?;
        for (source, target, direction) in [(0, 1, [1.0, 0.0]), (1, 0, [0.0, 1.0])] {
            self.pass(
                command_buffer,
                &self.blur,
                &targets.work[source],
                &targets.work[target],
                &PassParams {
                    target_rect: plan.small_rect,
                    source_rect: plan.small_rect,
                    clamp_rect: plan.small_rect,
                    direction,
                    sigma: plan.small_sigma,
                    ..base
                },
            )?;
        }
        Ok(())
    }

    fn pass(
        &self,
        command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
        pipeline: &ProtocolObject<dyn MTLRenderPipelineState>,
        source: &ProtocolObject<dyn MTLTexture>,
        target: &ProtocolObject<dyn MTLTexture>,
        params: &PassParams,
    ) -> Result<()> {
        let descriptor = MTLRenderPassDescriptor::new();
        let color_attachment = unsafe { descriptor.colorAttachments().objectAtIndexedSubscript(0) };
        color_attachment.setTexture(Some(target));
        color_attachment.setLoadAction(MTLLoadAction::Load);
        color_attachment.setStoreAction(MTLStoreAction::Store);
        let encoder = command_buffer
            .renderCommandEncoderWithDescriptor(&descriptor)
            .context("creating backdrop command encoder")?;
        encoder.setRenderPipelineState(pipeline);
        unsafe {
            let bytes = ptr::NonNull::from(params).cast();
            encoder.setVertexBytes_length_atIndex(bytes, mem::size_of::<PassParams>(), 0);
            encoder.setFragmentBytes_length_atIndex(bytes, mem::size_of::<PassParams>(), 0);
            encoder.setFragmentTexture_atIndex(Some(source), 0);
            encoder.setFragmentSamplerState_atIndex(Some(&self.sampler), 0);
            encoder.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::TriangleStrip, 0, 4);
        }
        encoder.endEncoding();
        Ok(())
    }
}

fn build_pipeline(
    device: &ProtocolObject<dyn MTLDevice>,
    library: &ProtocolObject<dyn MTLLibrary>,
    label: &str,
    vertex_name: &str,
    fragment_name: &str,
    blending: bool,
) -> Result<Pipeline> {
    let vertex_function = library
        .newFunctionWithName(&NSString::from_str(vertex_name))
        .with_context(|| format!("locating vertex function {vertex_name}"))?;
    let fragment_function = library
        .newFunctionWithName(&NSString::from_str(fragment_name))
        .with_context(|| format!("locating fragment function {fragment_name}"))?;
    let descriptor = MTLRenderPipelineDescriptor::new();
    descriptor.setLabel(Some(&NSString::from_str(label)));
    descriptor.setVertexFunction(Some(vertex_function.as_ref()));
    descriptor.setFragmentFunction(Some(fragment_function.as_ref()));
    let color_attachment = unsafe { descriptor.colorAttachments().objectAtIndexedSubscript(0) };
    color_attachment.setPixelFormat(PIXEL_FORMAT);
    color_attachment.setBlendingEnabled(blending);
    color_attachment.setRgbBlendOperation(MTLBlendOperation::Add);
    color_attachment.setAlphaBlendOperation(MTLBlendOperation::Add);
    color_attachment.setSourceRGBBlendFactor(MTLBlendFactor::SourceAlpha);
    color_attachment.setSourceAlphaBlendFactor(MTLBlendFactor::One);
    color_attachment.setDestinationRGBBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
    color_attachment.setDestinationAlphaBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
    device
        .newRenderPipelineStateWithDescriptor_error(&descriptor)
        .with_context(|| format!("creating {label} render pipeline"))
}

fn copy_area(
    command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
    source: &ProtocolObject<dyn MTLTexture>,
    target: &ProtocolObject<dyn MTLTexture>,
    [left, top, right, bottom]: [usize; 4],
) -> Result<()> {
    let encoder = command_buffer
        .blitCommandEncoder()
        .context("creating backdrop blit encoder")?;
    let origin = MTLOrigin {
        x: left,
        y: top,
        z: 0,
    };
    unsafe {
        encoder.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
            source,
            0,
            0,
            origin,
            MTLSize {
                width: right - left,
                height: bottom - top,
                depth: 1,
            },
            target,
            0,
            0,
            origin,
        );
    }
    encoder.endEncoding();
    Ok(())
}

fn rect(bounds: Bounds<ScaledPixels>) -> [f32; 4] {
    [
        bounds.origin.x.0,
        bounds.origin.y.0,
        bounds.size.width.0,
        bounds.size.height.0,
    ]
}

fn area_rect([left, top, right, bottom]: [usize; 4]) -> [f32; 4] {
    [
        left as f32,
        top as f32,
        (right - left) as f32,
        (bottom - top) as f32,
    ]
}

fn filter_area(filter: &ElementFilter, width: usize, height: usize) -> Option<[usize; 4]> {
    let visible = filter.bounds.intersect(&filter.content_mask.bounds);
    let left = visible.origin.x.0.floor().clamp(0.0, width as f32) as usize;
    let top = visible.origin.y.0.floor().clamp(0.0, height as f32) as usize;
    let right = (visible.origin.x.0 + visible.size.width.0)
        .ceil()
        .clamp(0.0, width as f32) as usize;
    let bottom = (visible.origin.y.0 + visible.size.height.0)
        .ceil()
        .clamp(0.0, height as f32) as usize;
    (right > left && bottom > top).then_some([left, top, right, bottom])
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct BackdropPlan {
    factor: f32,
    small_sigma: f32,
    region_rect: [f32; 4],
    small_rect: [f32; 4],
    visible_rect: [f32; 4],
    visible_in_small: [f32; 4],
}

impl BackdropPlan {
    fn new(visible: Bounds<ScaledPixels>, sigma: f32, width: f32, height: f32) -> Option<Self> {
        if sigma <= 0.0 || width <= 0.0 || height <= 0.0 {
            return None;
        }
        let reach = (sigma * 3.0).ceil();
        let visible_left = visible.origin.x.0.max(0.0);
        let visible_top = visible.origin.y.0.max(0.0);
        let visible_right = (visible.origin.x.0 + visible.size.width.0).min(width);
        let visible_bottom = (visible.origin.y.0 + visible.size.height.0).min(height);
        if visible_right <= visible_left || visible_bottom <= visible_top {
            return None;
        }
        let left = (visible_left - reach).max(0.0).floor();
        let top = (visible_top - reach).max(0.0).floor();
        let right = (visible_right + reach).min(width).ceil();
        let bottom = (visible_bottom + reach).min(height).ceil();
        let factor = (sigma / 3.0).floor().clamp(1.0, 8.0);
        let small_width = ((right - left) / factor).ceil().max(1.0);
        let small_height = ((bottom - top) / factor).ceil().max(1.0);
        Some(Self {
            factor,
            small_sigma: sigma / factor,
            region_rect: [left, top, small_width * factor, small_height * factor],
            small_rect: [0.0, 0.0, small_width, small_height],
            visible_rect: [
                visible_left,
                visible_top,
                visible_right - visible_left,
                visible_bottom - visible_top,
            ],
            visible_in_small: [
                (visible_left - left) / factor,
                (visible_top - top) / factor,
                (visible_right - visible_left) / factor,
                (visible_bottom - visible_top) / factor,
            ],
        })
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Result;
    use gpui::{
        BackdropBlur, BorderStyle, Bounds, ContentMask, Corners, DevicePixels, Edges,
        ElementFilter, Hsla, PlatformHeadlessRenderer, Primitive, Quad, ScaledPixels, Scene, point,
        size,
    };

    use super::PassParams;
    use crate::metal_renderer::MetalHeadlessRenderer;

    fn device_bounds(left: f32, top: f32, width: f32, height: f32) -> Bounds<ScaledPixels> {
        Bounds {
            origin: point(ScaledPixels(left), ScaledPixels(top)),
            size: size(ScaledPixels(width), ScaledPixels(height)),
        }
    }

    fn solid_quad(bounds: Bounds<ScaledPixels>, color: Hsla) -> Quad {
        Quad {
            order: 0,
            border_style: BorderStyle::Solid,
            bounds,
            content_mask: ContentMask { bounds },
            background: color.into(),
            border_color: color,
            corner_radii: Corners::default(),
            border_widths: Edges::default(),
        }
    }

    fn render(scene: &Scene) -> Result<image::RgbaImage> {
        MetalHeadlessRenderer::new()?
            .render_scene_to_image(scene, size(DevicePixels(64), DevicePixels(32)))
    }

    fn filtered_scene(bounds: Bounds<ScaledPixels>, radius: f32, degrees: f32) -> Scene {
        let filter = ElementFilter {
            order: 0,
            radius: ScaledPixels(radius),
            rotate_x: degrees.to_radians(),
            perspective: ScaledPixels(40.),
            origin: point(
                bounds.origin.x + bounds.size.width / 2.,
                bounds.origin.y + bounds.size.height / 2.,
            ),
            bounds,
            content_mask: ContentMask {
                bounds: device_bounds(0., 0., 64., 32.),
            },
        };
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(device_bounds(0., 0., 64., 32.), gpui::red()));
        scene.insert_primitive(Primitive::FilterStart(filter));
        scene.insert_primitive(solid_quad(device_bounds(16., 8., 32., 16.), gpui::green()));
        scene.insert_primitive(Primitive::FilterEnd(filter));
        scene.finish();
        scene
    }

    #[test]
    fn pass_params_match_the_shader_layout() {
        assert_eq!(std::mem::size_of::<PassParams>(), 160);
        assert_eq!(std::mem::offset_of!(PassParams, viewport_size), 96);
        assert_eq!(std::mem::offset_of!(PassParams, sigma), 120);
        assert_eq!(std::mem::offset_of!(PassParams, tilt), 144);
    }

    #[test]
    fn backdrop_blur_softens_edges_inside_its_bounds_only() -> Result<()> {
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(device_bounds(0., 0., 32., 32.), gpui::red()));
        scene.insert_primitive(solid_quad(device_bounds(32., 0., 32., 32.), gpui::blue()));
        let bounds = device_bounds(16., 0., 32., 32.);
        scene.insert_primitive(BackdropBlur {
            order: 0,
            radius: ScaledPixels(4.),
            bounds,
            content_mask: ContentMask { bounds },
            corner_radii: Corners::default(),
            saturation: 1.0,
            opacity: 1.0,
        });
        scene.finish();
        let image = render(&scene)?;
        let [red, _, blue, alpha] = image.get_pixel(31, 16).0;
        assert!((40..=215).contains(&red) && (40..=215).contains(&blue));
        assert_eq!(alpha, 255);
        assert_eq!(image.get_pixel(8, 16).0, [255, 0, 0, 255]);
        assert_eq!(image.get_pixel(56, 16).0, [0, 0, 255, 255]);
        Ok(())
    }

    #[test]
    fn element_filter_blurs_the_group_over_a_sharp_backdrop() -> Result<()> {
        let image = render(&filtered_scene(device_bounds(4., 0., 56., 32.), 3.0, 0.0))?;
        let [red, green, _, alpha] = image.get_pixel(16, 16).0;
        assert!((40..=215).contains(&red) && (40..=215).contains(&green));
        assert_eq!(alpha, 255);
        assert!(image.get_pixel(32, 16).0[0] <= 10);
        assert_eq!(image.get_pixel(1, 1).0, [255, 0, 0, 255]);
        assert_eq!(image.get_pixel(62, 30).0, [255, 0, 0, 255]);
        Ok(())
    }

    #[test]
    fn element_filter_tilts_the_top_edge_away() -> Result<()> {
        let image = render(&filtered_scene(device_bounds(16., 8., 32., 16.), 0.0, 60.0))?;
        let covered = |row: u32| {
            (0..64)
                .filter(|column| image.get_pixel(*column, row).0[0] < 128)
                .count()
        };
        let (top, bottom) = (covered(13), covered(18));
        assert!(top > 0 && top < bottom, "was {top} and {bottom}");
        assert_eq!(image.get_pixel(32, 9).0, [255, 0, 0, 255]);
        Ok(())
    }
}
