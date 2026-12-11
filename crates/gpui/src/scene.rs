// todo("windows"): remove
#![cfg_attr(windows, allow(dead_code))]

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    AtlasTextureId, AtlasTile, Background, Bounds, ContentMask, Corners, Edges, Hsla, Path,
    PathTiles, Pixels, Point, Radians, ScaledPixels, Size, TimedTransformation,
    bounds_tree::BoundsTree,
};
use smallvec::SmallVec;
use std::{
    collections::VecDeque, fmt::Debug, iter::Peekable, ops::Range, rc::Rc, slice, time::Duration,
};

#[expect(missing_docs)]
pub type DrawOrder = u32;

/// A boolean stored as a `u32` so that GPU-facing structs contain no
/// compiler-inserted padding bytes, which would be undefined behavior to
/// reinterpret as `&[u8]` when writing instance buffers. Guaranteed to be
/// `0` or `1` by construction; shaders read it as a `u32`/`uint`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct PaddedBool32(u32);

impl From<bool> for PaddedBool32 {
    fn from(value: bool) -> Self {
        PaddedBool32(value as u32)
    }
}

impl PaddedBool32 {
    /// The wrapped boolean.
    pub fn as_bool(self) -> bool {
        self.0 != 0
    }
}

struct Layer {
    primitives: SmallVec<[Range<usize>; 1]>,
    bounds: Bounds<ScaledPixels>,
    max_kind: PrimitiveKind,
    max_shared_kind: PrimitiveKind,
}

#[derive(Default)]
#[expect(missing_docs)]
pub struct Scene {
    pub(crate) paint_operations: Vec<PaintOperation>,
    primitive_bounds: BoundsTree<ScaledPixels>,
    layer_stack: Vec<usize>,
    layers: VecDeque<Layer>,
    pub shadows: Vec<Shadow>,
    pub quads: Vec<Quad>,
    pub paths: Vec<PaintedPath>,
    pub underlines: Vec<Underline>,
    pub monochrome_sprites: Vec<MonochromeSprite>,
    pub subpixel_sprites: Vec<SubpixelSprite>,
    pub polychrome_sprites: Vec<PolychromeSprite>,
    pub surfaces: Vec<PaintSurface>,
    pub backdrop_blurs: Vec<BackdropBlur>,
    pub filter_starts: Vec<ElementFilter>,
    pub filter_ends: Vec<ElementFilter>,
    animations: Vec<SpriteAnimation>,
    transform_stack: Vec<(PaintTransform, ContentMask<ScaledPixels>)>,
}

#[expect(missing_docs)]
impl Scene {
    pub fn clear(&mut self) {
        self.paint_operations.clear();
        self.primitive_bounds.clear();
        self.layer_stack.clear();
        self.transform_stack.clear();
        self.layers.clear();
        self.paths.clear();
        self.shadows.clear();
        self.quads.clear();
        self.underlines.clear();
        self.monochrome_sprites.clear();
        self.subpixel_sprites.clear();
        self.polychrome_sprites.clear();
        self.surfaces.clear();
        self.backdrop_blurs.clear();
        self.filter_starts.clear();
        self.filter_ends.clear();
        self.animations.clear();
    }

    /// Inserts a sprite that [`Self::advance_animations`] keeps moving. The
    /// sprite's color is taken as its color before the animation's alpha.
    pub(crate) fn insert_animated_sprite(
        &mut self,
        mut sprite: MonochromeSprite,
        mut animation: SpriteAnimation,
    ) {
        sprite.animation = SpriteAnimationId(self.animations.len() as u32);
        animation.base_color = sprite.color;
        if let Some((transform, outer_mask)) = self.transform_stack.last() {
            sprite.bounds = transform.bounds(sprite.bounds);
            sprite.content_mask = transform.content_mask(&sprite.content_mask, outer_mask);
        }
        if self.try_insert_primitive(sprite.into()) {
            self.animations.push(animation);
        }
    }

    /// How long the window may wait between presents of this scene while only
    /// its animations need a frame: `None` when nothing in it animates, and
    /// zero when an animation wants every frame.
    pub(crate) fn animation_frame_interval(&self) -> Option<Duration> {
        self.animations
            .iter()
            .map(|animation| {
                animation
                    .transformation
                    .min_frame_interval()
                    .unwrap_or_default()
            })
            .min()
    }

    /// Moves every animated sprite to its pose at `elapsed` time on the app's
    /// synced animation clock, without the scene being rebuilt.
    pub(crate) fn advance_animations(&mut self, elapsed: Duration) {
        for animation in &self.animations {
            let Some(sprite) = self.monochrome_sprites.get_mut(animation.sprite_index) else {
                continue;
            };
            let pose = animation.transformation.at(elapsed);
            sprite.transformation = pose.into_matrix(animation.center, animation.scale_factor);
            sprite.color = animation.base_color.opacity(pose.alpha_factor());
        }
    }

    pub fn len(&self) -> usize {
        self.paint_operations.len()
    }

    pub fn push_layer(&mut self) {
        self.layer_stack.push(self.layers.len());
        self.layers.push_back(Layer {
            primitives: SmallVec::new(),
            bounds: Bounds::default(),
            max_kind: PrimitiveKind::FilterStart,
            max_shared_kind: PrimitiveKind::FilterEnd,
        });
        self.paint_operations.push(PaintOperation::StartLayer);
    }

    pub fn pop_layer(&mut self) {
        self.layer_stack.pop();
        if self.layer_stack.is_empty() {
            while let Some(layer) = self.layers.pop_front() {
                self.insert_layer(layer);
            }
        }
        self.paint_operations.push(PaintOperation::EndLayer);
    }

    fn insert_layer(&mut self, layer: Layer) {
        if layer.primitives.is_empty() {
            return;
        }
        let order =
            self.primitive_bounds
                .insert(layer.bounds, layer.max_kind, layer.max_shared_kind);
        for index in layer.primitives.into_iter().flatten() {
            if let PaintOperation::Primitive(primitive) = &self.paint_operations[index] {
                let primitive = primitive.clone();
                self.push_primitive(primitive, order);
            }
        }
    }

    pub fn insert_primitive(&mut self, primitive: impl Into<Primitive>) {
        let mut primitive = primitive.into();
        if let Some((transform, outer_mask)) = self.transform_stack.last() {
            primitive.apply_paint_transform(*transform, outer_mask);
        }
        self.try_insert_primitive(primitive);
    }

    /// Applies `transform` to every primitive inserted until the matching
    /// [`Scene::pop_paint_transform`], on top of the transforms already active. Primitives keep
    /// being clipped by `content_mask`, the clip in effect when the transform starts.
    pub(crate) fn push_paint_transform(
        &mut self,
        transform: PaintTransform,
        content_mask: ContentMask<ScaledPixels>,
    ) {
        let entry = match self.transform_stack.last() {
            Some((outer, outer_mask)) => (
                transform.then(*outer),
                ContentMask {
                    bounds: outer
                        .bounds(content_mask.bounds)
                        .intersect(&outer_mask.bounds),
                },
            ),
            None => (transform, content_mask),
        };
        self.transform_stack.push(entry);
    }

    pub(crate) fn pop_paint_transform(&mut self) {
        self.transform_stack.pop();
    }

    /// Returns whether the primitive was kept, rather than clipped away.
    fn try_insert_primitive(&mut self, primitive: Primitive) -> bool {
        let clipped_bounds = primitive.clipped_bounds();
        if clipped_bounds.is_empty() {
            return false;
        }

        let kind = primitive.kind();
        if let Some(&layer) = self.layer_stack.last()
            && let Some(layer) = self.layers.get_mut(layer)
        {
            layer.bounds = layer.bounds.join(&clipped_bounds);
            layer.max_kind = layer.max_kind.max(kind);
            layer.max_shared_kind = layer.max_shared_kind.min(kind.max_shared_kind());
            let index = self.paint_operations.len();
            match layer.primitives.last_mut() {
                Some(range) if range.end == index => range.end += 1,
                _ => layer.primitives.push(index..index + 1),
            }
        } else {
            let order = self
                .primitive_bounds
                .insert(clipped_bounds, kind, kind.max_shared_kind());
            self.push_primitive(primitive.clone(), order);
        }
        self.paint_operations
            .push(PaintOperation::Primitive(primitive));
        true
    }

