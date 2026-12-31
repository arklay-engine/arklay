//! RE 2's scene as a list of draws, for the GPU renderer: the software
//! renderer's own painter's list ([`gameplay_scene_items`]) in the order it
//! paints it ([`scene_draws`]), so both draw the same triangles and sprites,
//! lit, clipped and queued alike (Marni's alpha queue, `FUN_0040E820`).

use super::*;

/// One corner of an RE 2 model triangle as Marni hands it to Direct3D.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MarniCorner {
    /// Its place on the logical 320x240 frame.
    pub position: [f32; 2],
    /// Its depth, Marni's `sz`.
    pub sz: f32,
    /// Its view Z, which the texture coordinates and the shade are
    /// interpolated by.
    pub w: f32,
    /// Normalised texture coordinates, as [`MarniSampling`] reads them.
    pub uv: [f32; 2],
    /// The vertex colour, 1 the texel as stored.
    pub shade: [f32; 3],
}

/// How an RE 2 model triangle's texels are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MarniSampling {
    /// An untextured packet: white.
    Flat,
    /// The nearest texel of the whole page through the packet's CLUT row,
    /// its entry 0 transparent (a flat door's parts, `SetFiltering(0)`).
    Nearest,
    /// Bilinear over the Direct3D texture the packet samples
    /// ([`MarniSurface`]), wrapped: `width` columns of the page from `base`
    /// and all its rows, transparent past the page's last column (a
    /// character's surface is wider than a narrow TIM). A texel at column `c`
    /// went through CLUT row `rows[(c / 128).min(3)]`; a black one is
    /// transparent, but for a `character`'s STP black past entry 0, which is
    /// `(8, 0, 0)`.
    Filtered {
        base: u32,
        width: u32,
        rows: [u8; 4],
        character: bool,
    },
}

/// One RE 2 model triangle of the scene.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MarniTriangle {
    pub corners: [MarniCorner; 3],
    /// Index of its mesh, whose texture page it samples.
    pub texture: usize,
    /// The packet's own CLUT row: its knock-out twin's, and a `Nearest`
    /// texel's.
    pub row: usize,
    pub sampling: MarniSampling,
    /// The packet is semi-transparent: a texel blends at `alpha`, by `mix`.
    /// With a knock-out `twin`, only its STP texels do.
    pub blend: bool,
    pub alpha: f32,
    pub twin: bool,
    pub mix: PacketMix,
    /// Blended by the texel's alpha and writing no depth
    /// (`D3DTBLEND_MODULATEALPHA`): a semi-transparent packet, or a texture
    /// with transparent texels. Otherwise opaque, depth written.
    pub blended: bool,
    /// Direct3D's pixel centres are on whole coordinates: the triangle lies
    /// half a device pixel right and down of its corners.
    pub half_pixel: bool,
}

/// One draw of an RE 2 scene, in order.
#[derive(Debug, Clone)]
pub(crate) enum MarniDraw<'a> {
    Triangle(MarniTriangle),
    /// A ground shadow, each corner depth tested at its own `sz`
    /// ([`marni_sz`]) and never written.
    Shadow(ShadowPoly<'a>),
    /// A mask sprite: depth tested at `depth`'s `sz`, written with its flag.
    Mask {
        quad: MaskQuad,
        depth: Option<(f32, bool)>,
    },
    /// An effect billboard, with `depth` as a mask's; `None` paints over
    /// everything drawn so far.
    Effect {
        quad: EffectQuad,
        depth: Option<(f32, bool)>,
    },
    /// The frame so far, its background too, torn at this line
    /// ([`torn_rows`]): each row moves left, its right end as it was. The
    /// depth stays.
    Tear(u8),
}

/// An RE 2 scene's draws after its background, with Marni's `H / 2`.
#[derive(Debug, Clone)]
pub(crate) struct MarniScene<'a> {
    pub half: f32,
    pub draws: Vec<MarniDraw<'a>>,
}