    fn push_primitive(&mut self, primitive: Primitive, order: DrawOrder) {
        match primitive {
            Primitive::Shadow(shadow) => self.shadows.push(Shadow { order, ..shadow }),
            Primitive::Quad(quad) => self.quads.push(Quad { order, ..quad }),
            Primitive::Path(mut path) => {
                path.order = order;
                self.paths.push(path);
            }
            Primitive::Underline(underline) => {
                self.underlines.push(Underline { order, ..underline })
            }
            Primitive::MonochromeSprite(sprite) => self
                .monochrome_sprites
                .push(MonochromeSprite { order, ..sprite }),
            Primitive::SubpixelSprite(sprite) => self
                .subpixel_sprites
                .push(SubpixelSprite { order, ..sprite }),
            Primitive::PolychromeSprite(sprite) => self
                .polychrome_sprites
                .push(PolychromeSprite { order, ..sprite }),
            Primitive::Surface(mut surface) => {
                surface.order = order;
                self.surfaces.push(surface);
            }
            Primitive::BackdropBlur(blur) => {
                self.backdrop_blurs.push(BackdropBlur { order, ..blur })
            }
            Primitive::FilterStart(filter) => {
                self.filter_starts.push(ElementFilter { order, ..filter })
            }
            Primitive::FilterEnd(filter) => {
                self.filter_ends.push(ElementFilter { order, ..filter })
            }
        }
    }

    pub fn replay(&mut self, range: Range<usize>, prev_scene: &Scene) {
        for operation in &prev_scene.paint_operations[range] {
            match operation {
                PaintOperation::Primitive(primitive) => {
                    // Animation ids index the scene they were inserted into.
                    if let Primitive::MonochromeSprite(sprite) = primitive
                        && let Some(animation) =
                            prev_scene.animations.get(sprite.animation.0 as usize)
                    {
                        self.insert_animated_sprite(*sprite, *animation);
                    } else {
                        self.try_insert_primitive(primitive.clone());
                    }
                }
                PaintOperation::StartLayer => self.push_layer(),
                PaintOperation::EndLayer => self.pop_layer(),
            }
        }
    }

    pub fn finish(&mut self) {
        debug_assert!(self.layer_stack.is_empty(), "unbalanced scene layers");
        let keys = &mut Vec::new();
        sort_in_place(&mut self.shadows, keys, |shadow| (shadow.order, 0));
        sort_in_place(&mut self.quads, keys, |quad| (quad.order, 0));
        self.paths.sort_by_key(|path| path.order);
        sort_in_place(&mut self.underlines, keys, |underline| (underline.order, 0));
        sort_in_place(&mut self.monochrome_sprites, keys, |sprite| {
            (sprite.order, sprite.tile.texture_id.index)
        });
        sort_in_place(&mut self.subpixel_sprites, keys, |sprite| {
            (sprite.order, sprite.tile.texture_id.index)
        });
        sort_in_place(&mut self.polychrome_sprites, keys, |sprite| {
            (sprite.order, sprite.tile.texture_id.index)
        });
        self.surfaces.sort_by_key(|surface| surface.order);
        self.backdrop_blurs.sort_by_key(|blur| blur.order);
        self.filter_starts.sort_by_key(|blur| blur.order);
        self.filter_ends.sort_by_key(|blur| blur.order);

        // Sorting moved the sprites, so animations learn where theirs ended up.
        if !self.animations.is_empty() {
            for (index, sprite) in self.monochrome_sprites.iter().enumerate() {
                if let Some(animation) = self.animations.get_mut(sprite.animation.0 as usize) {
                    animation.sprite_index = index;
                }
            }
        }
    }

    #[cfg_attr(
        all(
            any(target_os = "linux", target_os = "freebsd"),
            not(any(feature = "x11", feature = "wayland"))
        ),
        allow(dead_code)
    )]
    pub fn batches(&self) -> impl Iterator<Item = PrimitiveBatch> + '_ {
        BatchIterator {
            shadows_start: 0,
            shadows_iter: self.shadows.iter().peekable(),
            quads_start: 0,
            quads_iter: self.quads.iter().peekable(),
            paths_start: 0,
            paths_iter: self.paths.iter().peekable(),
            underlines_start: 0,
            underlines_iter: self.underlines.iter().peekable(),
            monochrome_sprites_start: 0,
            monochrome_sprites_iter: self.monochrome_sprites.iter().peekable(),
            subpixel_sprites_start: 0,
            subpixel_sprites_iter: self.subpixel_sprites.iter().peekable(),
            polychrome_sprites_start: 0,
            polychrome_sprites_iter: self.polychrome_sprites.iter().peekable(),
            surfaces_start: 0,
            surfaces_iter: self.surfaces.iter().peekable(),
            backdrop_blurs_start: 0,
            backdrop_blurs_iter: self.backdrop_blurs.iter().peekable(),
            filter_starts_start: 0,
            filter_starts_iter: self.filter_starts.iter().peekable(),
            filter_ends_start: 0,
            filter_ends_iter: self.filter_ends.iter().peekable(),
        }
    }
}

/// Sorts small `(key, index)` pairs instead of the primitives themselves, then moves each
/// primitive into place once. Primitives are large, so a comparison sort that shuffles them
/// directly spends most of its time copying. Ties keep insertion order, as `sort_by_key`
/// does, because the index is part of what is sorted.
fn sort_in_place<T: Copy>(
    primitives: &mut [T],
    keys: &mut Vec<(u64, u32)>,
    key: impl Fn(&T) -> (u32, u32),
) {
    if primitives.is_sorted_by_key(&key) {
        return;
    }
    keys.clear();
    keys.extend(primitives.iter().enumerate().map(|(index, primitive)| {
        let (major, minor) = key(primitive);
        ((major as u64) << 32 | minor as u64, index as u32)
    }));
    keys.sort_unstable();

    // `keys[target].1` is the source index for `target`. Follow each cycle of that
    // permutation, marking visited slots by pointing them at themselves.
    for start in 0..primitives.len() {
        if keys[start].1 as usize == start {
            continue;
        }
        let displaced = primitives[start];
        let mut target = start;
        loop {
            let source = keys[target].1 as usize;
            keys[target].1 = target as u32;
            if source == start {
                primitives[target] = displaced;
                break;
            }
            primitives[target] = primitives[source];
            target = source;
        }
    }
}

/// The depth step between consecutive quads in a frame with `quad_count` quads.
pub fn quad_depth_scale(quad_count: usize) -> f32 {
    let denominator = (quad_count.min((1 << 24) - 1) + 1).next_power_of_two();
    1.0 / denominator as f32
}

/// Maps a quad's index in [`Scene::quads`] to depth, with greater values closer.
pub fn quad_depth(quad_id: u32, scale: f32) -> f32 {
    ((quad_id + 1) as f32 * scale).min(1.0)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Default)]
#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
pub(crate) enum PrimitiveKind {
    FilterStart,
    Shadow,
    #[default]
    Quad,
    Path,
    Underline,
    MonochromeSprite,
    SubpixelSprite,
    PolychromeSprite,
    Surface,
    BackdropBlur,
    FilterEnd,
}

impl PrimitiveKind {
    /// We guarantee that overlapping primitives are drawn in paint order.
    /// But, to improve GPU draw batching, the renderer sorts primitives that
    /// share a draw order by kind, then by atlas texture, and only then in
    /// paint order. So, a primitive can only share the draw order of the
    /// topmost primitive it overlaps if that primitive's kind is at most the
    /// one returned here. Otherwise, it needs a new draw order.
    fn max_shared_kind(self) -> Self {
        match self {
            Self::MonochromeSprite => Self::Underline,
            Self::SubpixelSprite => Self::MonochromeSprite,
            Self::PolychromeSprite => Self::SubpixelSprite,
            Self::BackdropBlur => Self::Shadow,
            Self::FilterEnd => Self::FilterStart,
            kind => kind,
        }
    }
}

pub(crate) enum PaintOperation {
    Primitive(Primitive),
    StartLayer,
    EndLayer,
}

#[derive(Clone)]
#[expect(missing_docs)]
pub enum Primitive {
    Shadow(Shadow),
    Quad(Quad),
    Path(PaintedPath),
    Underline(Underline),
    MonochromeSprite(MonochromeSprite),
    SubpixelSprite(SubpixelSprite),
    PolychromeSprite(PolychromeSprite),
    Surface(PaintSurface),
    BackdropBlur(BackdropBlur),
    FilterStart(ElementFilter),
    FilterEnd(ElementFilter),
}

#[expect(missing_docs)]
impl Primitive {
    pub(crate) fn kind(&self) -> PrimitiveKind {
        match self {
            Primitive::Shadow(_) => PrimitiveKind::Shadow,
            Primitive::Quad(_) => PrimitiveKind::Quad,
            Primitive::Path(_) => PrimitiveKind::Path,
            Primitive::Underline(_) => PrimitiveKind::Underline,
            Primitive::MonochromeSprite(_) => PrimitiveKind::MonochromeSprite,
            Primitive::SubpixelSprite(_) => PrimitiveKind::SubpixelSprite,
            Primitive::PolychromeSprite(_) => PrimitiveKind::PolychromeSprite,
            Primitive::Surface(_) => PrimitiveKind::Surface,
            Primitive::BackdropBlur(_) => PrimitiveKind::BackdropBlur,
            Primitive::FilterStart(_) => PrimitiveKind::FilterStart,
            Primitive::FilterEnd(_) => PrimitiveKind::FilterEnd,
        }
    }

    pub fn bounds(&self) -> &Bounds<ScaledPixels> {
        match self {
            Primitive::Shadow(shadow) => &shadow.bounds,
            Primitive::Quad(quad) => &quad.bounds,
            Primitive::Path(path) => &path.bounds,
            Primitive::Underline(underline) => &underline.bounds,
            Primitive::MonochromeSprite(sprite) => &sprite.bounds,
            Primitive::SubpixelSprite(sprite) => &sprite.bounds,
            Primitive::PolychromeSprite(sprite) => &sprite.bounds,
            Primitive::Surface(surface) => &surface.bounds,
            Primitive::BackdropBlur(blur) => &blur.bounds,
            Primitive::FilterStart(filter) | Primitive::FilterEnd(filter) => &filter.bounds,
        }
    }

    fn apply_paint_transform(
        &mut self,
        transform: PaintTransform,
        outer_mask: &ContentMask<ScaledPixels>,
    ) {
        match self {
            Primitive::Shadow(shadow) => {
                shadow.bounds = transform.bounds(shadow.bounds);
                shadow.shape_bounds = transform.bounds(shadow.shape_bounds);
                shadow.corner_radii = transform.corners(shadow.corner_radii);
                shadow.shape_corner_radii = transform.corners(shadow.shape_corner_radii);
                shadow.blur_radius = transform.length(shadow.blur_radius);
                shadow.content_mask = transform.content_mask(&shadow.content_mask, outer_mask);
            }
            Primitive::Quad(quad) => {
                quad.bounds = transform.bounds(quad.bounds);
                quad.corner_radii = transform.corners(quad.corner_radii);
                quad.border_widths = Edges {
                    top: transform.vertical_length(quad.border_widths.top),
                    right: transform.horizontal_length(quad.border_widths.right),
                    bottom: transform.vertical_length(quad.border_widths.bottom),
                    left: transform.horizontal_length(quad.border_widths.left),
                };
                quad.content_mask = transform.content_mask(&quad.content_mask, outer_mask);
            }
            Primitive::Path(_) => {}
            Primitive::Underline(underline) => {
                underline.bounds = transform.bounds(underline.bounds);
                underline.thickness = transform.vertical_length(underline.thickness);
                underline.content_mask =
                    transform.content_mask(&underline.content_mask, outer_mask);
            }
            Primitive::MonochromeSprite(sprite) => {
                sprite.bounds = transform.bounds(sprite.bounds);
                sprite.transformation = transform.conjugate(sprite.transformation);
                sprite.content_mask = transform.content_mask(&sprite.content_mask, outer_mask);
            }
            Primitive::SubpixelSprite(sprite) => {
                sprite.bounds = transform.bounds(sprite.bounds);
                sprite.transformation = transform.conjugate(sprite.transformation);
                sprite.content_mask = transform.content_mask(&sprite.content_mask, outer_mask);
            }
            Primitive::PolychromeSprite(sprite) => {
                sprite.bounds = transform.bounds(sprite.bounds);
                sprite.corner_radii = transform.corners(sprite.corner_radii);
                sprite.transformation = transform.conjugate(sprite.transformation);
                sprite.content_mask = transform.content_mask(&sprite.content_mask, outer_mask);
            }
            Primitive::Surface(surface) => {
                surface.bounds = transform.bounds(surface.bounds);
                surface.content_mask = transform.content_mask(&surface.content_mask, outer_mask);
            }
            Primitive::BackdropBlur(blur) => {
                blur.bounds = transform.bounds(blur.bounds);
                blur.corner_radii = transform.corners(blur.corner_radii);
                blur.radius = transform.length(blur.radius);
                blur.content_mask = transform.content_mask(&blur.content_mask, outer_mask);
            }
            Primitive::FilterStart(filter) | Primitive::FilterEnd(filter) => {
                filter.bounds = transform.bounds(filter.bounds);
                filter.radius = transform.length(filter.radius);
                filter.perspective = transform.vertical_length(filter.perspective);
                filter.origin = transform.point(filter.origin);
                filter.content_mask = transform.content_mask(&filter.content_mask, outer_mask);
            }
        }
    }

    fn transformation(&self) -> TransformationMatrix {
        match self {
            Primitive::MonochromeSprite(sprite) => sprite.transformation,
            Primitive::SubpixelSprite(sprite) => sprite.transformation,
            Primitive::PolychromeSprite(sprite) => sprite.transformation,
            _ => TransformationMatrix::unit(),
        }
    }

    fn clipped_bounds(&self) -> Bounds<ScaledPixels> {
        let clipped = self
            .transformation()
            .transform_bounds(*self.bounds())
            .intersect(&self.content_mask().bounds);
        match self {
            // A blur reads its surroundings, so it must be ordered after
            // everything it samples and before everything drawn over that area.
            Primitive::BackdropBlur(blur) if !clipped.is_empty() => {
                clipped.dilate(blur.sample_reach())
            }
            _ => clipped,
        }
    }

    pub fn content_mask(&self) -> &ContentMask<ScaledPixels> {
        match self {
            Primitive::Shadow(shadow) => &shadow.content_mask,
            Primitive::Quad(quad) => &quad.content_mask,
            Primitive::Path(path) => &path.paint.content_mask,
            Primitive::Underline(underline) => &underline.content_mask,
            Primitive::MonochromeSprite(sprite) => &sprite.content_mask,
            Primitive::SubpixelSprite(sprite) => &sprite.content_mask,
            Primitive::PolychromeSprite(sprite) => &sprite.content_mask,
            Primitive::Surface(surface) => &surface.content_mask,
            Primitive::BackdropBlur(blur) => &blur.content_mask,
            Primitive::FilterStart(filter) | Primitive::FilterEnd(filter) => &filter.content_mask,
        }
    }
}