impl MarniTriangle {
    fn new(triangle: &Triangle, texture: &Texture8, page: &PageFlags) -> Option<Self> {
        if texture.width == 0 || texture.height == 0 {
            return None;
        }
        let surface = marni_surface(triangle, texture);
        let sampling = match (triangle.flat, triangle.filtered) {
            (Some(_), _) => MarniSampling::Flat,
            (None, false) => MarniSampling::Nearest,
            (None, true) => {
                let palette = MarniPalette::of(triangle);
                MarniSampling::Filtered {
                    base: surface.base,
                    width: surface.width,
                    rows: std::array::from_fn(|strip| palette.row(strip * 128).min(255) as u8),
                    character: matches!(palette, MarniPalette::Strips(_)),
                }
            }
        };
        let corners = std::array::from_fn(|corner| {
            let vertex = &triangle.raster[corner];
            MarniCorner {
                position: vertex.position,
                sz: marni_sz(triangle.marni_half, vertex.w),
                w: vertex.w,
                uv: match sampling {
                    MarniSampling::Flat => [0.0; 2],
                    MarniSampling::Nearest => stored_uv(vertex, triangle.uv_nudge[corner], texture),
                    MarniSampling::Filtered { .. } => surface.uv(vertex, texture),
                },
                shade: vertex.shade,
            }
        });
        Some(Self {
            corners,
            texture: triangle.texture,
            row: triangle.palette_row,
            sampling,
            blend: triangle.blend,
            alpha: if triangle.blend {
                blend_alpha(triangle.blend_weight)
            } else {
                1.0
            },
            twin: page.twin,
            mix: triangle.mix,
            blended: writes_no_depth(triangle, page),
            half_pixel: triangle.filtered,
        })
    }
}

/// The draws of an RE 2 model on a screen (the gallery's), `triangles` given
/// in the order they are painted, as [`Framebuffer::rasterize_in_order`]
/// draws them: what Marni queues comes last.
pub(super) fn model_draws(triangles: &[Triangle], texture: &Texture8) -> Vec<MarniTriangle> {
    let mut twins = KnockoutTwins::default();
    let mut queue = MarniQueue::take();
    let mut draws = Vec::with_capacity(triangles.len());
    for (index, triangle) in triangles.iter().enumerate() {
        let page = twins.get(texture, triangle);
        if marni_queues(triangle, &page) {
            queue.push(triangle.queue_key, index, page);
        } else {
            draws.extend(MarniTriangle::new(triangle, texture, &page));
        }
    }
    for (_, index, page) in queue.sorted() {
        draws.extend(MarniTriangle::new(&triangles[*index], texture, page));
    }
    queue.recycle();
    draws
}

impl<'a> GameplayScene<'a> {
    /// The scene's draws when it is RE 2's (a room lit as RE 2's, or a door
    /// through RE 2's camera), which the software renderer draws on RE 2's
    /// display with Marni's depth and alpha queue; `None` for any other.
    pub(crate) fn marni(&self) -> Option<MarniScene<'a>> {
        if !(self.lighting.is_re2() || self.camera.near_clip) {
            return None;
        }
        let half = re2_near_clip(self.camera.fov) as f32;
        let items = gameplay_scene_items(
            self.meshes,
            self.shadows,
            self.ribbon,
            self.camera,
            self.lighting,
            self.mask_layer,
            self.effect_layer,
            self.mirror_from,
            self.mirror,
        );
        let textures: Vec<&Texture8> = self.meshes.iter().map(|mesh| mesh.texture).collect();
        let effect_pages: &[Option<&Image>] = self.effect_layer.map_or(&[], |layer| layer.pages);
        let mut draws = Vec::with_capacity(items.len());
        let (items, over) = split_torn(items, self.torn_line, self.mirror_from);
        let push = |items: &[SceneItem<'a>], draws: &mut Vec<MarniDraw<'a>>| {
            scene_draws(
                &textures,
                self.mask_layer.map(|layer| layer.page),
                effect_pages,
                items,
                Some(half),
                |draw| match draw {
                    SceneDraw::Shadow(poly) => draws.push(MarniDraw::Shadow(poly.clone())),
                    SceneDraw::Triangle {
                        triangle,
                        texture,
                        page,
                    } => draws.extend(
                        MarniTriangle::new(triangle, texture, &page).map(MarniDraw::Triangle),
                    ),
                    SceneDraw::Mask { quad, depth, .. } => {
                        draws.push(MarniDraw::Mask { quad: *quad, depth })
                    }
                    SceneDraw::Effect { quad, depth, .. } => {
                        draws.push(MarniDraw::Effect { quad: *quad, depth })
                    }
                },
            );
        };
        push(&items, &mut draws);
        if self.torn_line != 0 {
            draws.push(MarniDraw::Tear(self.torn_line));
            push(&over, &mut draws);
        }
        Some(MarniScene { half, draws })
    }
}