#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
struct BatchIterator<'a> {
    shadows_start: usize,
    shadows_iter: Peekable<slice::Iter<'a, Shadow>>,
    quads_start: usize,
    quads_iter: Peekable<slice::Iter<'a, Quad>>,
    paths_start: usize,
    paths_iter: Peekable<slice::Iter<'a, PaintedPath>>,
    underlines_start: usize,
    underlines_iter: Peekable<slice::Iter<'a, Underline>>,
    monochrome_sprites_start: usize,
    monochrome_sprites_iter: Peekable<slice::Iter<'a, MonochromeSprite>>,
    subpixel_sprites_start: usize,
    subpixel_sprites_iter: Peekable<slice::Iter<'a, SubpixelSprite>>,
    polychrome_sprites_start: usize,
    polychrome_sprites_iter: Peekable<slice::Iter<'a, PolychromeSprite>>,
    surfaces_start: usize,
    surfaces_iter: Peekable<slice::Iter<'a, PaintSurface>>,
    backdrop_blurs_start: usize,
    backdrop_blurs_iter: Peekable<slice::Iter<'a, BackdropBlur>>,
    filter_starts_start: usize,
    filter_starts_iter: Peekable<slice::Iter<'a, ElementFilter>>,
    filter_ends_start: usize,
    filter_ends_iter: Peekable<slice::Iter<'a, ElementFilter>>,
}

impl<'a> Iterator for BatchIterator<'a> {
    type Item = PrimitiveBatch;

    fn next(&mut self) -> Option<Self::Item> {
        let mut orders_and_kinds = [
            (
                self.shadows_iter.peek().map(|s| s.order),
                PrimitiveKind::Shadow,
            ),
            (self.quads_iter.peek().map(|q| q.order), PrimitiveKind::Quad),
            (
                self.paths_iter.peek().map(|path| path.order),
                PrimitiveKind::Path,
            ),
            (
                self.underlines_iter.peek().map(|u| u.order),
                PrimitiveKind::Underline,
            ),
            (
                self.monochrome_sprites_iter.peek().map(|s| s.order),
                PrimitiveKind::MonochromeSprite,
            ),
            (
                self.subpixel_sprites_iter.peek().map(|s| s.order),
                PrimitiveKind::SubpixelSprite,
            ),
            (
                self.polychrome_sprites_iter.peek().map(|s| s.order),
                PrimitiveKind::PolychromeSprite,
            ),
            (
                self.surfaces_iter.peek().map(|s| s.order),
                PrimitiveKind::Surface,
            ),
            (
                self.backdrop_blurs_iter.peek().map(|blur| blur.order),
                PrimitiveKind::BackdropBlur,
            ),
            (
                self.filter_starts_iter.peek().map(|blur| blur.order),
                PrimitiveKind::FilterStart,
            ),
            (
                self.filter_ends_iter.peek().map(|blur| blur.order),
                PrimitiveKind::FilterEnd,
            ),
        ];
        orders_and_kinds.sort_by_key(|(order, kind)| (order.unwrap_or(u32::MAX), *kind));

        let first = orders_and_kinds[0];
        let second = orders_and_kinds[1];
        let (batch_kind, max_order_and_kind) = if first.0.is_some() {
            (first.1, (second.0.unwrap_or(u32::MAX), second.1))
        } else {
            return None;
        };

        match batch_kind {
            PrimitiveKind::Shadow => {
                let shadows_start = self.shadows_start;
                let mut shadows_end = shadows_start + 1;
                self.shadows_iter.next();
                while self
                    .shadows_iter
                    .next_if(|shadow| (shadow.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    shadows_end += 1;
                }
                self.shadows_start = shadows_end;
                Some(PrimitiveBatch::Shadows(shadows_start..shadows_end))
            }
            PrimitiveKind::Quad => {
                let quads_start = self.quads_start;
                let mut quads_end = quads_start + 1;
                self.quads_iter.next();
                while self
                    .quads_iter
                    .next_if(|quad| (quad.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    quads_end += 1;
                }
                self.quads_start = quads_end;
                Some(PrimitiveBatch::Quads(quads_start..quads_end))
            }
            PrimitiveKind::Path => {
                let paths_start = self.paths_start;
                let mut paths_end = paths_start + 1;
                self.paths_iter.next();
                while self
                    .paths_iter
                    .next_if(|path| (path.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    paths_end += 1;
                }
                self.paths_start = paths_end;
                Some(PrimitiveBatch::Paths(paths_start..paths_end))
            }
            PrimitiveKind::Underline => {
                let underlines_start = self.underlines_start;
                let mut underlines_end = underlines_start + 1;
                self.underlines_iter.next();
                while self
                    .underlines_iter
                    .next_if(|underline| (underline.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    underlines_end += 1;
                }
                self.underlines_start = underlines_end;
                Some(PrimitiveBatch::Underlines(underlines_start..underlines_end))
            }
            PrimitiveKind::MonochromeSprite => {
                let texture_id = self.monochrome_sprites_iter.peek().unwrap().tile.texture_id;
                let sprites_start = self.monochrome_sprites_start;
                let mut sprites_end = sprites_start + 1;
                self.monochrome_sprites_iter.next();
                while self
                    .monochrome_sprites_iter
                    .next_if(|sprite| {
                        (sprite.order, batch_kind) < max_order_and_kind
                            && sprite.tile.texture_id == texture_id
                    })
                    .is_some()
                {
                    sprites_end += 1;
                }
                self.monochrome_sprites_start = sprites_end;
                Some(PrimitiveBatch::MonochromeSprites {
                    texture_id,
                    range: sprites_start..sprites_end,
                })
            }
            PrimitiveKind::SubpixelSprite => {
                let texture_id = self.subpixel_sprites_iter.peek().unwrap().tile.texture_id;
                let sprites_start = self.subpixel_sprites_start;
                let mut sprites_end = sprites_start + 1;
                self.subpixel_sprites_iter.next();
                while self
                    .subpixel_sprites_iter
                    .next_if(|sprite| {
                        (sprite.order, batch_kind) < max_order_and_kind
                            && sprite.tile.texture_id == texture_id
                    })
                    .is_some()
                {
                    sprites_end += 1;
                }
                self.subpixel_sprites_start = sprites_end;
                Some(PrimitiveBatch::SubpixelSprites {
                    texture_id,
                    range: sprites_start..sprites_end,
                })
            }
            PrimitiveKind::PolychromeSprite => {
                let texture_id = self.polychrome_sprites_iter.peek().unwrap().tile.texture_id;
                let sprites_start = self.polychrome_sprites_start;
                let mut sprites_end = sprites_start + 1;
                self.polychrome_sprites_iter.next();
                while self
                    .polychrome_sprites_iter
                    .next_if(|sprite| {
                        (sprite.order, batch_kind) < max_order_and_kind
                            && sprite.tile.texture_id == texture_id
                    })
                    .is_some()
                {
                    sprites_end += 1;
                }
                self.polychrome_sprites_start = sprites_end;
                Some(PrimitiveBatch::PolychromeSprites {
                    texture_id,
                    range: sprites_start..sprites_end,
                })
            }
            PrimitiveKind::Surface => {
                let surfaces_start = self.surfaces_start;
                let mut surfaces_end = surfaces_start + 1;
                self.surfaces_iter.next();
                while self
                    .surfaces_iter
                    .next_if(|surface| (surface.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    surfaces_end += 1;
                }
                self.surfaces_start = surfaces_end;
                Some(PrimitiveBatch::Surfaces(surfaces_start..surfaces_end))
            }
            PrimitiveKind::BackdropBlur => {
                let blurs_start = self.backdrop_blurs_start;
                let mut blurs_end = blurs_start + 1;
                self.backdrop_blurs_iter.next();
                while self
                    .backdrop_blurs_iter
                    .next_if(|blur| (blur.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    blurs_end += 1;
                }
                self.backdrop_blurs_start = blurs_end;
                Some(PrimitiveBatch::BackdropBlurs(blurs_start..blurs_end))
            }
            PrimitiveKind::FilterStart => {
                let index = self.filter_starts_start;
                self.filter_starts_iter.next();
                self.filter_starts_start = index + 1;
                Some(PrimitiveBatch::FilterStart(index))
            }
            PrimitiveKind::FilterEnd => {
                let index = self.filter_ends_start;
                self.filter_ends_iter.next();
                self.filter_ends_start = index + 1;
                Some(PrimitiveBatch::FilterEnd(index))
            }
        }
    }
}

#[derive(Debug)]
#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
#[allow(missing_docs)]
pub enum PrimitiveBatch {
    Shadows(Range<usize>),
    Quads(Range<usize>),
    Paths(Range<usize>),
    Underlines(Range<usize>),
    MonochromeSprites {
        texture_id: AtlasTextureId,
        range: Range<usize>,
    },
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    SubpixelSprites {
        texture_id: AtlasTextureId,
        range: Range<usize>,
    },
    PolychromeSprites {
        texture_id: AtlasTextureId,
        range: Range<usize>,
    },
    Surfaces(Range<usize>),
    BackdropBlurs(Range<usize>),
    FilterStart(usize),
    FilterEnd(usize),
}

impl PrimitiveBatch {
    #[expect(missing_docs)]
    pub fn label(&self) -> String {
        match self {
            Self::Shadows(range) => format!("shadows ({})", range.len()),
            Self::Quads(range) => format!("quads ({})", range.len()),
            Self::Paths(range) => format!("paths ({})", range.len()),
            Self::Underlines(range) => format!("underlines ({})", range.len()),
            Self::MonochromeSprites { texture_id, range } => {
                format!(
                    "monochrome sprites ({}) on atlas {}",
                    range.len(),
                    texture_id.index
                )
            }
            Self::SubpixelSprites { texture_id, range } => {
                format!(
                    "subpixel sprites ({}) on atlas {}",
                    range.len(),
                    texture_id.index
                )
            }
            Self::PolychromeSprites { texture_id, range } => {
                format!(
                    "polychrome sprites ({}) on atlas {}",
                    range.len(),
                    texture_id.index
                )
            }
            Self::Surfaces(range) => format!("surfaces ({})", range.len()),
            Self::BackdropBlurs(range) => format!("backdrop blurs ({})", range.len()),
            Self::FilterStart(index) => format!("filter start ({index})"),
            Self::FilterEnd(index) => format!("filter end ({index})"),
        }
    }
}

#[derive(Default, Debug, Copy, Clone)]
#[repr(C)]
#[expect(missing_docs)]
pub struct Quad {
    pub order: DrawOrder,
    pub border_style: BorderStyle,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub background: Background,
    pub border_color: Hsla,
    pub corner_radii: Corners<ScaledPixels>,
    pub border_widths: Edges<ScaledPixels>,
}

impl From<Quad> for Primitive {
    fn from(quad: Quad) -> Self {
        Primitive::Quad(quad)
    }
}

/// Blurs what was painted behind `bounds`, like CSS `backdrop-filter: blur()`.
#[derive(Debug, Copy, Clone)]
#[repr(C)]
pub struct BackdropBlur {
    /// The draw order.
    pub order: DrawOrder,
    /// The Gaussian standard deviation in device pixels (the CSS blur radius).
    pub radius: ScaledPixels,
    /// The area whose backdrop is blurred.
    pub bounds: Bounds<ScaledPixels>,
    /// The clip applied to the blurred area.
    pub content_mask: ContentMask<ScaledPixels>,
    /// The corner radii of the blurred area.
    pub corner_radii: Corners<ScaledPixels>,
    /// The CSS `saturate()` factor applied after blurring (1.0 leaves colors alone).
    pub saturation: f32,
    /// The opacity of the blurred backdrop.
    pub opacity: f32,
}

impl BackdropBlur {
    /// How far outside its bounds the blur reads, in device pixels.
    pub fn sample_reach(&self) -> ScaledPixels {
        ScaledPixels((self.radius.0 * 3.0).ceil())
    }
}

impl From<BackdropBlur> for Primitive {
    fn from(blur: BackdropBlur) -> Self {
        Primitive::BackdropBlur(blur)
    }
}

/// Paints everything between a [`Primitive::FilterStart`] and the matching
/// [`Primitive::FilterEnd`] as one image, blurred like CSS `filter: blur()` and tilted like
/// CSS `transform: perspective() rotateX()`.
#[derive(Debug, Copy, Clone)]
#[repr(C)]
pub struct ElementFilter {
    /// The draw order.
    pub order: DrawOrder,
    /// The Gaussian standard deviation in device pixels (the CSS blur radius), zero for none.
    pub radius: ScaledPixels,
    /// The tilt around the horizontal line through `origin` in radians, zero for none. Positive
    /// values tip the top away from the viewer, like CSS `rotateX()`.
    pub rotate_x: f32,
    /// The distance from the viewer to the untilted plane in device pixels, like CSS
    /// `perspective()`.
    pub perspective: ScaledPixels,
    /// The point the tilt turns around.
    pub origin: Point<ScaledPixels>,
    /// The area the group is painted into before it is blurred and tilted, already grown by
    /// the blur's reach.
    pub bounds: Bounds<ScaledPixels>,
    /// The clip applied to the filtered group.
    pub content_mask: ContentMask<ScaledPixels>,
}

#[derive(Debug, Copy, Clone)]
#[repr(C)]
#[expect(missing_docs)]
pub struct Underline {
    pub order: DrawOrder,
    pub pad: u32, // align to 8 bytes
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub thickness: ScaledPixels,
    pub wavy: PaddedBool32,
}

impl From<Underline> for Primitive {
    fn from(underline: Underline) -> Self {
        Primitive::Underline(underline)
    }
}

#[derive(Debug, Copy, Clone)]
#[repr(C)]
#[expect(missing_docs)]
pub struct Shadow {
    pub order: DrawOrder,
    pub blur_radius: ScaledPixels,
    pub bounds: Bounds<ScaledPixels>,
    pub corner_radii: Corners<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub shape_bounds: Bounds<ScaledPixels>,
    pub shape_corner_radii: Corners<ScaledPixels>,
    pub inset: PaddedBool32,
    pub pad: u32, // align to 8 bytes
}

impl From<Shadow> for Primitive {
    fn from(shadow: Shadow) -> Self {
        Primitive::Shadow(shadow)
    }
}

/// The style of a border.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[repr(C)]
pub enum BorderStyle {
    /// A solid border.
    #[default]
    Solid = 0,
    /// A dashed border.
    Dashed = 1,
}

/// A data type representing a 2 dimensional transformation that can be applied to an element.
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
pub struct TransformationMatrix {
    /// 2x2 matrix containing rotation and scale,
    /// stored row-major
    pub rotation_scale: [[f32; 2]; 2],
    /// translation vector
    pub translation: [f32; 2],
}

impl Eq for TransformationMatrix {}

/// A scale followed by a translation, applied to everything an element paints, like CSS
/// `transform: translate(..) scale(..)`. Maps a point `p` to `p * scale + offset`, with a
/// separate scale per axis. Axis aligned, so rectangles stay rectangles and every primitive can
/// be mapped on the CPU.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaintTransform {
    /// The horizontal scale factor.
    pub scale_x: f32,
    /// The vertical scale factor.
    pub scale_y: f32,
    /// The translation applied after scaling, in scaled pixels.
    pub offset: Point<ScaledPixels>,
}

impl PaintTransform {
    /// Scales by `scale` around `origin`, then moves by `translate`.
    pub fn around(origin: Point<ScaledPixels>, scale: f32, translate: Point<ScaledPixels>) -> Self {
        Self::around_axes(origin, Size::new(scale, scale), translate)
    }

    /// Scales by `scale.width` horizontally and `scale.height` vertically around `origin`, then
    /// moves by `translate`.
    pub fn around_axes(
        origin: Point<ScaledPixels>,
        scale: Size<f32>,
        translate: Point<ScaledPixels>,
    ) -> Self {
        Self {
            scale_x: scale.width,
            scale_y: scale.height,
            offset: Point::new(
                ScaledPixels(origin.x.0 * (1.0 - scale.width) + translate.x.0),
                ScaledPixels(origin.y.0 * (1.0 - scale.height) + translate.y.0),
            ),
        }
    }

    /// Whether the transform leaves everything where it is.
    pub fn is_identity(&self) -> bool {
        self.scale_x == 1.0
            && self.scale_y == 1.0
            && self.offset.x.0 == 0.0
            && self.offset.y.0 == 0.0
    }

    /// The transform that applies `self` first, then `outer`.
    pub fn then(self, outer: PaintTransform) -> Self {
        Self {
            scale_x: self.scale_x * outer.scale_x,
            scale_y: self.scale_y * outer.scale_y,
            offset: Point::new(
                ScaledPixels(self.offset.x.0 * outer.scale_x + outer.offset.x.0),
                ScaledPixels(self.offset.y.0 * outer.scale_y + outer.offset.y.0),
            ),
        }
    }

    /// Maps a point.
    pub fn point(&self, point: Point<ScaledPixels>) -> Point<ScaledPixels> {
        Point::new(
            ScaledPixels(point.x.0 * self.scale_x + self.offset.x.0),
            ScaledPixels(point.y.0 * self.scale_y + self.offset.y.0),
        )
    }

    /// Maps a horizontal length, which only scales.
    pub fn horizontal_length(&self, length: ScaledPixels) -> ScaledPixels {
        ScaledPixels(length.0 * self.scale_x)
    }

    /// Maps a vertical length, which only scales.
    pub fn vertical_length(&self, length: ScaledPixels) -> ScaledPixels {
        ScaledPixels(length.0 * self.scale_y)
    }

    /// Maps a length without a direction (a blur radius), scaled by the geometric mean of the
    /// two axes so the area it covers scales like the element.
    pub fn length(&self, length: ScaledPixels) -> ScaledPixels {
        ScaledPixels(length.0 * (self.scale_x * self.scale_y).abs().sqrt())
    }

    /// Maps bounds.
    pub fn bounds(&self, bounds: Bounds<ScaledPixels>) -> Bounds<ScaledPixels> {
        Bounds {
            origin: self.point(bounds.origin),
            size: Size {
                width: self.horizontal_length(bounds.size.width),
                height: self.vertical_length(bounds.size.height),
            },
        }
    }

    fn corners(&self, corners: Corners<ScaledPixels>) -> Corners<ScaledPixels> {
        let corner_scale = self.scale_x.min(self.scale_y);
        let radius = |radius: ScaledPixels| ScaledPixels(radius.0 * corner_scale);
        Corners {
            top_left: radius(corners.top_left),
            top_right: radius(corners.top_right),
            bottom_right: radius(corners.bottom_right),
            bottom_left: radius(corners.bottom_left),
        }
    }

    fn content_mask(
        &self,
        mask: &ContentMask<ScaledPixels>,
        outer_mask: &ContentMask<ScaledPixels>,
    ) -> ContentMask<ScaledPixels> {
        ContentMask {
            bounds: self.bounds(mask.bounds).intersect(&outer_mask.bounds),
        }
    }

    fn matrix(&self) -> TransformationMatrix {
        TransformationMatrix {
            rotation_scale: [[self.scale_x, 0.0], [0.0, self.scale_y]],
            translation: [self.offset.x.0, self.offset.y.0],
        }
    }

    fn inverse_matrix(&self) -> TransformationMatrix {
        let invert = |scale: f32| {
            if scale.abs() <= f32::EPSILON {
                0.0
            } else {
                1.0 / scale
            }
        };
        let inverse_x = invert(self.scale_x);
        let inverse_y = invert(self.scale_y);
        TransformationMatrix {
            rotation_scale: [[inverse_x, 0.0], [0.0, inverse_y]],
            translation: [-self.offset.x.0 * inverse_x, -self.offset.y.0 * inverse_y],
        }
    }

    /// Re-expresses a sprite's own matrix for its transformed bounds, so a rotated sprite still
    /// rotates around the same point of the transformed element.
    fn conjugate(&self, matrix: TransformationMatrix) -> TransformationMatrix {
        if matrix == TransformationMatrix::unit() {
            return matrix;
        }
        self.matrix().compose(matrix).compose(self.inverse_matrix())
    }
}

impl TransformationMatrix {
    /// The unit matrix, has no effect.
    pub fn unit() -> Self {
        Self {
            rotation_scale: [[1.0, 0.0], [0.0, 1.0]],
            translation: [0.0, 0.0],
        }
    }

    /// Move the origin by a given point
    pub fn translate(self, point: Point<ScaledPixels>) -> Self {
        self.compose(Self {
            rotation_scale: [[1.0, 0.0], [0.0, 1.0]],
            translation: [point.x.0, point.y.0],
        })
    }

    /// Clockwise rotation in radians around the origin
    pub fn rotate(self, angle: Radians) -> Self {
        self.compose(Self {
            rotation_scale: [
                [angle.0.cos(), -angle.0.sin()],
                [angle.0.sin(), angle.0.cos()],
            ],
            translation: [0.0, 0.0],
        })
    }

    /// Scale around the origin
    pub fn scale(self, size: Size<f32>) -> Self {
        self.compose(Self {
            rotation_scale: [[size.width, 0.0], [0.0, size.height]],
            translation: [0.0, 0.0],
        })
    }

    /// Perform matrix multiplication with another transformation
    /// to produce a new transformation that is the result of
    /// applying both transformations: first, `other`, then `self`.
    #[inline]
    pub fn compose(self, other: TransformationMatrix) -> TransformationMatrix {
        if other == Self::unit() {
            return self;
        }
        // Perform matrix multiplication
        TransformationMatrix {
            rotation_scale: [
                [
                    self.rotation_scale[0][0] * other.rotation_scale[0][0]
                        + self.rotation_scale[0][1] * other.rotation_scale[1][0],
                    self.rotation_scale[0][0] * other.rotation_scale[0][1]
                        + self.rotation_scale[0][1] * other.rotation_scale[1][1],
                ],
                [
                    self.rotation_scale[1][0] * other.rotation_scale[0][0]
                        + self.rotation_scale[1][1] * other.rotation_scale[1][0],
                    self.rotation_scale[1][0] * other.rotation_scale[0][1]
                        + self.rotation_scale[1][1] * other.rotation_scale[1][1],
                ],
            ],
            translation: [
                self.translation[0]
                    + self.rotation_scale[0][0] * other.translation[0]
                    + self.rotation_scale[0][1] * other.translation[1],
                self.translation[1]
                    + self.rotation_scale[1][0] * other.translation[0]
                    + self.rotation_scale[1][1] * other.translation[1],
            ],
        }
    }

    /// The smallest bounds that contain `bounds` once it is transformed.
    pub(crate) fn transform_bounds(&self, bounds: Bounds<ScaledPixels>) -> Bounds<ScaledPixels> {
        if *self == Self::unit() {
            return bounds;
        }
        let [[xx, xy], [yx, yy]] = self.rotation_scale;
        let [translate_x, translate_y] = self.translation;
        let corners = [
            bounds.origin,
            bounds.top_right(),
            bounds.bottom_left(),
            bounds.bottom_right(),
        ]
        .map(|corner| {
            Point::new(
                ScaledPixels(xx * corner.x.0 + xy * corner.y.0 + translate_x),
                ScaledPixels(yx * corner.x.0 + yy * corner.y.0 + translate_y),
            )
        });
        let [first, rest @ ..] = corners;
        let top_left = rest.iter().fold(first, |min, corner| min.min(corner));
        let bottom_right = rest.iter().fold(first, |max, corner| max.max(corner));
        Bounds::from_corners(top_left, bottom_right)
    }

    /// Apply transformation to a point, mainly useful for debugging
    pub fn apply(&self, point: Point<Pixels>) -> Point<Pixels> {
        let input = [point.x.0, point.y.0];
        let mut output = self.translation;
        for (i, output_cell) in output.iter_mut().enumerate() {
            for (k, input_cell) in input.iter().enumerate() {
                *output_cell += self.rotation_scale[i][k] * *input_cell;
            }
        }
        Point::new(output[0].into(), output[1].into())
    }
}

impl Default for TransformationMatrix {
    fn default() -> Self {
        Self::unit()
    }
}

#[derive(Copy, Clone, Debug)]
#[repr(C)]
#[expect(missing_docs)]
pub struct MonochromeSprite {
    pub order: DrawOrder,
    pub animation: SpriteAnimationId,
    pub tile: AtlasTile,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub transformation: TransformationMatrix,
}

/// Refers to an animation of the scene a sprite is inserted into.
///
/// A single `u32` so it fits the sprite's existing padding and leaves the
/// instance layout unchanged on every backend; renderers ignore it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct SpriteAnimationId(u32);

impl SpriteAnimationId {
    /// No animation.
    pub const NONE: Self = Self(u32::MAX);

    /// No animation, and the monochrome renderers use the mask coverage as-is instead of
    /// applying the glyph contrast and gamma correction. Used for blurred glyph shadows,
    /// whose soft tails the correction would strengthen (CSS shadows are linear coverage).
    pub const NONE_LINEAR_COVERAGE: Self = Self(u32::MAX - 1);
}

impl Default for SpriteAnimationId {
    fn default() -> Self {
        Self::NONE
    }
}

/// A [`TimedTransformation`] the window applies to a sprite right before
/// every present, so the scene can be presented again without being redrawn.
#[derive(Copy, Clone, Debug)]
pub(crate) struct SpriteAnimation {
    transformation: TimedTransformation,
    center: Point<Pixels>,
    scale_factor: f32,
    base_color: Hsla,
    sprite_index: usize,
}

impl SpriteAnimation {
    pub(crate) fn new(
        transformation: TimedTransformation,
        center: Point<Pixels>,
        scale_factor: f32,
    ) -> Self {
        Self {
            transformation,
            center,
            scale_factor,
            base_color: Hsla::default(),
            sprite_index: usize::MAX,
        }
    }
}

impl From<MonochromeSprite> for Primitive {
    fn from(sprite: MonochromeSprite) -> Self {
        Primitive::MonochromeSprite(sprite)
    }
}

#[derive(Copy, Clone, Debug)]
#[repr(C)]
#[expect(missing_docs)]
pub struct SubpixelSprite {
    pub order: DrawOrder,
    pub pad: u32, // align to 8 bytes
    pub tile: AtlasTile,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub transformation: TransformationMatrix,
}

impl From<SubpixelSprite> for Primitive {
    fn from(sprite: SubpixelSprite) -> Self {
        Primitive::SubpixelSprite(sprite)
    }
}

#[derive(Copy, Clone, Debug)]
#[repr(C)]
#[expect(missing_docs)]
pub struct PolychromeSprite {
    pub order: DrawOrder,
    pub pad: u32,
    pub tile: AtlasTile,
    pub grayscale: PaddedBool32,
    pub opacity: f32,
    pub brightness: f32,
    pub saturation: f32,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub corner_radii: Corners<ScaledPixels>,
    pub transformation: TransformationMatrix,
}

impl From<PolychromeSprite> for Primitive {
    fn from(sprite: PolychromeSprite) -> Self {
        Primitive::PolychromeSprite(sprite)
    }
}

#[derive(Clone, Debug)]
#[allow(missing_docs)]
pub struct PaintSurface {
    pub order: DrawOrder,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    pub image_buffer: objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>,
}

impl From<PaintSurface> for Primitive {
    fn from(surface: PaintSurface) -> Self {
        Primitive::Surface(surface)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
#[expect(missing_docs)]
pub struct PathCurve {
    pub p0: Point<f32>,
    pub p1: Point<f32>,
    pub a: Point<f32>,
    pub b: Point<f32>,
    pub sign: f32,
    pub pad: u32, // align to 8 bytes
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
#[expect(missing_docs)]
pub struct PathPaint {
    /// The path's bounds, in device pixels.
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Background,
    pub even_odd: PaddedBool32,
    pub pad: u32, // align to 8 bytes
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
#[expect(missing_docs)]
pub struct PathTile {
    pub paint: u32,
    pub curve_start: u32,
    pub curve_count: u32,
    pub backdrop: i32,
    pub top_left: Point<f32>,
    pub bottom_right: Point<f32>,
    pub reference: Point<f32>,
    pub curves_top_left: Point<f32>,
    pub curves_bottom_right: Point<f32>,
}

#[derive(Clone, Debug)]
#[expect(missing_docs)]
pub struct PaintedPath {
    order: DrawOrder,
    bounds: Bounds<ScaledPixels>,
    tiles: Rc<PathTiles>,
    paint: PathPaint,
}

#[expect(missing_docs)]
impl PaintedPath {
    /// Bins `path` into tiles, to be filled with `color` within `content_mask`.
    pub fn new(
        path: Path,
        scale_factor: f32,
        content_mask: ContentMask<Pixels>,
        color: Background,
    ) -> Self {
        let content_mask = content_mask.scale(scale_factor);
        let mut tiles = path.bin(scale_factor);
        tiles.retain_visible(content_mask.bounds);
        let paint = PathPaint {
            bounds: tiles.bounds(),
            content_mask,
            color,
            even_odd: path.even_odd().into(),
            pad: 0,
        };
        Self {
            order: 0,
            bounds: tiles.painted_bounds(),
            tiles: Rc::new(tiles),
            paint,
        }
    }

    pub fn tile_count(&self) -> usize {
        self.tiles.tiles().len()
    }

    pub fn append_to(
        &self,
        paints: &mut Vec<PathPaint>,
        curves: &mut Vec<PathCurve>,
        tiles: &mut Vec<PathTile>,
    ) {
        let paint_index = paints.len() as u32;
        let curve_start = curves.len() as u32;
        paints.push(self.paint);
        curves.extend_from_slice(self.tiles.curves());
        tiles.extend(self.tiles.tiles().iter().map(|tile| PathTile {
            paint: paint_index,
            curve_start: curve_start + tile.curve_start,
            ..*tile
        }));
    }
}

impl From<PaintedPath> for Primitive {
    fn from(path: PaintedPath) -> Self {
        Primitive::Path(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{point, size};

    fn square(x: f32) -> Bounds<ScaledPixels> {
        Bounds {
            origin: point(ScaledPixels(x), ScaledPixels(0.)),
            size: size(ScaledPixels(10.), ScaledPixels(10.)),
        }
    }

    fn quad(x: f32) -> Quad {
        Quad {
            bounds: square(x),
            content_mask: ContentMask { bounds: square(x) },
            ..Default::default()
        }
    }

    fn blur(x: f32, radius: f32) -> BackdropBlur {
        BackdropBlur {
            order: 0,
            radius: ScaledPixels(radius),
            bounds: square(x),
            content_mask: ContentMask {
                bounds: Bounds {
                    origin: point(ScaledPixels(-1000.), ScaledPixels(-1000.)),
                    size: size(ScaledPixels(4000.), ScaledPixels(4000.)),
                },
            },
            corner_radii: Corners::default(),
            saturation: 1.0,
            opacity: 1.0,
        }
    }

    fn filter_blur(left: f32) -> ElementFilter {
        ElementFilter {
            order: 0,
            radius: ScaledPixels(2.),
            rotate_x: 0.,
            perspective: ScaledPixels(0.),
            origin: point(ScaledPixels(left + 5.), ScaledPixels(5.)),
            bounds: square(left).dilate(ScaledPixels(6.)),
            content_mask: window_mask(),
        }
    }

    #[test]
    fn filter_blur_wraps_only_what_was_painted_inside_it() {
        let mut scene = Scene::default();
        scene.insert_primitive(quad(0.));
        scene.insert_primitive(Primitive::FilterStart(filter_blur(0.)));
        scene.insert_primitive(quad(0.));
        scene.insert_primitive(Primitive::FilterEnd(filter_blur(0.)));
        scene.insert_primitive(quad(0.));
        assert_eq!(
            batch_labels(&mut scene),
            [
                "quads (1)",
                "filter start (0)",
                "quads (1)",
                "filter end (0)",
                "quads (1)",
            ]
        );
    }

    #[test]
    fn filter_blur_inside_a_layer_starts_first_and_ends_last() {
        let mut scene = Scene::default();
        scene.insert_primitive(quad(0.));
        scene.push_layer();
        scene.insert_primitive(Primitive::FilterStart(filter_blur(0.)));
        scene.insert_primitive(quad(0.));
        scene.insert_primitive(Primitive::FilterEnd(filter_blur(0.)));
        scene.pop_layer();
        assert_eq!(
            batch_labels(&mut scene),
            [
                "quads (1)",
                "filter start (0)",
                "quads (1)",
                "filter end (0)",
            ]
        );
    }

    fn window_mask() -> ContentMask<ScaledPixels> {
        ContentMask {
            bounds: Bounds {
                origin: point(ScaledPixels(-1000.), ScaledPixels(-1000.)),
                size: size(ScaledPixels(4000.), ScaledPixels(4000.)),
            },
        }
    }

    #[test]
    fn paint_transforms_scale_around_the_origin_and_compose() {
        let mut scene = Scene::default();
        let lift = PaintTransform::around(
            point(ScaledPixels(5.), ScaledPixels(5.)),
            2.0,
            point(ScaledPixels(0.), ScaledPixels(-1.)),
        );
        scene.push_paint_transform(lift, window_mask());
        scene.insert_primitive(Quad {
            corner_radii: Corners::all(ScaledPixels(2.)),
            content_mask: window_mask(),
            ..quad(0.)
        });
        scene.push_paint_transform(
            PaintTransform::around(
                point(ScaledPixels(0.), ScaledPixels(0.)),
                0.5,
                point(ScaledPixels(0.), ScaledPixels(0.)),
            ),
            window_mask(),
        );
        scene.insert_primitive(Quad {
            content_mask: window_mask(),
            ..quad(0.)
        });
        scene.pop_paint_transform();
        scene.pop_paint_transform();
        scene.insert_primitive(quad(20.));
        scene.finish();
        let bounds: Vec<Bounds<ScaledPixels>> =
            scene.quads.iter().map(|quad| quad.bounds).collect();
        assert_eq!(
            bounds[0],
            Bounds {
                origin: point(ScaledPixels(-5.), ScaledPixels(-6.)),
                size: size(ScaledPixels(20.), ScaledPixels(20.)),
            }
        );
        assert_eq!(scene.quads[0].corner_radii.top_left, ScaledPixels(4.));
        assert_eq!(
            bounds[1],
            Bounds {
                origin: point(ScaledPixels(-5.), ScaledPixels(-6.)),
                size: size(ScaledPixels(10.), ScaledPixels(10.)),
            }
        );
        assert_eq!(bounds[2], square(20.));
    }

    #[test]
    fn paint_transforms_scale_each_axis_separately() {
        let mut scene = Scene::default();
        scene.push_paint_transform(
            PaintTransform::around_axes(
                point(ScaledPixels(5.), ScaledPixels(5.)),
                size(2.0, 0.5),
                point(ScaledPixels(0.), ScaledPixels(0.)),
            ),
            window_mask(),
        );
        scene.insert_primitive(Quad {
            corner_radii: Corners::all(ScaledPixels(4.)),
            border_widths: Edges::all(ScaledPixels(2.)),
            content_mask: window_mask(),
            ..quad(0.)
        });
        scene.pop_paint_transform();
        scene.finish();
        let drawn = &scene.quads[0];
        assert_eq!(
            drawn.bounds,
            Bounds {
                origin: point(ScaledPixels(-5.), ScaledPixels(2.5)),
                size: size(ScaledPixels(20.), ScaledPixels(5.)),
            }
        );
        assert_eq!(drawn.border_widths.left, ScaledPixels(4.));
        assert_eq!(drawn.border_widths.right, ScaledPixels(4.));
        assert_eq!(drawn.border_widths.top, ScaledPixels(1.));
        assert_eq!(drawn.border_widths.bottom, ScaledPixels(1.));
        assert_eq!(drawn.corner_radii.top_left, ScaledPixels(2.));
    }

    #[test]
    fn transformed_primitives_stay_inside_the_clip_from_before_the_transform() {
        let mut scene = Scene::default();
        let clip = ContentMask { bounds: square(0.) };
        scene.push_paint_transform(
            PaintTransform::around(
                point(ScaledPixels(5.), ScaledPixels(5.)),
                2.0,
                point(ScaledPixels(0.), ScaledPixels(0.)),
            ),
            clip,
        );
        scene.insert_primitive(quad(0.));
        scene.pop_paint_transform();
        scene.finish();
        assert_eq!(scene.quads[0].content_mask.bounds, clip.bounds);
    }

    #[test]
    fn backdrop_blur_draws_between_what_it_covers_and_what_covers_it() {
        let mut scene = Scene::default();
        scene.insert_primitive(quad(0.));
        scene.insert_primitive(quad(14.));
        scene.insert_primitive(blur(0., 2.));
        scene.insert_primitive(quad(0.));
        scene.finish();
        let batches: Vec<String> = scene.batches().map(|batch| batch.label()).collect();
        assert_eq!(
            batches,
            vec!["quads (2)", "backdrop blurs (1)", "quads (1)"],
            "the quad 4 px away is within the blur's 6 px reach, so it is drawn first"
        );
    }

    #[test]
    fn far_away_primitives_can_still_batch_around_a_blur() {
        let mut scene = Scene::default();
        scene.insert_primitive(blur(0., 1.));
        scene.insert_primitive(quad(100.));
        scene.finish();
        let batches: Vec<String> = scene.batches().map(|batch| batch.label()).collect();
        assert_eq!(batches, vec!["quads (1)", "backdrop blurs (1)"]);
    }

    fn underline(x: f32) -> Underline {
        Underline {
            order: 0,
            pad: 0,
            bounds: square(x),
            content_mask: ContentMask { bounds: square(x) },
            color: Hsla::default(),
            thickness: ScaledPixels(1.),
            wavy: false.into(),
        }
    }

    fn batch_labels(scene: &mut Scene) -> Vec<String> {
        scene.finish();
        scene.batches().map(|batch| batch.label()).collect()
    }

    #[test]
    fn layers_are_drawn_in_paint_order() {
        // A quad painted after a layer goes above it.
        let mut scene = Scene::default();
        scene.insert_primitive(quad(0.));
        scene.push_layer();
        scene.insert_primitive(underline(0.));
        scene.insert_primitive(underline(5.));
        scene.pop_layer();
        scene.insert_primitive(quad(5.));
        assert_eq!(
            batch_labels(&mut scene),
            ["quads (1)", "underlines (2)", "quads (1)"]
        );

        // A layer goes above the layer painted before it.
        let mut scene = Scene::default();
        scene.push_layer();
        scene.insert_primitive(underline(0.));
        scene.pop_layer();
        scene.push_layer();
        scene.insert_primitive(quad(5.));
        scene.pop_layer();
        assert_eq!(batch_labels(&mut scene), ["underlines (1)", "quads (1)"]);
    }

    #[test]
    fn nested_layers_are_drawn_above_their_parents() {
        // A layer has one draw order, so what it paints after a nested layer
        // still goes below that layer.
        let mut scene = Scene::default();
        scene.push_layer();
        scene.insert_primitive(underline(0.));
        scene.push_layer();
        scene.insert_primitive(quad(5.));
        scene.pop_layer();
        scene.insert_primitive(underline(5.));
        scene.pop_layer();
        assert_eq!(batch_labels(&mut scene), ["underlines (2)", "quads (1)"]);

        // The same holds when the nested layer shares its parent's order.
        let mut scene = Scene::default();
        scene.push_layer();
        scene.insert_primitive(quad(0.));
        scene.push_layer();
        scene.insert_primitive(quad(5.));
        scene.pop_layer();
        scene.insert_primitive(quad(8.));
        scene.pop_layer();
        assert_eq!(batch_labels(&mut scene), ["quads (3)"]);
        assert_eq!(
            scene
                .quads
                .iter()
                .map(|quad| quad.bounds)
                .collect::<Vec<_>>(),
            [square(0.), square(8.), square(5.)]
        );

        // A layer goes above the layers nested in the layer before it.
        let mut scene = Scene::default();
        scene.push_layer();
        scene.push_layer();
        scene.insert_primitive(underline(0.));
        scene.pop_layer();
        scene.pop_layer();
        scene.push_layer();
        scene.insert_primitive(quad(5.));
        scene.pop_layer();
        assert_eq!(batch_labels(&mut scene), ["underlines (1)", "quads (1)"]);
    }
}
