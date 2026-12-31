//! Deterministic software rasterizer for the player model and room masks.
//!
//! [`Framebuffer::draw_model`] transforms a TMD mesh by the per-joint 4.12
//! matrices, shades every vertex normal against the entity's latched room
//! lights ([`Lighting::latched`]), sorts the triangles back-to-front and
//! rasterizes them into the RGBA8 buffer. ABE packets blend with the per-texel
//! STP selector the TIM CLUTs carry. Nothing here uses SDL; the engine owns
//! presentation and only uploads [`Framebuffer::rgba`].
//!
//! [`draw_gameplay_scene`] is the full gameplay path. It draws the camera's
//! mask sprites (from a [`MaskLayer`]) with the player's triangles, so the
//! character passes behind foreground pillars:
//!
//! - A mask sprite's key is [`crate::mask::mask_sprite_key`]: the shared
//!   per-(room, camera) bias, the hand-tuned per-entry overrides and the
//!   `pos_data`-derived ordering-table key.
//! - A player triangle's key is its mean view-space Z. The original's
//!   ordering table takes an entity at `z >> 4` and stores a mask at
//!   `fade << 4`, so the two keys are directly comparable without any extra
//!   scaling. The original flushes only *strictly* farther masks, shadows and
//!   effects before a triangle, comparing against its float mean. This engine
//!   sorts on integer keys, so the mean is floored and the triangles go
//!   ahead of every scene sprite: a sprite whose key equals the floor paints
//!   after the triangle, as it does in the original.
//!
//! A [`MaskLayer`] carries the camera's decoded `room/<id>/mask/<camera>.bmp`
//! page and its [`Cut`]; a later engine step only has to load and decode that
//! page, then pass the layer to [`draw_gameplay_scene`]. An [`EffectLayer`]
//! carries the room's composited effect pages and this frame's
//! [`EffectQuad`]s, queued after the shadows and before the masks, so an
//! exact key tie paints the billboard over the model and under the mask.
//! [`Framebuffer::draw_model`] remains the plain
//! player-only path used by the tests and the non-mask case, and
//! [`Framebuffer::draw_ivm_unlit`] is the item viewer's full-bright path over
//! an `.ivm` mesh and its own texture page.

use crate::anim;
use crate::assets::Artwork;
use crate::draw2d::DrawList;
use crate::mask;
use crate::model::{DrawSize, PacketMix, Texture8, Tmd, TmdObject, TmdPrim};
use crate::state::{Cut, Image, Light, RoomId, RoomState};

/// Default framebuffer width in pixels.
pub const WIDTH: u32 = 320;
/// Default framebuffer height in pixels.
pub const HEIGHT: u32 = 240;
/// Fractional bits of the 4.12 fixed-point matrices.
const FIXED_BITS: u32 = 12;
/// Horizontal screen centre in pixels.
const CENTER_X: i32 = 160;
/// Vertical screen centre in pixels.
const CENTER_Y: i32 = 120;
/// Full scale of one colour channel.
const CHANNEL_MAX: f64 = 255.0;

/// How [`Framebuffer::draw_character_shaded`] colours a screen's RE 2
/// character.
#[derive(Debug, Clone, Copy)]
pub enum CharacterShade {
    /// One colour at every corner, `0x80` a channel being the textures' own.
    Flat([u8; 3]),
    /// RE 2's gallery lighting (`MarniSortEmdGallery`): each corner's normal
    /// lit by `light` as play's parts are (`re2_vertex_shade`), but at the
    /// light matrix's own scale, a unit of a light's channel a unit of the
    /// colour, then the whole lit channel times `modulate` / 255 in integers.
    Lit { light: EntityLight, modulate: u8 },
}

/// Which of a model's triangles a draw keeps, and in what order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Slots {
    /// Every triangle, by its own depth: the gallery's models.
    All,
    /// The parts whose origin's view Z falls in these ordering-table slots
    /// (`z >> 4`), as an ordering table walks them: the furthest slot first
    /// and, in a slot, the part queued last first. What a sprite queued at
    /// a slot between them divides into behind and in front of it.
    Parts(std::ops::RangeInclusive<u32>),
}

/// The pixels of a rectangle of the frame, kept to be put back
/// ([`Framebuffer::save_rect`]).
#[derive(Debug, Clone)]
pub struct SavedRect {
    origin: [i32; 2],
    width: usize,
    rows: Vec<Vec<u8>>,
}

/// A 320x240 RGBA8 framebuffer.
#[derive(Debug, Clone)]
pub struct Framebuffer {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Optional `[x, y, w, h]` clip applied to sprite and model draws. The
    /// pause menu's tab screens sit behind the panel's masking rects and
    /// frame, so their sliding art (and the examine viewer's model) is
    /// clipped to the panel's screen area instead of spilling over the
    /// chrome.
    pub clip: Option<[i32; 4]>,
    /// The rows a wider aspect presents ([`crate::video::View`]); the whole
    /// frame at 4:3. Drawing ignores it: the scene stays in 4:3 space, and
    /// screen-space layers draw through [`Framebuffer::with_view`].
    pub view: crate::video::View,
    /// The frame's 2D drawing, while the GPU renderer draws it
    /// ([`Framebuffer::record`]): the 2D primitives append to the list
    /// instead of writing `rgba`.
    pub list: Option<Box<DrawList>>,
    /// One depth buffer the software 3D draws share while it is held
    /// ([`Framebuffer::hold_depth`]), where each otherwise clears its own.
    held_depth: Option<Vec<u32>>,
    /// This buffer's pixels per game pixel in the 3D rasterizers: 1, or 2
    /// in RE2's display pass ([`Framebuffer::with_display`]).
    pub(crate) scale: u32,
}

impl Default for Framebuffer {
    fn default() -> Self {
        Self::new()
    }
}

/// The original's pending-sprite ordering-table depth of the default text
/// brightness: `brightness * 16 + 0x1C2`.
pub const PENDING_SPRITE_DEPTH_BASE: u32 = 0x1C2;

pub(crate) mod marni_scene;
mod tint;
pub use tint::Tint;

impl Tint {
    /// The tint a font CLUT row selects. Row 8 is the shadow row and behaves
    /// as green; anything outside 0..=3 is yellow.
    pub fn from_clut_row(row: i32) -> Self {
        match row {
            0 => Self::White,
            1 | 8 => Self::Green,
            2 => Self::Red,
            3 => Self::Grey,
            _ => Self::Yellow,
        }
    }

    /// The tint's per-channel multiplier.
    pub fn rgb(self) -> [u8; 3] {
        match self {
            Self::White => [255, 255, 255],
            Self::Green => [0, 255, 0],
            Self::Red => [255, 0, 0],
            Self::Grey => [204, 204, 204],
            Self::Yellow => [255, 255, 0],
            Self::Rgb(red, green, blue) => [red, green, blue],
        }
    }
}

/// Where a queued 2D sprite samples its pixels.
#[derive(Debug, Clone, Copy)]
pub enum SpriteSource<'a> {
    /// An indexed texture with one palette row and a tint multiplier.
    Indexed {
        texture: &'a Texture8,
        clut_row: usize,
        tint: Tint,
    },
    /// A direct RGBA image.
    Rgba(&'a Image),
}

/// How a pending sprite mixes with what is already in the framebuffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpriteBlend {
    /// Overwrite the destination.
    Opaque,
    /// [`SpriteBlend::Opaque`], but one drawn at another size than its
    /// texels is as on RE 2's display (`Framebuffer::with_display`): each
    /// pixel is the mean of its four there, and one of those between two
    /// texels has the first (the GPU gives it the second).
    Smooth,
    /// `(source + destination) / 2`, the PSX half blend.
    Half,
    /// The original's variant-2 semi-transparency: a vertex alpha of `127/255`
    /// over the (already colour-modulated) source, with the source and
    /// destination terms each rounded to 8 bits before they add - the
    /// reference's GPU chain, which the FILE reader's backdrop pieces and the
    /// ending's caption plates use.
    HalfVariant,
    /// Mix the destination towards black by `alpha`/255 wherever a texel is
    /// opaque; the text shadow's pass. The source colour is ignored.
    BlackAlpha(u8),
    /// `source + destination`, saturating: the PSX additive blend (ABR 1).
    Add,
    /// The source over the destination at `alpha`/255, wherever a texel is
    /// opaque: RE 2's prologue fades its pictures in so.
    Alpha(u8),
}

/// One pending 2D sprite, submitted to [`Framebuffer::draw_sprites`].
///
/// Both rectangles are `[x, y, width, height]`: `src` in texture pixels and
/// `dst` in framebuffer pixels, so unequal sizes scale with nearest sampling.
/// [`SpriteDraw::indexed`] and [`SpriteDraw::rgba`] derive `depth` from the
/// brightness the way the original's pending-sprite queue does.
#[derive(Debug, Clone, Copy)]
pub struct SpriteDraw<'a> {
    /// Ordering-table depth; higher depths are farther behind and paint first.
    pub depth: u32,
    pub source: SpriteSource<'a>,
    pub src: [i32; 4],
    pub dst: [i32; 4],
    /// Brightness in the original's 0..=30 range; 0 and 2 are both full.
    pub brightness: u8,
    /// How the sprite mixes with the framebuffer.
    pub blend: SpriteBlend,
    /// Mirror the sampled source rectangle horizontally (`[0]`) or vertically
    /// (`[1]`).
    pub mirror: [bool; 2],
}

impl<'a> SpriteDraw<'a> {
    /// A queued indexed sprite.
    pub fn indexed(
        texture: &'a Texture8,
        src: [i32; 4],
        dst: [i32; 4],
        clut_row: usize,
        brightness: u8,
        tint: Tint,
    ) -> Self {
        Self {
            depth: pending_sprite_depth(brightness),
            source: SpriteSource::Indexed {
                texture,
                clut_row,
                tint,
            },
            src,
            dst,
            brightness,
            blend: SpriteBlend::Opaque,
            mirror: [false; 2],
        }
    }

    /// A queued RGBA sprite.
    pub fn rgba(image: &'a Image, src: [i32; 4], dst: [i32; 4], brightness: u8) -> Self {
        Self {
            depth: pending_sprite_depth(brightness),
            source: SpriteSource::Rgba(image),
            src,
            dst,
            brightness,
            blend: SpriteBlend::Opaque,
            mirror: [false; 2],
        }
    }

    /// Override the sprite's blend mode.
    pub fn with_blend(mut self, blend: SpriteBlend) -> Self {
        self.blend = blend;
        self
    }

    /// Override the sprite's U/V mirror flags.
    pub fn with_mirror(mut self, mirror: [bool; 2]) -> Self {
        self.mirror = mirror;
        self
    }
}

/// The original's pending-sprite OT depth for a brightness.
pub fn pending_sprite_depth(brightness: u8) -> u32 {
    u32::from(brightness) * 16 + PENDING_SPRITE_DEPTH_BASE
}

/// The original's brightness scale: 0 and 2 are the same full-brightness
/// render, anything else is `brightness * 255 / 30` clamped to 255.
pub(crate) fn brightness_scale(brightness: u8) -> u8 {
    if brightness == 0 || brightness == 2 {
        255
    } else {
        (u32::from(brightness) * 255 / 30).min(255) as u8
    }
}

impl Framebuffer {
    /// A black 320x240 framebuffer.
    pub fn new() -> Self {
        Self {
            width: WIDTH,
            height: HEIGHT,
            rgba: vec![0; (WIDTH * HEIGHT * 4) as usize],
            clip: None,
            view: crate::video::View::default(),
            list: None,
            held_depth: None,
            scale: 1,
        }
    }

    /// A black `width` x `height` framebuffer.
    pub fn with_size(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            rgba: vec![0; width as usize * height as usize * 4],
            clip: None,
            view: crate::video::View {
                top: 0,
                height,
                pan: 0,
            },
            list: None,
            held_depth: None,
            scale: 1,
        }
    }

    /// Run `draw` on RE2's display: the original draws its 3D scene into a
    /// 640x480 surface over the 320x240 background doubled (`DisplayMode`
    /// in the recordings' `config.ini`), and the recordings halve that
    /// frame (`scripts/re2-regress.py`'s `frame_error`, Pillow's box
    /// reduction). The display is this frame doubled, nearest, with the clip
    /// doubled and [`Framebuffer::scale`] 2, so the rasterizers place their
    /// game-pixel positions on it; afterwards each pixel here is its four
    /// reduced as Pillow reduces them ([`halve_block`]). A frame recording
    /// the GPU's 2D pass, or one already on the display, draws in place.
    /// The display's buffer is kept for the next frame.
    pub(crate) fn with_display<R>(&mut self, draw: impl FnOnce(&mut Framebuffer) -> R) -> R {
        if self.list.is_some() || self.scale != 1 {
            return draw(self);
        }
        thread_local! {
            static DISPLAY: std::cell::RefCell<Option<Framebuffer>> =
                const { std::cell::RefCell::new(None) };
        }
        let width = self.width as usize;
        let mut display = DISPLAY
            .with(|cell| cell.borrow_mut().take())
            .filter(|display| display.width == self.width * 2 && display.height == self.height * 2)
            .unwrap_or_else(|| Framebuffer::with_size(self.width * 2, self.height * 2));
        display.scale = self.scale * 2;
        display.clip = self.clip.map(|rect| rect.map(|side| side * 2));
        let stride = width * 8;
        for (rows, source) in display
            .rgba
            .chunks_exact_mut(stride * 2)
            .zip(self.rgba.chunks_exact(width * 4))
        {
            let (top, bottom) = rows.split_at_mut(stride);
            let pairs = top.as_chunks_mut::<8>().0.iter_mut();
            for (pair, pixel) in pairs.zip(source.as_chunks::<4>().0) {
                pair[..4].copy_from_slice(pixel);
                pair[4..].copy_from_slice(pixel);
            }
            bottom.copy_from_slice(top);
        }
        let result = draw(&mut display);
        for (rows, line) in display
            .rgba
            .chunks_exact(stride * 2)
            .zip(self.rgba.chunks_exact_mut(width * 4))
        {
            let (top, bottom) = rows.split_at(stride);
            let blocks = top.as_chunks::<8>().0.iter().zip(bottom.as_chunks::<8>().0);
            for (pixel, (top, bottom)) in line.as_chunks_mut::<4>().0.iter_mut().zip(blocks) {
                for channel in 0..4 {
                    pixel[channel] = halve_block([
                        [top[channel], top[channel + 4]],
                        [bottom[channel], bottom[channel + 4]],
                    ]);
                }
            }
        }
        DISPLAY.with(|cell| *cell.borrow_mut() = Some(display));
        result
    }

    /// Run `draw` on the visible band as its own frame: a 320 x
    /// `view.height` framebuffer whose row 0 is the band's top, so a
    /// screen-space layer (a menu, the message window) lays itself out in
    /// the space the player sees. The band's pixels are copied in and back,
    /// and a clip rect `draw` leaves is lifted. A full-frame view draws in
    /// place, so 4:3 frames are drawn exactly as before.
    pub fn with_view<R>(&mut self, draw: impl FnOnce(&mut Framebuffer) -> R) -> R {
        let view = self.view;
        if !self.lends_band() {
            return draw(self);
        }
        let stride = self.width as usize * 4;
        let start = view.top as usize * stride;
        let end = start + view.height as usize * stride;
        let mut band = Framebuffer::with_size(self.width, view.height);
        let shift = [0, view.top as i32];
        band.list = self.lend_list(shift);
        if band.list.is_none() {
            band.rgba.copy_from_slice(&self.rgba[start..end]);
        }
        let result = draw(&mut band);
        if band.list.is_none() {
            self.rgba[start..end].copy_from_slice(&band.rgba);
        }
        self.return_list(band.list, shift);
        result
    }

    /// Whether [`Framebuffer::with_view`] lends a band rather than the
    /// whole frame.
    fn lends_band(&self) -> bool {
        !self.view.is_full() && self.width == WIDTH && self.height == HEIGHT
    }

    /// The frame row [`Framebuffer::with_view`]'s framebuffer starts at.
    pub fn band_top(&self) -> u32 {
        if self.lends_band() { self.view.top } else { 0 }
    }

    /// Run `draw` on the 320 x `rows` frame a fixed 4:3 layout draws in:
    /// [`Framebuffer::with_view`]'s band on a 320x240 frame, the centred
    /// 320x240 columns of a wider aspect's canvas. Rust's screen-space
    /// overlays (the message window, the debug menu) draw through this.
    pub fn with_screen<R>(&mut self, draw: impl FnOnce(&mut Framebuffer) -> R) -> R {
        if self.width <= WIDTH {
            return self.with_view(draw);
        }
        let left = (self.width - WIDTH) as usize / 2;
        let stride = self.width as usize * 4;
        let rows = self.height as usize;
        let mut screen = Framebuffer::with_size(WIDTH, self.height);
        let span = WIDTH as usize * 4;
        let shift = [left as i32, 0];
        screen.list = self.lend_list(shift);
        let pixels = screen.list.is_none();
        for row in (0..rows).filter(|_| pixels) {
            let start = row * stride + left * 4;
            screen.rgba[row * span..(row + 1) * span]
                .copy_from_slice(&self.rgba[start..start + span]);
        }
        let result = draw(&mut screen);
        let pixels = screen.list.is_none();
        for row in (0..rows).filter(|_| pixels) {
            let start = row * stride + left * 4;
            self.rgba[start..start + span]
                .copy_from_slice(&screen.rgba[row * span..(row + 1) * span]);
        }
        self.return_list(screen.list, shift);
        result
    }

    /// The draw list, moved to a framebuffer drawn `shift` pixels into this
    /// one.
    fn lend_list(&mut self, shift: [i32; 2]) -> Option<Box<DrawList>> {
        self.list.take().map(|mut list| {
            list.offset = [list.offset[0] + shift[0], list.offset[1] + shift[1]];
            list
        })
    }

    /// Take back the list [`Framebuffer::lend_list`] lent.
    fn return_list(&mut self, list: Option<Box<DrawList>>, shift: [i32; 2]) {
        self.list = list.map(|mut list| {
            list.offset = [list.offset[0] - shift[0], list.offset[1] - shift[1]];
            list
        });
    }

    /// Record this frame's 2D drawing for the GPU renderer instead of
    /// drawing its pixels ([`crate::draw2d`]). A list already recording
    /// keeps what it holds, so a frozen frame can be drawn over again
    /// ([`DrawList::rewind`]).
    pub fn record(&mut self) {
        let size = [self.width, self.height];
        match self.list.as_mut() {
            Some(list) if list.size == size => {}
            Some(list) => {
                list.size = size;
                list.reset();
            }
            None => self.list = Some(Box::new(DrawList::new(size))),
        }
    }

    /// Draw pixels again, as the software backend does.
    pub fn stop_recording(&mut self) {
        self.list = None;
    }

    /// Share one depth buffer among the software 3D draws that follow (the
    /// characters, the shadows and [`Framebuffer::restore_rect_at`]) until
    /// [`Framebuffer::release_depth`]: one frame's depth, as the original's
    /// Z-buffer is, where each draw otherwise clears its own. A recording
    /// frame has no software depth, so it holds none.
    pub fn hold_depth(&mut self) {
        if self.list.is_none() {
            self.held_depth = Some(self.depth_buffer());
        }
    }

    /// Stop sharing the depth [`Framebuffer::hold_depth`] held.
    pub fn release_depth(&mut self) {
        self.held_depth = None;
    }

    /// The held depth buffer, or a cleared one, and whether it was held.
    fn take_depth(&mut self) -> (Vec<u32>, bool) {
        match self.held_depth.take() {
            Some(depth) => (depth, true),
            None => (self.depth_buffer(), false),
        }
    }

    fn put_depth(&mut self, depth: Vec<u32>, held: bool) {
        if held {
            self.held_depth = Some(depth);
        }
    }

    /// The frame's pixels under `rect` (`[x, y, w, h]`, clamped to the
    /// frame), to put back later; `None` on a recording frame, whose pixels
    /// aren't drawn.
    pub fn save_rect(&self, rect: [i32; 4]) -> Option<SavedRect> {
        if self.list.is_some() {
            return None;
        }
        let [x, y, w, h] = rect;
        let (fw, fh) = (self.width as i32, self.height as i32);
        let (left, right) = (x.clamp(0, fw), (x.saturating_add(w)).clamp(0, fw));
        let (top, bottom) = (y.clamp(0, fh), (y.saturating_add(h)).clamp(0, fh));
        let width = (right - left).max(0) as usize * 4;
        let rows = (top..bottom)
            .map(|row| {
                let start = (row * fw + left) as usize * 4;
                self.rgba[start..start + width].to_vec()
            })
            .collect();
        Some(SavedRect {
            origin: [left, top],
            width,
            rows,
        })
    }

    /// Put `saved` back as a sprite at view Z `view_z` is drawn: each pixel
    /// depth tested against the held depth (`GL_LEQUAL`) and, where it
    /// passes, written with its depth, so what was drawn nearer stays over
    /// it and what is drawn after it, further, stays under it. Under RE2's
    /// `H / 2` `marni_half` the depth is Marni's `sz`, as its models' is; on
    /// RE2's 640x480 display each saved pixel covers
    /// its doubled block.
    pub fn restore_rect_at(&mut self, saved: &SavedRect, view_z: f32, marni_half: Option<f32>) {
        let (mut depth, held) = self.take_depth();
        let z = marni_half.map_or(depth_ndc(view_z), |half| marni_sz(half, view_z));
        let z = (z * crate::raster::DEPTH_CLEAR as f32).round_ties_even() as u32;
        let fw = self.width as usize;
        let scale = self.scale as usize;
        for (index, row) in saved.rows.iter().enumerate() {
            for (column, texel) in row.as_chunks::<4>().0.iter().enumerate() {
                for (dy, dx) in (0..scale).flat_map(|dy| (0..scale).map(move |dx| (dy, dx))) {
                    let y = (saved.origin[1] as usize + index) * scale + dy;
                    let x = (saved.origin[0] as usize + column) * scale + dx;
                    let pixel = y * fw + x;
                    let Some(stored) = depth.get_mut(pixel) else {
                        continue;
                    };
                    if z > *stored {
                        continue;
                    }
                    *stored = z;
                    if let Some(slot) = self.rgba.get_mut(pixel * 4..pixel * 4 + 4) {
                        slot.copy_from_slice(texel);
                    }
                }
            }
        }
        debug_assert!(saved.rows.iter().all(|row| row.len() == saved.width));
        self.put_depth(depth, held);
    }

    /// Whether the GPU renderer draws this frame's 2D, so a caller can draw
    /// a pack's HD art in place of the original's.
    pub fn records(&self) -> bool {
        self.list.is_some()
    }

    /// The draw list this frame records into.
    pub fn list(&self) -> Option<&DrawList> {
        self.list.as_deref()
    }

    /// The draw list this frame records into.
    pub fn list_mut(&mut self) -> Option<&mut DrawList> {
        self.list.as_deref_mut()
    }

    /// Show the gameplay scene the GPU recorded: it covers the frame's
    /// centred 4:3 columns, over what was drawn before (a scene recorded
    /// without a background lets that show) and under what is drawn after.
    /// Without a list it does nothing; the software path draws its scene
    /// itself.
    pub fn show_scene(&mut self) {
        let (width, height) = (self.width as i32, self.height as i32);
        let Some(list) = self.list.as_deref_mut() else {
            return;
        };
        let [x, y] = list.offset;
        let left = (list.size[0] as i32 - WIDTH as i32) / 2;
        list.push(crate::draw2d::Item {
            kind: crate::draw2d::Kind::Scene,
            rect: [
                left as f32,
                0.0,
                (left + WIDTH as i32) as f32,
                HEIGHT as f32,
            ],
            uv: [0.0, 0.0, 1.0, 1.0],
            clip: [x, y, x + width, y + height],
            colour: [1.0; 4],
            map: crate::draw2d::Map::default(),
        });
    }

    /// The frame rect `[x0, y0, x1, y1]` of `rect` (`[x0, y0, x1, y1]` in
    /// this framebuffer) cut to the framebuffer and, when `clipped`, to the
    /// clip rect; `None` when nothing is left.
    fn visible(&self, rect: [i32; 4], clipped: bool) -> Option<[i32; 4]> {
        let [mut x0, mut y0, mut x1, mut y1] = rect;
        x0 = x0.max(0);
        y0 = y0.max(0);
        x1 = x1.min(self.width as i32);
        y1 = y1.min(self.height as i32);
        if let Some([clip_x, clip_y, clip_w, clip_h]) = self.clip.filter(|_| clipped) {
            x0 = x0.max(clip_x);
            y0 = y0.max(clip_y);
            x1 = x1.min(clip_x.saturating_add(clip_w));
            y1 = y1.min(clip_y.saturating_add(clip_h));
        }
        (x0 < x1 && y0 < y1).then_some([x0, y0, x1, y1])
    }

    /// Record a solid `colour` over `rect` (`[x0, y0, x1, y1]`, cut to the
    /// framebuffer but not the clip rect, as the rect primitives are);
    /// `true` when a list took it.
    fn record_solid(&mut self, rect: [i32; 4], colour: [f32; 4]) -> bool {
        self.record_solid_with(rect, colour, 0)
    }

    /// [`Self::record_solid`] with the item's [`crate::draw2d::Map::flags`].
    fn record_solid_with(&mut self, rect: [i32; 4], colour: [f32; 4], flags: u32) -> bool {
        let visible = self.visible(rect, false);
        let Some(list) = self.list.as_deref_mut() else {
            return false;
        };
        let Some(rect) = visible else {
            return true;
        };
        let [x, y] = list.offset;
        let rect = [rect[0] + x, rect[1] + y, rect[2] + x, rect[3] + y];
        list.push(crate::draw2d::Item {
            kind: crate::draw2d::Kind::Solid,
            rect: rect.map(|side| side as f32),
            uv: [0.0; 4],
            clip: rect,
            colour,
            map: crate::draw2d::Map {
                flags,
                ..Default::default()
            },
        });
        true
    }

    /// Draw `image` in place of the software art `draw` paints: with a
    /// list, the items `draw` records become `image`'s quad (`dst`,
    /// `[x0, y0, x1, y1]` in this framebuffer, sampling `uv`, times
    /// `colour`) kept to the texels the original art draws, so the HD art
    /// shows exactly where the original did, in the original's place in the
    /// frame. Without a list `draw` simply runs.
    pub fn draw_replaced(
        &mut self,
        image: impl Into<crate::hires::QuadImage>,
        dst: [f32; 4],
        uv: [f32; 4],
        colour: [f32; 3],
        draw: impl FnOnce(&mut Framebuffer),
    ) {
        let Some(list) = self.list.as_deref_mut() else {
            draw(self);
            return;
        };
        let outer = list.replacing.replace(list.items.len());
        draw(self);
        let Some(list) = self.list.as_deref_mut() else {
            return;
        };
        let Some(start) = std::mem::replace(&mut list.replacing, outer) else {
            // `draw` started the frame over: none of the frame is the
            // replaced art, and an enclosing replacement's start is gone too.
            list.replacing = None;
            return;
        };
        let kind = crate::draw2d::Kind::from(image.into());
        let [x, y] = list.offset.map(|side| side as f32);
        let [x0, y0, x1, y1] = [dst[0] + x, dst[1] + y, dst[2] + x, dst[3] + y];
        let [u0, v0, u1, v1] = uv;
        let at = |px: f32, py: f32| {
            [
                u0 + (px - x0) / (x1 - x0) * (u1 - u0),
                v0 + (py - y0) / (y1 - y0) * (v1 - v0),
            ]
        };
        // A punched rect already shows the art on every pixel it covers, so
        // the sprites inside one would draw it again over itself.
        let punches: Vec<[i32; 4]> = list.items[start..]
            .iter()
            .filter(|item| item.map.flags & crate::draw2d::PUNCH != 0)
            .map(|item| item.clip)
            .collect();
        if !punches.is_empty() {
            let mut index = 0;
            list.items.retain(|item| {
                index += 1;
                let [x0, y0, x1, y1] = item.clip;
                index <= start
                    || !matches!(item.kind, crate::draw2d::Kind::Sprite)
                    || !punches.iter().any(|punch| {
                        punch[0] <= x0 && punch[1] <= y0 && x1 <= punch[2] && y1 <= punch[3]
                    })
            });
        }
        for item in list.items.iter_mut().skip(start) {
            let punch = item.map.flags & crate::draw2d::PUNCH != 0;
            if !punch && !matches!(item.kind, crate::draw2d::Kind::Sprite) {
                continue;
            }
            let [rx0, ry0, rx1, ry1] = item.rect;
            let [ua, va] = at(rx0, ry0);
            let [ub, vb] = at(rx1, ry1);
            item.kind = kind.clone();
            item.uv = [ua, va, ub, vb];
            let [r, g, b, a] = item.colour;
            item.colour = if punch {
                [colour[0], colour[1], colour[2], 1.0]
            } else {
                [colour[0] * r, colour[1] * g, colour[2] * b, a]
            };
            if punch {
                item.map.flags &= !crate::draw2d::PUNCH;
            } else {
                item.map.flags |= crate::draw2d::MASKED;
            }
        }
    }

    /// Cover the whole of `dst` (`[x, y, w, h]`, cut to the clip rect) with
    /// the HD art of the draw being replaced, transparent texels included:
    /// for art the PC game drew as one textured quad, whose HD
    /// replacement's own alpha says what shows. Outside
    /// [`Framebuffer::draw_replaced`] it does nothing.
    pub fn punch_rect(&mut self, dst: [i32; 4]) {
        let [x, y, width, height] = dst;
        let rect = [x, y, x.saturating_add(width), y.saturating_add(height)];
        let visible = self.visible(rect, true);
        let Some(list) = self
            .list
            .as_deref_mut()
            .filter(|list| list.replacing.is_some())
        else {
            return;
        };
        let Some(rect) = visible else {
            return;
        };
        let [x, y] = list.offset;
        let rect = [rect[0] + x, rect[1] + y, rect[2] + x, rect[3] + y];
        list.push(crate::draw2d::Item {
            kind: crate::draw2d::Kind::Solid,
            rect: rect.map(|side| side as f32),
            uv: [0.0; 4],
            clip: rect,
            colour: [0.0; 4],
            map: crate::draw2d::Map {
                flags: crate::draw2d::PUNCH,
                ..crate::draw2d::Map::default()
            },
        });
    }

    /// Fill the whole framebuffer black.
    pub fn clear(&mut self) {
        let (width, height) = (self.width, self.height);
        match self.list.as_deref_mut() {
            // The whole frame starts over.
            Some(list) if list.offset == [0, 0] && list.size == [width, height] => {
                let offset = list.offset;
                list.reset();
                list.offset = offset;
            }
            Some(_) => {
                self.record_solid([0, 0, width as i32, height as i32], [0.0, 0.0, 0.0, 1.0]);
            }
            None => self.rgba.fill(0),
        }
    }

    /// Clip subsequent sprite draws to `rect` (`[x, y, w, h]`); `None` clears
    /// the clip.
    pub fn set_clip_rect(&mut self, rect: Option<[i32; 4]>) {
        self.clip = rect;
    }

    /// The clip rect [`Framebuffer::set_clip_rect`] installed.
    pub fn clip_rect(&self) -> Option<[i32; 4]> {
        self.clip
    }

    /// Copy `image` to the top-left corner, clipping to both images' bounds.
    pub fn blit(&mut self, image: &Image) {
        self.blit_rgba(image.width, image.height, &image.rgba);
    }

    /// [`Framebuffer::blit`] of a `width` x `height` RGBA image's rows
    /// (a film frame); rows `rgba` is short of draw nothing.
    pub fn blit_rgba(&mut self, width: u32, height: u32, rgba: &[u8]) {
        let rows = height.min(self.height) as usize;
        let columns = width.min(self.width) as usize;
        if rows == 0 || columns == 0 {
            return;
        }
        if let Some(list) = self.list.as_deref_mut() {
            let [x, y] = list.offset;
            let map = crate::draw2d::Map {
                dst: [x, y, width as i32, height as i32],
                src: [width as i32, height as i32],
                ..crate::draw2d::Map::default()
            };
            let visible = [x, y, x + columns as i32, y + rows as i32];
            list.sprite(map, visible, [1.0; 4], |u, v| {
                let offset = (v as usize * width as usize + u as usize) * 4;
                rgba.get(offset..offset + 4)
                    .map(|texel| [texel[0], texel[1], texel[2], 255])
            });
            return;
        }
        let source_stride = width as usize * 4;
        let target_stride = self.width as usize * 4;
        for row in 0..rows {
            let source_start = row * source_stride;
            let source_end = source_start + columns * 4;
            let Some(source) = rgba.get(source_start..source_end) else {
                break;
            };
            let target_start = row * target_stride;
            if let Some(target) = self.rgba.get_mut(target_start..target_start + source.len()) {
                target.copy_from_slice(source);
            }
        }
    }

    /// Draw a full-screen background through `origin` and a global colour.
    ///
    /// This is the cut's display image: the sampled window is shifted by the
    /// display origin (screen panning and shake) with a clamp sampler, so a
    /// positive X origin moves the image right by sampling one pixel further
    /// left, and the edge row/column repeats. `colour` is the global colour
    /// multiplier (`255` per channel is identity), applied as the reference's
    /// modulated quad rounds it (`modulate`). The destination is always
    /// opaque.
    ///
    /// The image stretches over the logical 320x240 quad centred in the
    /// frame, so a wider aspect's shorter band crops the picture rather than
    /// squashing it; a wider canvas repeats the edge columns.
    pub fn draw_background(&mut self, image: &Image, origin: [i32; 2], colour: [u8; 3]) {
        let whole = [0, 0, self.width as i32, self.height as i32];
        self.draw_background_within(image, origin, colour, whole);
    }

    /// [`Framebuffer::draw_background`] over the frame's `rect` (`[x, y, w,
    /// h]`) alone, through the same placement and sampling: a part of the
    /// picture drawn again, as RE 2's KEYCONFIG redraws its mirror's edge.
    pub fn draw_background_within(
        &mut self,
        image: &Image,
        origin: [i32; 2],
        colour: [u8; 3],
        rect: [i32; 4],
    ) {
        if image.width == 0 || image.height == 0 {
            return;
        }
        let (fw, fh) = (self.width as i32, self.height as i32);
        let [left, top] = [rect[0].clamp(0, fw), rect[1].clamp(0, fh)];
        let [right, bottom] = [
            rect[0].saturating_add(rect[2]).clamp(0, fw),
            rect[1].saturating_add(rect[3]).clamp(0, fh),
        ];
        if left >= right || top >= bottom {
            return;
        }
        let width = self.width as usize;
        let origin = [
            origin[0] + (self.width as i32 - WIDTH as i32) / 2,
            origin[1] + (self.height as i32 - HEIGHT as i32) / 2,
        ];
        // The reference uploads the background as a texture and stretches it
        // over the full logical 320x240 quad (see the display-image pass in
        // `OT_InsertPrimitive`), so a 316x236 screen-border background covers
        // the frame. The origin is the display-image origin in logical pixels,
        // applied before the texture-space sampling, and the fragment centre
        // (`(2x + 1) / 2`) is the reference's GL rasterisation.
        if let Some(list) = self.list.as_deref_mut() {
            let [x, y] = list.offset;
            let map = crate::draw2d::Map {
                dst: [origin[0] + x, origin[1] + y, WIDTH as i32, HEIGHT as i32],
                src: [image.width as i32, image.height as i32],
                atlas: [0, 0],
                flags: crate::draw2d::CENTRED,
            };
            let visible = [left + x, top + y, right + x, bottom + y];
            list.sprite(map, visible, [1.0; 4], |u, v| {
                let offset = (v as usize * image.width as usize + u as usize) * 4;
                let texel = image.rgba.get(offset..offset + 4)?;
                let mix = |channel: usize| modulate(texel[channel], colour[channel]);
                Some([mix(0), mix(1), mix(2), 255])
            });
            return;
        }
        let scale_x = i64::from(image.width);
        let scale_y = i64::from(image.height);
        let frame_w = WIDTH as i64;
        let frame_h = HEIGHT as i64;
        for y in top as u32..bottom as u32 {
            let source_y = (((i64::from(y) - i64::from(origin[1])) * 2 + 1) * scale_y
                / (2 * frame_h))
                .clamp(0, scale_y - 1) as u32;
            for x in left as u32..right as u32 {
                let source_x = (((i64::from(x) - i64::from(origin[0])) * 2 + 1) * scale_x
                    / (2 * frame_w))
                    .clamp(0, scale_x - 1) as u32;
                let source = ((source_y * image.width + source_x) * 4) as usize;
                let Some(texel) = image.rgba.get(source..source + 4) else {
                    continue;
                };
                let offset = (y as usize * width + x as usize) * 4;
                let Some(slot) = self.rgba.get_mut(offset..offset + 4) else {
                    continue;
                };
                for channel in 0..3 {
                    slot[channel] = modulate(texel[channel], colour[channel]);
                }
                slot[3] = 255;
            }
        }
    }

    /// Draw one indexed sprite with nearest sampling, clipped to the
    /// framebuffer.
    ///
    /// `src` and `dst` are `[x, y, width, height]`; the palette row and tint
    /// mix the texel colour and `brightness` scales it. Palette index 0 and
    /// zero-alpha palette entries are transparent. Out-of-range source pixels
    /// leave the framebuffer untouched.
    pub fn draw_indexed_sprite(
        &mut self,
        texture: &Texture8,
        src: [i32; 4],
        dst: [i32; 4],
        clut_row: usize,
        brightness: u8,
        tint: Tint,
    ) {
        self.draw_indexed_sprite_full(
            texture,
            src,
            dst,
            clut_row,
            brightness_scale(brightness),
            tint,
            SpriteBlend::Opaque,
            [false; 2],
        );
    }

    /// Draw one indexed sprite with a direct `0..=255` colour multiplier.
    ///
    /// Unlike [`Framebuffer::draw_indexed_sprite`] the scale is not the font's
    /// `0..=30` brightness: `0` is black and `255` is full, which is what the
    /// screens need for fades.
    pub fn draw_indexed_sprite_scaled(
        &mut self,
        texture: &Texture8,
        src: [i32; 4],
        dst: [i32; 4],
        clut_row: usize,
        scale: u8,
        tint: Tint,
    ) {
        self.draw_indexed_sprite_full(
            texture,
            src,
            dst,
            clut_row,
            scale,
            tint,
            SpriteBlend::Opaque,
            [false; 2],
        );
    }

    /// Draw one indexed sprite the way the FILE reader's backdrop pieces are:
    /// the texel is modulated by `2 * ramp` (the original's `DAT_004af48c`
    /// colour field) and then blended over the destination with the
    /// descriptor's variant-2 half alpha (`127/255`), rounding at both stages
    /// exactly like the reference's GPU chain.
    pub fn draw_indexed_sprite_ramp(
        &mut self,
        texture: &Texture8,
        src: [i32; 4],
        dst: [i32; 4],
        clut_row: usize,
        ramp: u8,
    ) {
        if texture.width == 0 || texture.height == 0 {
            return;
        }
        // `2 * ramp` is deliberately NOT clamped to 255: the reference keeps
        // the modulated colour as a float, so `2 * 0x80` rounds an art value of
        // 148 up to 149 and the drawn pixel lands on 74 - the value the fully
        // ramped backdrop actually shows.
        let colour = u32::from(ramp) * 2;
        self.draw_sprite(src, dst, [false; 2], SpriteBlend::HalfVariant, |u, v| {
            if u < 0 || v < 0 || u >= texture.width as i32 || v >= texture.height as i32 {
                return None;
            }
            let index = *texture
                .indices
                .get(v as usize * texture.width as usize + u as usize)?;
            if index == 0 {
                return None;
            }
            let texel = texture.palette(clut_row, index);
            if texel[3] == 0 {
                return None;
            }
            Some([
                ((u32::from(texel[0]) * colour + 127) / 255) as u8,
                ((u32::from(texel[1]) * colour + 127) / 255) as u8,
                ((u32::from(texel[2]) * colour + 127) / 255) as u8,
                255,
            ])
        });
    }

    /// Draw one indexed sprite with explicit U/V mirror flags and the font's
    /// `0..=30` brightness scale.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_indexed_sprite_mirrored(
        &mut self,
        texture: &Texture8,
        src: [i32; 4],
        dst: [i32; 4],
        clut_row: usize,
        brightness: u8,
        tint: Tint,
        mirror: [bool; 2],
    ) {
        self.draw_indexed_sprite_full(
            texture,
            src,
            dst,
            clut_row,
            brightness_scale(brightness),
            tint,
            SpriteBlend::Opaque,
            mirror,
        );
    }

    /// Draw one indexed sprite through a per-index colour table: texel index
    /// `i` mixes `lut[i]` in by `blend`, or draws nothing when it is `None`.
    /// Unlike the CLUT paths index 0 is not implicitly transparent.
    pub fn draw_indexed_sprite_lut(
        &mut self,
        texture: &Texture8,
        src: [i32; 4],
        dst: [i32; 4],
        lut: &[Option<[u8; 3]>; 256],
        blend: SpriteBlend,
    ) {
        if texture.width == 0 || texture.height == 0 {
            return;
        }
        self.draw_sprite(src, dst, [false; 2], blend, |u, v| {
            if u < 0 || v < 0 || u >= texture.width as i32 || v >= texture.height as i32 {
                return None;
            }
            let index = *texture
                .indices
                .get(v as usize * texture.width as usize + u as usize)?;
            lut[usize::from(index)].map(|[r, g, b]| [r, g, b, 255])
        });
    }

    /// [`Framebuffer::draw_indexed_sprite_scaled`] with a blend mode and U/V
    /// mirror flags.
    #[allow(clippy::too_many_arguments)]
    fn draw_indexed_sprite_full(
        &mut self,
        texture: &Texture8,
        src: [i32; 4],
        dst: [i32; 4],
        clut_row: usize,
        scale: u8,
        tint: Tint,
        blend: SpriteBlend,
        mirror: [bool; 2],
    ) {
        if texture.width == 0 || texture.height == 0 {
            return;
        }
        let scale = u32::from(scale);
        let tint = tint.rgb();
        self.draw_sprite(src, dst, mirror, blend, |u, v| {
            if u < 0 || v < 0 || u >= texture.width as i32 || v >= texture.height as i32 {
                return None;
            }
            let index = *texture
                .indices
                .get(v as usize * texture.width as usize + u as usize)?;
            if index == 0 {
                return None;
            }
            let texel = texture.palette(clut_row, index);
            if texel[3] == 0 {
                return None;
            }
            // The reference's GL modulate rounds the texel x colour product
            // (texel 41 at 128 is 21, not 20); at a full 255 it is exact.
            let mix = |channel: u8, tint: u8| {
                ((u32::from(channel) * u32::from(tint) / 255 * scale + 127) / 255) as u8
            };
            Some([
                mix(texel[0], tint[0]),
                mix(texel[1], tint[1]),
                mix(texel[2], tint[2]),
                255,
            ])
        });
    }

    /// Draw one artwork page: an indexed page samples its palette row, an
    /// RGBA replacement samples its own pixels.
    ///
    /// This is the shared entry point for pack art that a mod may replace with
    /// any image format; `clut_row` is ignored by an RGBA page, and `tint`
    /// multiplies its colour channels exactly like an indexed page's.
    pub fn draw_page_sprite(
        &mut self,
        art: &Artwork,
        src: [i32; 4],
        dst: [i32; 4],
        clut_row: usize,
        brightness: u8,
        tint: Tint,
    ) {
        match art {
            Artwork::Indexed(texture) => {
                self.draw_indexed_sprite(texture, src, dst, clut_row, brightness, tint);
            }
            Artwork::Rgba(image) => self.draw_rgba_sprite_full(
                image,
                src,
                dst,
                brightness_scale(brightness),
                tint,
                SpriteBlend::Opaque,
                [false; 2],
            ),
        }
    }

    /// [`Framebuffer::draw_page_sprite`] with a direct `0..=255` colour
    /// multiplier, the fade path [`Framebuffer::draw_indexed_sprite_scaled`]
    /// serves for indexed pages.
    #[allow(clippy::too_many_arguments)] // one sprite's whole draw state
    pub fn draw_page_sprite_scaled(
        &mut self,
        art: &Artwork,
        src: [i32; 4],
        dst: [i32; 4],
        clut_row: usize,
        scale: u8,
        tint: Tint,
        blend: SpriteBlend,
    ) {
        match art {
            Artwork::Indexed(texture) => self.draw_indexed_sprite_full(
                texture, src, dst, clut_row, scale, tint, blend, [false; 2],
            ),
            Artwork::Rgba(image) => {
                self.draw_rgba_sprite_full(image, src, dst, scale, tint, blend, [false; 2]);
            }
        }
    }

    /// [`Framebuffer::draw_page_sprite`] with explicit U/V mirror flags.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_page_sprite_mirrored(
        &mut self,
        art: &Artwork,
        src: [i32; 4],
        dst: [i32; 4],
        clut_row: usize,
        brightness: u8,
        tint: Tint,
        mirror: [bool; 2],
    ) {
        match art {
            Artwork::Indexed(texture) => {
                self.draw_indexed_sprite_mirrored(
                    texture, src, dst, clut_row, brightness, tint, mirror,
                );
            }
            Artwork::Rgba(image) => self.draw_rgba_sprite_full(
                image,
                src,
                dst,
                brightness_scale(brightness),
                tint,
                SpriteBlend::Opaque,
                mirror,
            ),
        }
    }

    /// [`Framebuffer::draw_page_sprite`] with the FILE reader's `2 * ramp`
    /// modulation and half-alpha blend.
    pub fn draw_page_sprite_ramp(
        &mut self,
        art: &Artwork,
        src: [i32; 4],
        dst: [i32; 4],
        clut_row: usize,
        ramp: u8,
    ) {
        match art {
            Artwork::Indexed(texture) => {
                self.draw_indexed_sprite_ramp(texture, src, dst, clut_row, ramp);
            }
            Artwork::Rgba(image) => {
                if image.width == 0 || image.height == 0 {
                    return;
                }
                let colour = u32::from(ramp) * 2;
                self.draw_sprite(src, dst, [false; 2], SpriteBlend::HalfVariant, |u, v| {
                    if u < 0 || v < 0 || u >= image.width as i32 || v >= image.height as i32 {
                        return None;
                    }
                    let offset = (v as usize * image.width as usize + u as usize) * 4;
                    let texel = image.rgba.get(offset..offset + 4)?;
                    if texel[3] == 0 {
                        return None;
                    }
                    Some([
                        ((u32::from(texel[0]) * colour + 127) / 255) as u8,
                        ((u32::from(texel[1]) * colour + 127) / 255) as u8,
                        ((u32::from(texel[2]) * colour + 127) / 255) as u8,
                        255,
                    ])
                });
            }
        }
    }

    /// [`Framebuffer::draw_indexed_sprite`] with an explicit blend mode.
    ///
    /// The Lua screen API's `blend` option needs the modes the sprite queue
    /// supports without going through a `SpriteDraw`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_indexed_sprite_blended(
        &mut self,
        texture: &Texture8,
        src: [i32; 4],
        dst: [i32; 4],
        clut_row: usize,
        brightness: u8,
        tint: Tint,
        blend: SpriteBlend,
    ) {
        self.draw_indexed_sprite_full(
            texture,
            src,
            dst,
            clut_row,
            brightness_scale(brightness),
            tint,
            blend,
            [false, false],
        );
    }

    /// [`Framebuffer::draw_rgba_sprite`] with an explicit blend mode.
    pub fn draw_rgba_sprite_blended(
        &mut self,
        image: &Image,
        src: [i32; 4],
        dst: [i32; 4],
        brightness: u8,
        blend: SpriteBlend,
    ) {
        self.draw_rgba_sprite_full(
            image,
            src,
            dst,
            brightness_scale(brightness),
            Tint::White,
            blend,
            [false, false],
        );
    }

    /// Draw one RGBA sprite with nearest sampling, clipped to the framebuffer.
    ///
    /// Zero-alpha texels are transparent; `brightness` scales the colour
    /// channels exactly like [`Framebuffer::draw_indexed_sprite`].
    pub fn draw_rgba_sprite(
        &mut self,
        image: &Image,
        src: [i32; 4],
        dst: [i32; 4],
        brightness: u8,
    ) {
        self.draw_rgba_sprite_full(
            image,
            src,
            dst,
            brightness_scale(brightness),
            Tint::White,
            SpriteBlend::Opaque,
            [false; 2],
        );
    }

    /// Draw one RGBA sprite with a direct `0..=255` colour multiplier.
    ///
    /// Like [`Framebuffer::draw_indexed_sprite_scaled`], `0` is black rather
    /// than the font's full-brightness zero.
    pub fn draw_rgba_sprite_scaled(
        &mut self,
        image: &Image,
        src: [i32; 4],
        dst: [i32; 4],
        scale: u8,
    ) {
        self.draw_rgba_sprite_full(
            image,
            src,
            dst,
            scale,
            Tint::White,
            SpriteBlend::Opaque,
            [false; 2],
        );
    }

    /// [`Framebuffer::draw_rgba_sprite_scaled`] with a tint, blend mode and
    /// U/V mirror flags.
    #[allow(clippy::too_many_arguments)] // the indexed path's parameter set
    fn draw_rgba_sprite_full(
        &mut self,
        image: &Image,
        src: [i32; 4],
        dst: [i32; 4],
        scale: u8,
        tint: Tint,
        blend: SpriteBlend,
        mirror: [bool; 2],
    ) {
        if image.width == 0 || image.height == 0 {
            return;
        }
        let scale = u32::from(scale);
        let tint = tint.rgb();
        self.draw_sprite(src, dst, mirror, blend, |u, v| {
            if u < 0 || v < 0 || u >= image.width as i32 || v >= image.height as i32 {
                return None;
            }
            let offset = (v as usize * image.width as usize + u as usize) * 4;
            let texel = image.rgba.get(offset..offset + 4)?;
            if texel[3] == 0 {
                return None;
            }
            // Rounded like the indexed path, so a replacement page fades
            // exactly as the art it replaces.
            let mix = |channel: u8, tint: u8| {
                ((u32::from(channel) * u32::from(tint) / 255 * scale + 127) / 255) as u8
            };
            Some([
                mix(texel[0], tint[0]),
                mix(texel[1], tint[1]),
                mix(texel[2], tint[2]),
                texel[3],
            ])
        });
    }

    /// Copy another 320x240 framebuffer over this one.
    pub fn copy_from(&mut self, other: &Framebuffer) {
        // A wider aspect's canvas and the 320x240 frame trade places as
        // screens open and close.
        if (self.width, self.height) != (other.width, other.height) {
            self.resize(other.width, other.height);
        }
        if self.rgba.len() == other.rgba.len() {
            if other.list.is_none() {
                self.rgba.copy_from_slice(&other.rgba);
            }
            self.view = other.view;
            self.list.clone_from(&other.list);
        }
    }

    /// Turn this frame, drawn over black, into a premultiplied RGBA layer
    /// using `white`, the same drawing over white: every overlay operation
    /// is affine in the pixel underneath, so how much of the backdrop shows
    /// through is `white - black`, and the colour drawn on top is `black`.
    /// The channels share one coverage (the largest), which is exact for
    /// the opaque art and black blends a UI layer is made of. The software
    /// backend's UI layer; the GPU's draws its list into a clear target.
    pub fn take_coverage(&mut self, white: &Framebuffer) {
        let over_white = white.rgba.as_chunks::<4>().0;
        for (pixel, over_white) in self.rgba.as_chunks_mut::<4>().0.iter_mut().zip(over_white) {
            let shows = (0..3)
                .map(|channel| over_white[channel].saturating_sub(pixel[channel]))
                .max()
                .unwrap_or(0);
            pixel[3] = 255 - shows;
        }
    }

    /// Make this a black `width` x `height` frame unless it already has that
    /// size; its view becomes the whole frame either way.
    pub fn resize(&mut self, width: u32, height: u32) {
        if (self.width, self.height) != (width, height) {
            let mut list = self.list.take();
            *self = Self::with_size(width, height);
            if let Some(list) = list.as_mut() {
                list.size = [width, height];
                list.reset();
            }
            self.list = list;
        }
        self.view = crate::video::View::default();
    }

    /// Blend the whole frame towards `color` by `alpha`/255.
    ///
    /// This is the screens' fade overlay: `0` leaves the frame untouched and
    /// `255` paints it the overlay colour. Alpha is preserved.
    pub fn fade_to_color(&mut self, color: crate::transition::FadeColor, alpha: u8) {
        match color {
            crate::transition::FadeColor::Black => return self.fade_to_black_weighted(alpha),
            crate::transition::FadeColor::Tile(tile) => return self.fade_tile(tile, alpha),
            crate::transition::FadeColor::White => {}
        }
        if alpha == 0 {
            return;
        }
        let (width, height) = (self.width as i32, self.height as i32);
        if self.record_solid(
            [0, 0, width, height],
            [1.0, 1.0, 1.0, f32::from(alpha) / 255.0],
        ) {
            return;
        }
        let target: u8 = 255;
        if alpha == 255 {
            for pixel in self.rgba.as_chunks_mut::<4>().0 {
                pixel[..3].fill(target);
            }
            return;
        }
        let keep = u32::from(255 - alpha);
        let add = u32::from(target) * u32::from(alpha);
        for pixel in self.rgba.as_chunks_mut::<4>().0 {
            for channel in &mut pixel[..3] {
                *channel = ((u32::from(*channel) * keep + add) / 255) as u8;
            }
        }
    }

    /// Draw an RE2 script's fade over the whole frame at `level`.
    fn fade_tile(&mut self, tile: crate::transition::FadeTile, level: u8) {
        // `System_trans` adds no tile at level 0.
        if level == 0 {
            return;
        }
        let (keep, [red, green, blue]) = tile.blend(level);
        self.fade_to_black_weighted(255 - keep);
        if [red, green, blue] == [0; 3] {
            return;
        }
        let colour = Image {
            width: 1,
            height: 1,
            rgba: vec![red, green, blue, 0xFF],
        };
        let whole = [0, 0, self.width as i32, self.height as i32];
        self.draw_rgba_sprite_blended(&colour, [0, 0, 1, 1], whole, 0, SpriteBlend::Add);
    }

    /// Blend the whole frame towards black by `alpha`/255 with the reference's
    /// per-texel weight.
    ///
    /// The reference draws the fade through the GPU as an alpha blend, so each
    /// texel is `round(channel * (255 - alpha) / 255)` (verified exact against
    /// the oracle's fade frames). Rounding, not truncating, is what matches;
    /// truncation diverges ~60% of a fading screen by one LSB.
    pub fn fade_to_black_weighted(&mut self, alpha: u8) {
        if alpha == 0 {
            return;
        }
        let (width, height) = (self.width as i32, self.height as i32);
        if self.record_solid(
            [0, 0, width, height],
            [0.0, 0.0, 0.0, f32::from(alpha) / 255.0],
        ) {
            return;
        }
        if alpha == 255 {
            for pixel in self.rgba.as_chunks_mut::<4>().0 {
                pixel[..3].fill(0);
            }
            return;
        }
        let keep = u32::from(255 - alpha);
        for pixel in self.rgba.as_chunks_mut::<4>().0 {
            for channel in &mut pixel[..3] {
                *channel = ((u32::from(*channel) * keep + 127) / 255) as u8;
            }
        }
    }

    /// Blend the whole frame towards black by `alpha`/255.
    ///
    /// This is the screens' black fade overlay: `0` leaves the frame untouched
    /// and `255` paints it black. Alpha is preserved.
    pub fn fade_to_black(&mut self, alpha: u8) {
        self.fade_to_black_weighted(alpha);
    }

    /// Blend a screen's full-frame overlay over the frame.
    pub fn fade_overlay(&mut self, overlay: Option<(crate::transition::FadeColor, u8)>) {
        if let Some((color, alpha)) = overlay {
            self.fade_to_color(color, alpha);
        }
    }

    /// Blend a rectangle towards black by `alpha`/255, clipped to the frame.
    pub fn blend_black_rect(&mut self, dst: [i32; 4], alpha: u8) {
        let [x, y, width, height] = dst;
        if width <= 0 || height <= 0 || alpha == 0 {
            return;
        }
        if alpha == 255 {
            self.fill_rect(dst, [0, 0, 0, 255]);
            return;
        }
        let rect = [x, y, x.saturating_add(width), y.saturating_add(height)];
        if self.record_solid(rect, [0.0, 0.0, 0.0, f32::from(alpha) / 255.0]) {
            return;
        }
        let start_x = x.max(0) as u32;
        let start_y = y.max(0) as u32;
        let end_x = x.saturating_add(width).min(self.width as i32).max(0) as u32;
        let end_y = y.saturating_add(height).min(self.height as i32).max(0) as u32;
        let keep = u32::from(255 - alpha);
        for row in start_y..end_y {
            for column in start_x..end_x {
                let offset = (row as usize * self.width as usize + column as usize) * 4;
                if let Some(pixel) = self.rgba.get_mut(offset..offset + 4) {
                    for channel in &mut pixel[..3] {
                        *channel = (u32::from(*channel) * keep / 255) as u8;
                    }
                }
            }
        }
    }

    /// [`Self::blend_black_rect`] with the executable's `draw_rect` rounding.
    ///
    /// The original stores the variant-3 ("fade to black") primitive's
    /// destination weight as `(0x100 - brightness)` and its sprite blend
    /// rounds at the store, the same `(... * keep + 127) / 255` the full-frame
    /// fade uses (`draw_rect`, Rendering.cpp 0x00470350); the letterbox bars
    /// therefore have to round like [`Self::fade_to_black_weighted`], not
    /// truncate. The truncating form shifted every affected bar pixel down by
    /// up to one unit, which the oracle's frame diff showed as a whole
    /// top/bottom band of one-unit differences.
    pub fn blend_black_rect_weighted(&mut self, dst: [i32; 4], alpha: u8) {
        let [x, y, width, height] = dst;
        if width <= 0 || height <= 0 || alpha == 0 {
            return;
        }
        if alpha == 255 {
            self.fill_rect(dst, [0, 0, 0, 255]);
            return;
        }
        let rect = [x, y, x.saturating_add(width), y.saturating_add(height)];
        if self.record_solid(rect, [0.0, 0.0, 0.0, f32::from(alpha) / 255.0]) {
            return;
        }
        let start_x = x.max(0) as u32;
        let start_y = y.max(0) as u32;
        let end_x = x.saturating_add(width).min(self.width as i32).max(0) as u32;
        let end_y = y.saturating_add(height).min(self.height as i32).max(0) as u32;
        let keep = u32::from(255 - alpha);
        for row in start_y..end_y {
            for column in start_x..end_x {
                let offset = (row as usize * self.width as usize + column as usize) * 4;
                if let Some(pixel) = self.rgba.get_mut(offset..offset + 4) {
                    for channel in &mut pixel[..3] {
                        *channel = ((u32::from(*channel) * keep + 127) / 255) as u8;
                    }
                }
            }
        }
    }

    /// Fill a rectangle with `color`, clipped to the framebuffer.
    pub fn fill_rect(&mut self, dst: [i32; 4], color: [u8; 4]) {
        let [x, y, width, height] = dst;
        let rect = [x, y, x.saturating_add(width), y.saturating_add(height)];
        let [r, g, b, _] = color.map(|channel| f32::from(channel) / 255.0);
        if self.record_solid(rect, [r, g, b, 1.0]) {
            return;
        }
        let start_x = x.max(0) as u32;
        let start_y = y.max(0) as u32;
        let end_x = x.saturating_add(width).min(self.width as i32).max(0) as u32;
        let end_y = y.saturating_add(height).min(self.height as i32).max(0) as u32;
        for row in start_y..end_y {
            for column in start_x..end_x {
                let offset = (row as usize * self.width as usize + column as usize) * 4;
                if let Some(pixel) = self.rgba.get_mut(offset..offset + 4) {
                    pixel.copy_from_slice(&color);
                }
            }
        }
    }

    /// A PlayStation tile of grey `level` over `dst` in semi-transparency
    /// `mode`, as RE 2's fades and flashes draw (`System_trans`): 0 averages
    /// it with the frame, 1 adds it, 2 takes it away and 3 adds a quarter of
    /// it, each channel clamped. The PC's renderer takes mode 2 away as a
    /// product, the frame times `1 - level / 255` (rounded), and the
    /// recordings show it so.
    pub fn psx_tile(&mut self, dst: [i32; 4], mode: u8, level: u8) {
        let [x, y, width, height] = dst;
        if self.list.is_some() {
            let grey = |level: u8, alpha: f32| {
                let level = f32::from(level) / 255.0;
                [level, level, level, alpha]
            };
            let (colour, flags) = match mode & 3 {
                0 => (grey(level, 0.5), 0),
                1 => (grey(level, 1.0), crate::draw2d::ADDITIVE),
                2 => (grey(0, f32::from(level) / 255.0), 0),
                _ => (grey(level / 4, 1.0), crate::draw2d::ADDITIVE),
            };
            self.record_solid_with(
                [x, y, x.saturating_add(width), y.saturating_add(height)],
                colour,
                flags,
            );
            return;
        }
        let start_x = x.max(0) as usize;
        let start_y = y.max(0) as usize;
        let end_x = x.saturating_add(width).min(self.width as i32).max(0) as usize;
        let end_y = y.saturating_add(height).min(self.height as i32).max(0) as usize;
        let level = u32::from(level);
        for row in start_y..end_y {
            for column in start_x..end_x {
                let offset = (row * self.width as usize + column) * 4;
                let Some(pixel) = self.rgba.get_mut(offset..offset + 3) else {
                    continue;
                };
                for channel in pixel {
                    let value = u32::from(*channel);
                    *channel = match mode & 3 {
                        0 => (value + level) / 2,
                        1 => (value + level).min(255),
                        2 => (value * (255 - level) + 127) / 255,
                        _ => (value + level / 4).min(255),
                    } as u8;
                }
            }
        }
    }

    /// Rasterize a one-pixel line from `(x0, y0)` to `(x1, y1)`, clipped to
    /// the framebuffer (like [`Self::fill_rect`], it ignores the sprite clip).
    ///
    /// The original's line primitive is a quad half a pixel either side of the
    /// segment, submitted as two triangles and filled with the GPU's top-left
    /// rule, so only pixels whose centres that quad keeps are painted. That
    /// differs from a Bresenham walk at the ends and on ties: a horizontal run
    /// from `(10, 10)` to `(13, 10)` paints `x = 10..=12` on row 10, and a
    /// vertical run at `x = 20` paints column 19.
    pub fn draw_line(&mut self, from: [i32; 2], to: [i32; 2], color: [u8; 3]) {
        let [x0, y0] = from;
        let [x1, y1] = to;
        if self.width == 0 || self.height == 0 {
            return;
        }
        // i128 keeps an off-screen segment's products exact, and the scan box
        // is clipped to the framebuffer so only visible work is done.
        let dx = i128::from(x1) - i128::from(x0);
        let dy = i128::from(y1) - i128::from(y0);
        let len2 = dx * dx + dy * dy;
        if len2 == 0 {
            return;
        }
        // The quad's two long edges and its two end caps, in the winding the
        // reference submits. A pixel centre exactly on an edge is kept only
        // when the fill rule keeps that edge: in window coordinates (y up) an
        // edge is inclusive when it runs up, or runs left when horizontal.
        let minus_edge = dy < 0 || (dy == 0 && dx < 0);
        let plus_edge = dy > 0 || (dy == 0 && dx > 0);
        let start_cap = dx > 0 || (dx == 0 && dy < 0);
        let end_cap = dy < 0 || (dy == 0 && dx > 0);
        // Work in doubled coordinates so pixel centres (`2*x + 1`) and the
        // segment's endpoints (`2*x0`) are all integers: a centre is inside the
        // quad when its distance to the segment is at most half a pixel
        // (`cross^2 <= len2`) and it projects within the end caps.
        let (ax, ay) = (2 * i128::from(x0), 2 * i128::from(y0));
        let left = (i128::from(x0.min(x1)) - 1).clamp(0, i128::from(self.width) - 1) as i32;
        let right = (i128::from(x0.max(x1)) + 1).clamp(0, i128::from(self.width) - 1) as i32;
        let top = (i128::from(y0.min(y1)) - 1).clamp(0, i128::from(self.height) - 1) as i32;
        let bottom = (i128::from(y0.max(y1)) + 1).clamp(0, i128::from(self.height) - 1) as i32;
        // The GPU pass takes the pixels as a sprite of the box: the line's
        // own raster rule, which a scaled target could not reproduce.
        let mut plotted = self
            .list
            .is_some()
            .then(|| vec![false; ((right - left + 1) * (bottom - top + 1)) as usize]);
        for y in top..=bottom {
            for x in left..=right {
                let ex = 2 * i128::from(x) + 1 - ax;
                let ey = 2 * i128::from(y) + 1 - ay;
                let along = dx * ex + dy * ey;
                if along < 0 || along > 2 * len2 {
                    continue;
                }
                if (along == 0 && !start_cap) || (along == 2 * len2 && !end_cap) {
                    continue;
                }
                let cross = dx * ey - dy * ex;
                let Some(cross2) = cross.checked_mul(cross) else {
                    continue;
                };
                if cross2 > len2 {
                    continue;
                }
                if cross2 == len2 && !(if cross > 0 { plus_edge } else { minus_edge }) {
                    continue;
                }
                match plotted.as_mut() {
                    Some(plotted) => {
                        plotted[((y - top) * (right - left + 1) + x - left) as usize] = true;
                    }
                    None => self.plot_line_pixel(x, y, color),
                }
            }
        }
        if let (Some(plotted), Some(list)) = (plotted, self.list.as_deref_mut()) {
            let [x, y] = list.offset;
            let (width, height) = (right - left + 1, bottom - top + 1);
            let map = crate::draw2d::Map {
                dst: [left + x, top + y, width, height],
                src: [width, height],
                ..crate::draw2d::Map::default()
            };
            let visible = [left + x, top + y, right + 1 + x, bottom + 1 + y];
            list.sprite(map, visible, [1.0; 4], |u, v| {
                plotted[(v * width + u) as usize].then_some([color[0], color[1], color[2], 255])
            });
        }
    }

    /// Plot one line pixel, clipped to the framebuffer.
    fn plot_line_pixel(&mut self, x: i32, y: i32, color: [u8; 3]) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let offset = (y as usize * self.width as usize + x as usize) * 4;
        if let Some(pixel) = self.rgba.get_mut(offset..offset + 4) {
            pixel.copy_from_slice(&[color[0], color[1], color[2], 255]);
        }
    }

    /// Alpha-blend a solid rectangle over the framebuffer.
    ///
    /// `alpha` is the source weight: 0 leaves the destination untouched and
    /// 255 paints the colour exactly. Out-of-bounds parts are clipped.
    pub fn blend_rect(&mut self, dst: [i32; 4], color: [u8; 3], alpha: u8) {
        let [x, y, width, height] = dst;
        if width <= 0 || height <= 0 || alpha == 0 {
            return;
        }
        if alpha == 255 {
            self.fill_rect(dst, [color[0], color[1], color[2], 255]);
            return;
        }
        let rect = [x, y, x.saturating_add(width), y.saturating_add(height)];
        let [r, g, b] = color.map(|channel| f32::from(channel) / 255.0);
        if self.record_solid(rect, [r, g, b, f32::from(alpha) / 255.0]) {
            return;
        }
        let start_x = x.max(0) as u32;
        let start_y = y.max(0) as u32;
        let end_x = x.saturating_add(width).min(self.width as i32).max(0) as u32;
        let end_y = y.saturating_add(height).min(self.height as i32).max(0) as u32;
        let source = u32::from(alpha);
        let keep = u32::from(255 - alpha);
        for row in start_y..end_y {
            for column in start_x..end_x {
                let offset = (row as usize * self.width as usize + column as usize) * 4;
                if let Some(pixel) = self.rgba.get_mut(offset..offset + 4) {
                    for (channel, &value) in pixel[..3].iter_mut().zip(&color) {
                        // The reference blends through the GL pipeline in
                        // normalized floats, so the result rounds to nearest
                        // rather than truncating.
                        *channel = ((u32::from(value) * source + u32::from(*channel) * keep + 127)
                            / 255) as u8;
                    }
                }
            }
        }
    }

    /// Draw a pending list far-to-near.
    ///
    /// The sort is stable on descending [`SpriteDraw::depth`] (higher depths
    /// are farther behind and paint first), so equal-depth sprites keep their
    /// submission order, exactly like the original's pending-sprite queue.
    /// Each sprite's blend mode and mirror flags are honoured.
    pub fn draw_sprites(&mut self, sprites: &mut [SpriteDraw<'_>]) {
        sprites.sort_by_key(|sprite| std::cmp::Reverse(sprite.depth));
        for sprite in sprites.iter() {
            match sprite.source {
                SpriteSource::Indexed {
                    texture,
                    clut_row,
                    tint,
                } => self.draw_indexed_sprite_full(
                    texture,
                    sprite.src,
                    sprite.dst,
                    clut_row,
                    brightness_scale(sprite.brightness),
                    tint,
                    sprite.blend,
                    sprite.mirror,
                ),
                SpriteSource::Rgba(image) => self.draw_rgba_sprite_full(
                    image,
                    sprite.src,
                    sprite.dst,
                    brightness_scale(sprite.brightness),
                    Tint::White,
                    sprite.blend,
                    sprite.mirror,
                ),
            }
        }
    }

    /// Visit the framebuffer-visible pixels of a sprite: clip `dst` and map
    /// each destination pixel back to `src` with nearest sampling.
    ///
    /// `mirror` flips the sampled source rectangle around its own origin, and
    /// `blend` mixes the sampled pixel with the framebuffer before it is
    /// written.
    /// Queue a sprite on the GPU list: `visible` is the clipped framebuffer
    /// box, `flags` the extra [`crate::draw2d::Map::flags`], and the list
    /// multiplies each sampled texel by `colour` (alpha included) before it
    /// blends.
    #[allow(clippy::too_many_arguments)]
    fn list_sprite(
        &mut self,
        src: [i32; 4],
        dst: [i32; 4],
        mirror: [bool; 2],
        visible: [i32; 4],
        flags: u32,
        colour: [f32; 4],
        mut sample: impl FnMut(i32, i32) -> Option<[u8; 4]>,
    ) {
        let Some(list) = self.list.as_deref_mut() else {
            return;
        };
        let [x, y] = list.offset;
        let [start_x, start_y, end_x, end_y] = visible;
        let map = crate::draw2d::Map {
            dst: [dst[0] + x, dst[1] + y, dst[2], dst[3]],
            src: [src[2], src[3]],
            atlas: [0, 0],
            flags: (u32::from(mirror[0]) * crate::draw2d::MIRROR_X)
                | (u32::from(mirror[1]) * crate::draw2d::MIRROR_Y)
                | flags,
        };
        let visible = [start_x + x, start_y + y, end_x + x, end_y + y];
        list.sprite(map, visible, colour, |u, v| sample(src[0] + u, src[1] + v));
    }

    fn draw_sprite(
        &mut self,
        src: [i32; 4],
        dst: [i32; 4],
        mirror: [bool; 2],
        blend: SpriteBlend,
        mut sample: impl FnMut(i32, i32) -> Option<[u8; 4]>,
    ) {
        let [src_x, src_y, src_w, src_h] = src;
        let [dst_x, dst_y, dst_w, dst_h] = dst;
        if src_w <= 0 || src_h <= 0 || dst_w <= 0 || dst_h <= 0 {
            return;
        }
        let mut start_x = dst_x.max(0);
        let mut start_y = dst_y.max(0);
        let mut end_x = dst_x.saturating_add(dst_w).min(self.width as i32);
        let mut end_y = dst_y.saturating_add(dst_h).min(self.height as i32);
        if let Some([clip_x, clip_y, clip_w, clip_h]) = self.clip {
            start_x = start_x.max(clip_x);
            start_y = start_y.max(clip_y);
            end_x = end_x.min(clip_x.saturating_add(clip_w));
            end_y = end_y.min(clip_y.saturating_add(clip_h));
        }
        if start_x >= end_x || start_y >= end_y {
            return;
        }
        if self.list.is_some() {
            let colour = match blend {
                SpriteBlend::Opaque | SpriteBlend::Smooth => [1.0; 4],
                SpriteBlend::Half => [1.0, 1.0, 1.0, 0.5],
                SpriteBlend::HalfVariant => [1.0, 1.0, 1.0, 127.0 / 255.0],
                SpriteBlend::BlackAlpha(alpha) => [0.0, 0.0, 0.0, f32::from(alpha) / 255.0],
                SpriteBlend::Add => [1.0; 4],
                SpriteBlend::Alpha(alpha) => [1.0, 1.0, 1.0, f32::from(alpha) / 255.0],
            };
            let visible = [start_x, start_y, end_x, end_y];
            let flags = match blend {
                SpriteBlend::Add => crate::draw2d::ADDITIVE,
                SpriteBlend::Alpha(_) | SpriteBlend::Smooth if (src_w, src_h) != (dst_w, dst_h) => {
                    crate::draw2d::CENTRED | crate::draw2d::DOUBLED
                }
                _ => 0,
            };
            self.list_sprite(src, dst, mirror, visible, flags, colour, sample);
            return;
        }
        let width = self.width as usize;
        let smoothed = match blend {
            SpriteBlend::Alpha(alpha) => Some(alpha),
            SpriteBlend::Smooth if self.scale == 1 => Some(255),
            _ => None,
        };
        if let Some(alpha) = smoothed
            && (src_w != dst_w || src_h != dst_h)
        {
            // A scaled sprite as the original's 640 x 480 frame has it,
            // brought down to this one: each pixel is the mean of its four
            // device pixels, each sampled at its centre.
            let (over, keep) = (u32::from(alpha), u32::from(255 - alpha));
            let between = i128::from(blend == SpriteBlend::Smooth);
            let texel = |at: i32, origin: i32, dst_n: i32, src_n: i32, half: i128| {
                let centre = (i128::from(at) - i128::from(origin)) * 4 + 1 + 2 * half;
                ((centre * i128::from(src_n) - between) / (4 * i128::from(dst_n))) as i32
            };
            for y in start_y..end_y {
                for x in start_x..end_x {
                    let offset = (y as usize * width + x as usize) * 4;
                    let Some(slot) = self.rgba.get_mut(offset..offset + 4) else {
                        continue;
                    };
                    let under = [slot[0], slot[1], slot[2]];
                    let mut sum = [0u32; 3];
                    for (half_x, half_y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let (offset_x, offset_y) = (
                            texel(x, dst_x, dst_w, src_w, half_x),
                            texel(y, dst_y, dst_h, src_h, half_y),
                        );
                        let tex_x = src_x.checked_add(if mirror[0] {
                            src_w - 1 - offset_x
                        } else {
                            offset_x
                        });
                        let tex_y = src_y.checked_add(if mirror[1] {
                            src_h - 1 - offset_y
                        } else {
                            offset_y
                        });
                        let pixel = tex_x.zip(tex_y).and_then(|(x, y)| sample(x, y));
                        for (channel, total) in sum.iter_mut().enumerate() {
                            let below = u32::from(under[channel]);
                            *total += match pixel {
                                Some(pixel) => {
                                    (u32::from(pixel[channel]) * over + below * keep + 127) / 255
                                }
                                None => below,
                            };
                        }
                    }
                    for (channel, total) in sum.into_iter().enumerate() {
                        slot[channel] = ((total + 2) / 4).min(255) as u8;
                    }
                    slot[3] = 255;
                }
            }
            return;
        }
        // On RE 2's display a pixel shows the texel its centre is on
        // (`FUN_0040E6E0` takes half a pixel off the corners), the one before
        // where it is between two.
        let on_display = self.scale != 1;
        let offset = |at: i32, dst: i32, src_n: i32, dst_n: i32| {
            let (at, src_n) = (i64::from(at) - i64::from(dst), i64::from(src_n));
            let dst_n = i64::from(dst_n);
            i32::try_from(if on_display {
                ((2 * at + 1) * src_n - 1) / (2 * dst_n)
            } else {
                at * src_n / dst_n
            })
        };
        for y in start_y..end_y {
            let Ok(offset_y) = offset(y, dst_y, src_h, dst_h) else {
                continue;
            };
            let tex_y = if mirror[1] {
                src_y + src_h - 1 - offset_y
            } else {
                src_y + offset_y
            };
            for x in start_x..end_x {
                let Ok(offset_x) = offset(x, dst_x, src_w, dst_w) else {
                    continue;
                };
                let tex_x = if mirror[0] {
                    src_x + src_w - 1 - offset_x
                } else {
                    src_x + offset_x
                };
                let Some(mut pixel) = sample(tex_x, tex_y) else {
                    continue;
                };
                let offset = (y as usize * width + x as usize) * 4;
                let Some(slot) = self.rgba.get_mut(offset..offset + 4) else {
                    continue;
                };
                match blend {
                    SpriteBlend::Opaque | SpriteBlend::Smooth => {}
                    SpriteBlend::Half => {
                        for (channel, &destination) in pixel[..3].iter_mut().zip(slot.iter()) {
                            *channel = ((u16::from(*channel) + u16::from(destination)) / 2) as u8;
                        }
                    }
                    SpriteBlend::HalfVariant => {
                        for (channel, &destination) in pixel[..3].iter_mut().zip(slot.iter()) {
                            *channel = ((u32::from(*channel) * 127 + 127) / 255
                                + (u32::from(destination) * 128 + 127) / 255)
                                as u8;
                        }
                    }
                    SpriteBlend::BlackAlpha(alpha) => {
                        let keep = u32::from(255 - alpha);
                        for (channel, &destination) in pixel[..3].iter_mut().zip(slot.iter()) {
                            *channel = (u32::from(destination) * keep / 255) as u8;
                        }
                    }
                    SpriteBlend::Add => {
                        for (channel, &destination) in pixel[..3].iter_mut().zip(slot.iter()) {
                            *channel = channel.saturating_add(destination);
                        }
                    }
                    SpriteBlend::Alpha(alpha) => {
                        let (over, keep) = (u32::from(alpha), u32::from(255 - alpha));
                        for (channel, &destination) in pixel[..3].iter_mut().zip(slot.iter()) {
                            *channel =
                                ((u32::from(*channel) * over + u32::from(destination) * keep + 127)
                                    / 255) as u8;
                        }
                    }
                }
                slot.copy_from_slice(&pixel);
            }
        }
    }

    /// Draw a TMD mesh with the given joint matrices and view.
    ///
    /// Objects beyond `joints` are skipped. Triangles whose vertices cross the
    /// near plane (RE2's are clipped at it instead, `clip_triangle_near`) or
    /// that face away from the camera are dropped, the rest are painted
    /// back-to-front by mean view-space Z.
    pub fn draw_model(
        &mut self,
        mesh: &Tmd,
        texture: &Texture8,
        joints: &[anim::Mat4x3],
        camera: &Camera,
        lighting: &Lighting,
    ) {
        let mut triangles: Vec<Triangle> = Vec::new();
        let light = lighting.latched(root_position(joints));
        for (object, joint) in mesh.objects.iter().zip(joints) {
            collect_triangles(
                object,
                joint,
                camera,
                Some(lighting),
                Some(light),
                true,
                0,
                [255; 3],
                None,
                None,
                false,
                &mut triangles,
            );
        }
        self.rasterize_triangles(texture, triangles);
    }

    /// [`Framebuffer::draw_model`] with a joint visibility mask: an object
    /// whose joint's bit is set is skipped entirely. The DIED screen hides
    /// the player's head joint through this path.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_model_hidden(
        &mut self,
        mesh: &Tmd,
        texture: &Texture8,
        joints: &[anim::Mat4x3],
        camera: &Camera,
        lighting: &Lighting,
        hidden: u32,
        joint_colours: &[[u8; 3]; 32],
    ) {
        let mut triangles: Vec<Triangle> = Vec::new();
        let light = lighting.latched(root_position(joints));
        for (index, (object, joint)) in mesh.objects.iter().zip(joints).enumerate() {
            if hidden & (1 << index) != 0 {
                continue;
            }
            collect_triangles(
                object,
                joint,
                camera,
                Some(lighting),
                Some(light),
                true,
                0,
                [255; 3],
                joint_colours.get(index).copied(),
                None,
                false,
                &mut triangles,
            );
        }
        self.rasterize_triangles(texture, triangles);
    }

    /// Draw a TMD mesh full-bright, with backface culling.
    ///
    /// This is the door animation's path: panels are drawn over black with the
    /// door texture's single 256-colour CLUT row and direct (unpaged) UVs.
    /// Every packet backface-culls like the original's TMD pass; triangles are
    /// painter-sorted back-to-front exactly like
    /// [`Framebuffer::draw_model`].
    pub fn draw_model_unlit(
        &mut self,
        mesh: &Tmd,
        texture: &Texture8,
        joints: &[anim::Mat4x3],
        camera: &Camera,
    ) {
        self.draw_objects_unlit(mesh.objects.iter().zip(joints), texture, camera, false);
    }

    /// Draw one or more objects full-bright with one matrix per object.
    ///
    /// Every object's triangles are collected first and painter-sorted
    /// together, so overlapping door panels interleave by depth the way the
    /// original's depth-keyed TMD queue does. `nearest` samples the texels
    /// nearest under RE2's camera too, as a flat door's sprites are.
    pub fn draw_objects_unlit<'a>(
        &mut self,
        objects: impl IntoIterator<Item = (&'a TmdObject, &'a anim::Mat4x3)>,
        texture: &Texture8,
        camera: &Camera,
        nearest: bool,
    ) {
        let mut triangles: Vec<Triangle> = Vec::new();
        for (object, joint) in objects {
            collect_triangles(
                object,
                joint,
                camera,
                None,
                None,
                true,
                0,
                [255; 3],
                None,
                None,
                false,
                &mut triangles,
            );
        }
        if nearest {
            for triangle in &mut triangles {
                triangle.filtered = false;
            }
        }
        self.rasterize_triangles(texture, triangles);
    }

    /// Draw a screen's RE 2 character in its textures' own colours: the
    /// gallery's models, whose polygons take the colour `0x808080` where
    /// play's take the room's lights. Each polygon samples its own page and
    /// palette row, as in play. While the GPU renderer draws the frame the
    /// model is queued for it, as [`Framebuffer::draw_ivm_captured`] queues
    /// an item's.
    ///
    /// `offset` moves the drawn model by that many pixels. It isn't the
    /// camera's [`Camera::screen`], which is a shake and tilts the view with
    /// it.
    pub fn draw_character_unlit(
        &mut self,
        model: &std::sync::Arc<crate::model::Emd>,
        joints: &[anim::Mat4x3],
        camera: &Camera,
        offset: [i32; 2],
    ) {
        self.draw_character_coloured(model, joints, camera, offset, [0x80; 3], true);
    }

    /// [`Framebuffer::draw_character_unlit`] in `colour` (`0x80` a channel
    /// is the textures' own), back faces dropped with `cull`.
    pub fn draw_character_coloured(
        &mut self,
        model: &std::sync::Arc<crate::model::Emd>,
        joints: &[anim::Mat4x3],
        camera: &Camera,
        offset: [i32; 2],
        colour: [u8; 3],
        cull: bool,
    ) {
        self.draw_character_shaded(
            model,
            joints,
            camera,
            offset,
            &CharacterShade::Flat(colour),
            cull,
            Slots::All,
        );
    }

    /// [`Framebuffer::draw_character_coloured`] shaded by `shade`, keeping
    /// the triangles in `slots` of the ordering table.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_character_shaded(
        &mut self,
        model: &std::sync::Arc<crate::model::Emd>,
        joints: &[anim::Mat4x3],
        camera: &Camera,
        offset: [i32; 2],
        shade: &CharacterShade,
        cull: bool,
        slots: Slots,
    ) {
        self.draw_character_shaped(
            model,
            &model.mesh,
            joints,
            camera,
            offset,
            shade,
            cull,
            slots,
        );
    }

    /// [`Framebuffer::draw_character_shaded`] with `mesh`, the model's own
    /// with some of its vertices moved, in its place.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_character_shaped(
        &mut self,
        model: &std::sync::Arc<crate::model::Emd>,
        mesh: &Tmd,
        joints: &[anim::Mat4x3],
        camera: &Camera,
        offset: [i32; 2],
        shade: &CharacterShade,
        cull: bool,
        slots: Slots,
    ) {
        // Play's path, under lights of RE 2's kind that a flat colour
        // replaces.
        let dark = Light {
            pos: [0; 3],
            color: [0; 3],
            kind: 0,
            radius: 0,
            re2_gain: Some(0),
        };
        let lighting = Lighting {
            ambient: [0; 3],
            lights: [dark; 3],
        };
        let (light, colour, page) = match shade {
            CharacterShade::Flat(colour) => (lighting.latched([0; 3]), Some(*colour), None),
            CharacterShade::Lit { light, modulate } => (*light, None, Some(*modulate)),
        };
        let mut parts: Vec<(u32, usize, Vec<Triangle>)> = Vec::new();
        for (index, (object, joint)) in mesh.objects.iter().zip(joints).enumerate() {
            let slot = (view_z(camera, joint).max(0) >> 4) as u32;
            if let Slots::Parts(range) = &slots
                && !range.contains(&slot)
            {
                continue;
            }
            let mut triangles = Vec::new();
            collect_triangles_with(
                object,
                joint,
                camera,
                Some(&lighting),
                Some(light),
                cull,
                0,
                [255; 3],
                colour,
                None,
                false,
                page,
                &mut triangles,
            );
            MarniPart::mark(model.marni, index, object, &mut triangles, 0);
            triangles.sort_by(|a, b| b.depth.total_cmp(&a.depth));
            parts.push((slot, index, triangles));
        }
        let mut triangles: Vec<Triangle> = match slots {
            Slots::All => {
                let mut all: Vec<Triangle> = parts.into_iter().flat_map(|part| part.2).collect();
                all.sort_by(|a, b| b.depth.total_cmp(&a.depth));
                all
            }
            Slots::Parts(_) => {
                parts.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
                parts.into_iter().flat_map(|part| part.2).collect()
            }
        };
        for corner in triangles
            .iter_mut()
            .flat_map(|triangle| &mut triangle.raster)
        {
            corner.position[0] += offset[0] as f32;
            corner.position[1] += offset[1] as f32;
        }
        if self.list.is_none() {
            self.rasterize_in_order(&model.texture, &triangles);
            return;
        }
        self.queue_model(
            crate::hires::ModelSource::Character(model.clone()),
            &triangles,
            None,
        );
    }

    /// Draw an item-view (`.ivm`) model full-bright: the item viewer's path.
    ///
    /// The item mesh keeps its own texture page (one 256-colour CLUT row, so
    /// every polygon samples row 0 with direct UVs) and every packet
    /// backface-culls like the door and room TMD paths. Quads split into two
    /// fan triangles but drop whole when any corner is inside the near plane;
    /// untextured gouraud polygons interpolate their three corner colours.
    /// One matrix per object, in object order, supplies the viewer's turntable
    /// rotation and distance.
    pub fn draw_ivm_unlit(
        &mut self,
        ivm: &crate::ivm::Ivm,
        joints: &[anim::Mat4x3],
        camera: &Camera,
    ) {
        self.draw_ivm(ivm, joints, camera, None);
    }

    /// Draw an item-view (`.ivm`) model, lit when `light` is given.
    ///
    /// The examine screen lights its model like an entity
    /// (`TmdComputeLight`): every corner normal is evaluated against the
    /// viewer's three lights over the ambient, the sum clamps at full scale and
    /// an untextured polygon then multiplies in its packet colour. The
    /// viewer's light rows are pre-multiplied by the camera
    /// (`MulMatrix0(&g_lightMatrix, &g_RoomCameraData)`) before the usual
    /// camera transform. `None` is the full-bright path.
    pub fn draw_ivm(
        &mut self,
        ivm: &crate::ivm::Ivm,
        joints: &[anim::Mat4x3],
        camera: &Camera,
        light: Option<&EntityLight>,
    ) {
        let mut triangles: Vec<Triangle> = Vec::new();
        for (object, joint) in ivm.objects.iter().zip(joints) {
            collect_ivm_triangles(object, joint, camera, light, &mut triangles);
        }
        self.rasterize_triangles(&ivm.texture, triangles);
    }

    /// [`Framebuffer::draw_ivm`], but while the GPU renderer draws the
    /// frame ([`Framebuffer::record`]) the model is queued for it instead
    /// ([`crate::draw2d::Kind::Model`]): it renders at the window's
    /// resolution into a target of its own, cut to the clip rect, and is
    /// drawn over what the frame drew before it.
    pub fn draw_ivm_captured(
        &mut self,
        ivm: &std::sync::Arc<crate::ivm::Ivm>,
        joints: &[anim::Mat4x3],
        camera: &Camera,
        light: Option<&EntityLight>,
        page: Option<std::sync::Arc<crate::hires::Replacement>>,
    ) {
        if self.list.is_none() {
            self.draw_ivm(ivm, joints, camera, light);
            return;
        }
        let mut triangles: Vec<Triangle> = Vec::new();
        for (object, joint) in ivm.objects.iter().zip(joints) {
            collect_ivm_triangles(object, joint, camera, light, &mut triangles);
        }
        triangles.sort_by(|a, b| b.depth.total_cmp(&a.depth));
        self.queue_model(
            crate::hires::ModelSource::Item(ivm.clone()),
            &triangles,
            page,
        );
    }

    /// Draw polygons already on the screen through `ivm`'s page, in the
    /// order given, each texel as stored through its polygon's CLUT row:
    /// the PlayStation's own primitives, which the original projects itself
    /// (RE 2's FILE binders). The texture maps affinely, as the GPU does a
    /// primitive with no depth, and a quad draws as the GPU's two halves,
    /// corners `(0, 1, 2)` and `(1, 3, 2)`. The corners are whole game
    /// pixels, doubled for RE 2's display (`Framebuffer::with_display`),
    /// where the original draws them. Under the GPU renderer they are queued
    /// like the examine viewer's model.
    pub fn draw_screen_polygons(
        &mut self,
        ivm: &std::sync::Arc<crate::ivm::Ivm>,
        polygons: &[ScreenPolygon],
        page: Option<std::sync::Arc<crate::hires::Replacement>>,
    ) {
        let triangles: Vec<Triangle> = polygons
            .iter()
            .flat_map(|polygon| {
                let halves: &[[usize; 3]] = if polygon.count == 4 {
                    &[[0, 1, 2], [1, 3, 2]]
                } else {
                    &[[0, 1, 2]]
                };
                halves.iter().map(|half| Triangle {
                    raster: half.map(|corner| RasterVertex {
                        position: polygon.corners[corner].map(|axis| axis as f32),
                        w: 1.0,
                        u: f32::from(polygon.uv[corner][0]),
                        v: f32::from(polygon.uv[corner][1]),
                        shade: [1.0; 3],
                    }),
                    depth: 1.0,
                    key: triangle_depth_key(1.0),
                    texture: 0,
                    palette_row: polygon.palette_row,
                    flat: None,
                    blend: false,
                    blend_weight: None,
                    mix: PacketMix::Weighted,
                    uv_nudge: [0; 3],
                    view_depth: false,
                    filtered: false,
                    page_x: 0,
                    marni: None,
                    queue_key: 0.0,
                    marni_half: 0.0,
                })
            })
            .collect();
        if self.list.is_none() {
            self.with_display(|display| {
                let mut depth = display.depth_buffer();
                for triangle in &triangles {
                    display.rasterize(&ivm.texture, triangle, PageFlags::default(), &mut depth);
                }
                recycle_depth(depth);
            });
            return;
        }
        self.queue_model(
            crate::hires::ModelSource::Item(ivm.clone()),
            &triangles,
            page,
        );
    }

    /// Queue `triangles`, drawn in order, for the GPU renderer's model pass
    /// ([`crate::draw2d::Kind::Model`]). RE2's Direct3D models are drawn as
    /// a scene's are, through the texture and the blends Marni gives them.
    fn queue_model(
        &mut self,
        source: crate::hires::ModelSource,
        triangles: &[Triangle],
        page: Option<std::sync::Arc<crate::hires::Replacement>>,
    ) {
        let Some(visible) = self.visible([0, 0, self.width as i32, self.height as i32], true)
        else {
            return;
        };
        let texture = source.texture();
        if triangles.is_empty() || texture.width == 0 || texture.height == 0 {
            return;
        }
        let [x0, y0, x1, y1] = visible;
        let (width, height) = ((x1 - x0) as f32, (y1 - y0) as f32);
        let filtered = triangles.iter().any(|triangle| triangle.filtered);
        let marni = filtered.then(|| {
            let draws = marni_scene::model_draws(triangles, texture);
            crate::gpu::scene::marni_model(&draws, [x0, y0, x1, y1].map(|side| side as f32))
        });
        let vertices = triangles
            .iter()
            .filter(|_| !filtered)
            .flat_map(|triangle| {
                let packed = (triangle.palette_row as u32 & 0xFF) << 8
                    | u32::from(triangle.view_depth) << 22
                    | u32::from(triangle.blend) << 24
                    | u32::from(triangle.flat.is_some()) << 25;
                std::array::from_fn::<_, 3, _>(|corner| {
                    let vertex = &triangle.raster[corner];
                    let w = vertex.w;
                    let ndc_x = (vertex.position[0] - x0 as f32) / width * 2.0 - 1.0;
                    let ndc_y = 1.0 - (vertex.position[1] - y0 as f32) / height * 2.0;
                    crate::hires::ModelVertex {
                        clip: [ndc_x * w, ndc_y * w, depth_ndc(w) * w, w],
                        uv: stored_uv(vertex, triangle.uv_nudge[corner], texture),
                        shade: vertex.shade,
                        packed,
                    }
                })
            })
            .collect();
        let list = self.list.as_deref_mut().expect("checked above");
        let [x, y] = list.offset;
        let rect = [x0 + x, y0 + y, x1 + x, y1 + y];
        list.push(crate::draw2d::Item {
            kind: crate::draw2d::Kind::Model(std::sync::Arc::new(crate::hires::Model {
                source,
                vertices,
                marni,
                page,
            })),
            rect: rect.map(|side| side as f32),
            uv: [0.0, 0.0, 1.0, 1.0],
            clip: rect,
            colour: [1.0; 4],
            map: crate::draw2d::Map::default(),
        });
    }

    /// The software 3D rasterizer is the software backend's: a framebuffer
    /// recording the GPU's 2D pass never reaches it. If one does, the frame
    /// is refused (a release build switches the session to software rather
    /// than presenting it without the drawing).
    fn assert_software_3d(&mut self) {
        if let Some(list) = self.list.as_deref_mut() {
            debug_assert!(false, "the software 3D rasterizer under the GPU backend");
            list.error = Some("the software 3D rasterizer under the GPU backend");
        }
    }

    fn rasterize_triangles(&mut self, texture: &Texture8, mut triangles: Vec<Triangle>) {
        triangles.sort_by(|a, b| b.depth.total_cmp(&a.depth));
        self.rasterize_in_order(texture, &triangles);
    }

    /// [`Framebuffer::rasterize_triangles`] in the order given, against the
    /// held depth if there is one ([`Framebuffer::hold_depth`]). RE2's models
    /// draw on its 640x480 display; under a held depth the holder has put
    /// the frame there (`Framebuffer::with_display`).
    fn rasterize_in_order(&mut self, texture: &Texture8, triangles: &[Triangle]) {
        if self.scale == 1
            && self.held_depth.is_none()
            && triangles.iter().any(|triangle| triangle.filtered)
        {
            self.with_display(|display| display.rasterize_in_order(texture, triangles));
            return;
        }
        let (mut depth, held) = self.take_depth();
        let mut twins = KnockoutTwins::default();
        let mut queue = MarniQueue::take();
        for (index, triangle) in triangles.iter().enumerate() {
            let page = twins.get(texture, triangle);
            if marni_queues(triangle, &page) {
                queue.push(triangle.queue_key, index, page);
            } else {
                self.rasterize(texture, triangle, page, &mut depth);
            }
        }
        for (_, index, page) in queue.sorted() {
            self.rasterize(texture, &triangles[*index], page.clone(), &mut depth);
        }
        queue.recycle();
        if held {
            self.put_depth(depth, held);
        } else {
            recycle_depth(depth);
        }
    }

    /// A cleared 24-bit depth buffer covering the framebuffer, reusing the
    /// allocation [`recycle_depth`] kept from an earlier draw.
    fn depth_buffer(&self) -> Vec<u32> {
        let mut depth = DEPTH_POOL.with(|pool| pool.take());
        depth.clear();
        depth.resize(
            self.width as usize * self.height as usize,
            crate::raster::DEPTH_CLEAR,
        );
        depth
    }

    /// Draw one model triangle the way the reference's GL path does on
    /// llvmpipe: `DrawTriangles3D` under `GL_SRC_ALPHA` blending, a
    /// `GL_LEQUAL` test against the 24-bit depth buffer and a depth write for
    /// opaque triangles only.
    ///
    /// A blending triangle blends every texel at its alpha. When the page has
    /// a knock-out twin (`twin`), the reference draws the same triangle again
    /// through it at full alpha, so the non-STP texels come out opaque.
    fn rasterize(
        &mut self,
        texture: &Texture8,
        triangle: &Triangle,
        page: PageFlags,
        depth: &mut [u32],
    ) {
        self.assert_software_3d();
        if texture.width == 0 || texture.height == 0 {
            return;
        }
        // A blending packet's vertex alpha is the record's foreground weight;
        // `None` keeps the M16 per-packet half blend.
        let alpha = if triangle.blend {
            blend_alpha(triangle.blend_weight)
        } else {
            1.0
        };
        let twin = page.twin;
        // RE2's Direct3D texture and whether Marni queues the triangle: a
        // semi-transparent packet, or a texture with transparent texels,
        // blends and writes no depth (`FUN_0040EAF0`).
        let surface = marni_surface(triangle, texture);
        let texels = match (&page.texels, triangle.filtered) {
            (Some(texels), _) => Some(texels.clone()),
            (None, true) => Some(std::rc::Rc::new(MarniTexels::new(
                texture,
                MarniPalette::of(triangle),
            ))),
            (None, false) => None,
        };
        let queued = writes_no_depth(triangle, &page);
        let scale = self.scale as f32;
        let offset = if triangle.filtered { MARNI_OFFSET } else { 0.0 };
        let vertices = std::array::from_fn(|corner| {
            let vertex = &triangle.raster[corner];
            let [u, v] = if triangle.filtered {
                surface.uv(vertex, texture)
            } else {
                stored_uv(vertex, triangle.uv_nudge[corner], texture)
            };
            crate::raster::GlVertex {
                x: vertex.position[0] * scale + offset,
                y: vertex.position[1] * scale + offset,
                // RE2's is Marni's `sz`, which Direct3D interpolates across
                // the screen.
                depth: if triangle.marni_half > 0.0 {
                    marni_sz(triangle.marni_half, vertex.w)
                } else {
                    depth_ndc(vertex.w)
                },
                w: vertex.w,
                u,
                v,
                color: [vertex.shade[0], vertex.shade[1], vertex.shade[2], alpha],
            }
        });
        let width = self.width as usize;
        let clip = self.clip;
        let rgba = &mut self.rgba;
        let view_depth = triangle.view_depth && triangle.marni_half == 0.0;
        crate::raster::draw_triangle_depth(
            &vertices,
            self.width,
            self.height,
            view_depth,
            #[inline(always)]
            |fragment| {
                if let Some([x, y, w, h]) = clip {
                    let (fx, fy) = (fragment.x as i64, fragment.y as i64);
                    let (x, y) = (i64::from(x), i64::from(y));
                    if fx < x || fy < y || fx >= x + i64::from(w) || fy >= y + i64::from(h) {
                        return;
                    }
                }
                let pixel = fragment.y * width + fragment.x;
                let Some(stored) = depth.get_mut(pixel) else {
                    return;
                };
                if fragment.depth > *stored {
                    return;
                }
                // The blended pass and its knockout twin leave depth alone; an
                // opaque triangle writes it even where its texel is transparent,
                // since the shader never discards.
                if !queued {
                    *stored = fragment.depth;
                }
                // An untextured packet samples the white texture; every other
                // packet samples its page through the palette row. Palette entry
                // zero is the PSX colour key (alpha 0), which leaves the pixel.
                // `coverage` is the texel's own alpha, which RE2's
                // `D3DTBLEND_MODULATEALPHA` multiplies into the blend.
                let (texel, blend, coverage) = match triangle.flat {
                    // A blended record's weight applies to its untextured packets
                    // too.
                    Some(_) => ([255, 255, 255], triangle.blend, 255),
                    // RE2's Direct3D filters its models' textures.
                    None if triangle.filtered => {
                        let Some(texels) = &texels else {
                            return;
                        };
                        let (texel, stp) = texels.sample(texture, surface, fragment.u, fragment.v);
                        if !queued {
                            // No blend: the texel's colour, whatever its alpha.
                            ([texel[0], texel[1], texel[2]], false, 255)
                        } else if texel[3] == 0 {
                            return;
                        } else {
                            let blend = triangle.blend && (!twin || stp);
                            ([texel[0], texel[1], texel[2]], blend, texel[3])
                        }
                    }
                    None => {
                        let texel_u = clamp_texel(fragment.u, texture.width);
                        let texel_v = clamp_texel(fragment.v, texture.height);
                        let index = texel_v * texture.width as usize + texel_u;
                        let Some(&palette_index) = texture.indices.get(index) else {
                            return;
                        };
                        if palette_index == 0 {
                            return;
                        }
                        let color = texture.palette(triangle.palette_row, palette_index);
                        // A blending triangle blends every texel unless the
                        // knock-out twin paints its non-STP texels back opaque.
                        let blend = triangle.blend
                            && (!twin || texture.palette_stp(triangle.palette_row, palette_index));
                        ([color[0], color[1], color[2]], blend, 255)
                    }
                };
                let offset = pixel * 4;
                let Some(slot) = rgba.get_mut(offset..offset + 4) else {
                    return;
                };
                let source_alpha = if blend {
                    mul_unorm8(unorm8(fragment.color[3]), coverage) as u8
                } else {
                    coverage
                };
                for (index, destination) in slot[..3].iter_mut().enumerate() {
                    let source =
                        unorm8(f32::from(texel[index]) * (1.0 / 255.0) * fragment.color[index]);
                    // Marni's packet modes: an additive part's texels are
                    // scaled by their alpha (`SRCALPHA`, `ONE`); `SRCCOLOR` on
                    // both sides reads no alpha at all.
                    *destination =
                        match triangle.mix {
                            PacketMix::Add if blend => {
                                destination.saturating_add(mul_unorm8(source, coverage) as u8)
                            }
                            PacketMix::AddQuarter if blend => destination.saturating_add(
                                mul_unorm8(mul_unorm8(source, 0x40) as u8, coverage) as u8,
                            ),
                            PacketMix::SourceColour if blend => {
                                source_colour_unorm8(source, *destination)
                            }
                            _ => blend_unorm8(source, *destination, source_alpha),
                        };
                }
                slot[3] = 255;
            },
        );
    }

    /// Ground shadows alone, over what the frame already holds, in
    /// `DrawFadeSpr`'s order, each fragment depth tested at its own
    /// perspective-correct view Z, or at Marni's `sz` under RE2's `H / 2`
    /// `marni_half`, as the models' are: what a screen draws under a model
    /// of its own,
    /// moved `offset` pixels as [`Framebuffer::draw_character_unlit`]'s
    /// model is. While the GPU renderer draws the frame, the shadows are
    /// rasterized into a layer of their own colour and coverage and queued
    /// as a sprite of it, as the effects' billboards are; the frame's
    /// pixels and the software 3D path aren't touched.
    pub fn draw_shadows(
        &mut self,
        shadows: &[Shadow<'_>],
        camera: &Camera,
        offset: [i32; 2],
        marni_half: Option<f32>,
    ) {
        let mut polys = shadow_polys(shadows, camera);
        for vertex in polys
            .iter_mut()
            .flat_map(|poly| &mut poly.triangles)
            .flatten()
        {
            vertex.x += offset[0] as f32;
            vertex.y += offset[1] as f32;
        }
        if self.list.is_none() {
            let (depth, held) = self.take_depth();
            for poly in &polys {
                self.rasterize_shadow_depth(poly, &depth, true, marni_half);
            }
            self.put_depth(depth, held);
            return;
        }
        let (width, height) = (self.width, self.height);
        let mut layer = vec![[0u8; 4]; width as usize * height as usize];
        let mut bounds: Option<[i32; 4]> = None;
        for poly in &polys {
            shadow_fragments(
                poly,
                width,
                height,
                1.0,
                None,
                ShadowDepth::ViewZ,
                |pixel, colour, alpha| {
                    let under = layer[pixel];
                    layer[pixel] = over_straight([colour[0], colour[1], colour[2], alpha], under);
                    let (x, y) = (
                        (pixel % width as usize) as i32,
                        (pixel / width as usize) as i32,
                    );
                    let [x0, y0, x1, y1] = bounds.get_or_insert([x, y, x + 1, y + 1]);
                    *x0 = (*x0).min(x);
                    *y0 = (*y0).min(y);
                    *x1 = (*x1).max(x + 1);
                    *y1 = (*y1).max(y + 1);
                },
            );
        }
        let Some([x0, y0, x1, y1]) = bounds else {
            return;
        };
        let mut visible = [x0, y0, x1, y1];
        if let Some([x, y, w, h]) = self.clip {
            visible = [
                visible[0].max(x),
                visible[1].max(y),
                visible[2].min(x.saturating_add(w)),
                visible[3].min(y.saturating_add(h)),
            ];
        }
        if visible[0] >= visible[2] || visible[1] >= visible[3] {
            return;
        }
        let area = [x0, y0, x1 - x0, y1 - y0];
        self.list_sprite(
            area,
            area,
            [false; 2],
            visible,
            crate::draw2d::TEXEL_ALPHA,
            [1.0; 4],
            |u, v| {
                if u < 0 || v < 0 || u >= width as i32 || v >= height as i32 {
                    return None;
                }
                let texel = layer[v as usize * width as usize + u as usize];
                (texel[3] != 0).then_some(texel)
            },
        );
    }

    /// `DrawMonitorEffect` (`0x442920`), RE 2's torn line on a monitor:
    /// [`torn_rows`] of the picture move to the left. Their right ends keep
    /// what they had.
    fn tear(&mut self, line: u8) {
        let (width, scale) = (self.width as usize, self.scale as usize);
        // The screen's 240 lines lie centred in the frame.
        let top = (self.height as usize).saturating_sub(HEIGHT as usize * scale) / 2;
        for (index, shift) in torn_rows(line) {
            let shift = shift as usize * scale;
            for row in 0..scale {
                let start = (top + index as usize * scale + row) * width;
                let moved = (start + shift) * 4..(start + width) * 4;
                self.rgba.copy_within(moved, start * 4);
            }
        }
    }

    /// Paint a sorted scene list: each triangle selects its own texture page,
    /// mask sprites the camera's mask page, shadows the baked shadow mask and
    /// effects the room's decoded effect pages. `depth` is tested and written,
    /// so a second list goes against the first's.
    fn draw_scene(
        &mut self,
        textures: &[&Texture8],
        page: Option<&Image>,
        effect_pages: &[Option<&Image>],
        items: &[SceneItem<'_>],
        marni_half: Option<f32>,
        depth: &mut [u32],
    ) {
        scene_draws(
            textures,
            page,
            effect_pages,
            items,
            marni_half,
            |draw| match draw {
                SceneDraw::Shadow(poly) => self.rasterize_shadow(poly, depth, marni_half),
                SceneDraw::Triangle {
                    triangle,
                    texture,
                    page,
                } => self.rasterize(texture, triangle, page, depth),
                SceneDraw::Mask {
                    quad,
                    page,
                    depth: sz,
                } => {
                    let depth = sz.map(|(sz, write)| SpriteDepth::new(depth, sz, write));
                    self.rasterize_mask(page, quad, depth);
                }
                SceneDraw::Effect {
                    quad,
                    page,
                    depth: sz,
                } => {
                    let depth = sz.map(|(sz, write)| SpriteDepth::new(depth, sz, write));
                    self.rasterize_effect(page, quad, depth);
                }
            },
        );
    }

    /// Rasterize one ground shadow (`MarniDrawTrianglesPersp`): the model
    /// pipeline with bilinear sampling, depth tested but never written, and
    /// alpha-blended by the texel's coverage times the vertex colour.
    fn rasterize_shadow(&mut self, poly: &ShadowPoly, depth: &[u32], marni_half: Option<f32>) {
        self.rasterize_shadow_depth(poly, depth, false, marni_half);
    }

    /// [`Framebuffer::rasterize_shadow`], each fragment at its own view Z's
    /// depth with `view_depth`, or at Marni's `sz` with `marni_half`.
    fn rasterize_shadow_depth(
        &mut self,
        poly: &ShadowPoly,
        depth: &[u32],
        view_depth: bool,
        marni_half: Option<f32>,
    ) {
        self.assert_software_3d();
        let rgba = &mut self.rgba;
        shadow_fragments(
            poly,
            self.width,
            self.height,
            self.scale as f32,
            Some(depth),
            match (marni_half, view_depth) {
                (Some(half), _) => ShadowDepth::Marni(half),
                (None, true) => ShadowDepth::ViewZ,
                (None, false) => ShadowDepth::Plane,
            },
            |pixel, colour, alpha| {
                let Some(slot) = rgba.get_mut(pixel * 4..pixel * 4 + 4) else {
                    return;
                };
                for (destination, source) in slot[..3].iter_mut().zip(colour) {
                    *destination = blend_unorm8(source, *destination, alpha);
                }
                slot[3] = 255;
            },
        );
    }

    /// Rasterize one mask sprite: opaque, unshaded, nearest-sampled, clipped
    /// to the framebuffer. The sprite's size equals its sampled region, so
    /// every screen pixel maps to exactly one page texel. A transparent texel
    /// (zero alpha, the page's black key colour) is a hole: it leaves the
    /// framebuffer pixel underneath untouched.
    fn rasterize_mask(
        &mut self,
        page: &Image,
        quad: &MaskQuad,
        mut depth: Option<SpriteDepth<'_>>,
    ) {
        self.assert_software_3d();
        if page.width == 0 || page.height == 0 || quad.size.0 == 0 || quad.size.1 == 0 {
            return;
        }

        let scale = i64::from(self.scale);
        let x0 = i64::from(quad.pos.0) * scale;
        let y0 = i64::from(quad.pos.1) * scale;
        let start_x = x0.max(0);
        let start_y = y0.max(0);
        let end_x = (x0 + i64::from(quad.size.0) * scale).min(i64::from(self.width));
        let end_y = (y0 + i64::from(quad.size.1) * scale).min(i64::from(self.height));
        if start_x >= end_x || start_y >= end_y {
            return;
        }

        let page_width = i64::from(page.width);
        let page_height = i64::from(page.height);
        let u0 = i64::from(quad.uv.0);
        let v0 = i64::from(quad.uv.1);
        let source_stride = page.width as usize * 4;
        let target_stride = self.width as usize * 4;
        for y in start_y..end_y {
            let texel_y = v0 + (y - y0) / scale;
            if !(0..page_height).contains(&texel_y) {
                continue;
            }
            for x in start_x..end_x {
                let texel_x = u0 + (x - x0) / scale;
                if !(0..page_width).contains(&texel_x) {
                    continue;
                }
                let source = texel_y as usize * source_stride + texel_x as usize * 4;
                let target = y as usize * target_stride + x as usize * 4;
                let (Some(texel), Some(slot)) = (
                    page.rgba.get(source..source + 4),
                    self.rgba.get_mut(target..target + 4),
                ) else {
                    continue;
                };
                if texel[3] == 0 {
                    continue;
                }
                if let Some(depth) = depth.as_mut()
                    && !depth.passes(y as usize * self.width as usize + x as usize)
                {
                    continue;
                }
                slot[0] = texel[0];
                slot[1] = texel[1];
                slot[2] = texel[2];
                slot[3] = 255;
            }
        }
    }

    /// Draw effect billboards on their own, far to near, with no scene
    /// around them: a 2D screen's effect pool. The software renderer
    /// rasterizes them exactly like the scene pass; a GPU frame list takes
    /// each as a 2D sprite of its page region.
    pub(crate) fn draw_effect_quads(&mut self, pages: &[Option<&Image>], quads: &[EffectQuad]) {
        let mut quads = quads.to_vec();
        mask::order_far_to_near(&mut quads, |quad| quad.key);
        for quad in &quads {
            let Some(page) = pages.get(quad.page).copied().flatten() else {
                continue;
            };
            if self.list.is_none() {
                self.rasterize_effect(page, quad, None);
                continue;
            }
            let src = [
                i32::from(quad.uv[0]),
                i32::from(quad.uv[1]),
                i32::from(quad.source[0]),
                i32::from(quad.source[1]),
            ];
            let dst = [quad.pos[0], quad.pos[1], quad.size[0], quad.size[1]];
            if dst[2] <= 0 || dst[3] <= 0 || src[2] <= 0 || src[3] <= 0 {
                continue;
            }
            let mut visible = [
                dst[0].max(0),
                dst[1].max(0),
                dst[0].saturating_add(dst[2]).min(self.width as i32),
                dst[1].saturating_add(dst[3]).min(self.height as i32),
            ];
            if let Some([x, y, w, h]) = self.clip {
                visible = [
                    visible[0].max(x),
                    visible[1].max(y),
                    visible[2].min(x.saturating_add(w)),
                    visible[3].min(y.saturating_add(h)),
                ];
            }
            if visible[0] >= visible[2] || visible[1] >= visible[3] {
                continue;
            }
            // The GPU effect layer's vertex colour: the tint record and the
            // blend level, over each texel's own alpha, as `rasterize_effect`
            // mixes them.
            let (tint, alpha) = quad.colour();
            let colour = [tint[0], tint[1], tint[2], alpha];
            let (width, height) = (page.width as i32, page.height as i32);
            let flags = crate::draw2d::TEXEL_ALPHA
                | (u32::from(quad.op == EffectBlend::Add) * crate::draw2d::ADDITIVE);
            self.list_sprite(src, dst, quad.mirror, visible, flags, colour, |u, v| {
                if u < 0 || v < 0 || u >= width || v >= height {
                    return None;
                }
                let offset = (v as usize * width as usize + u as usize) * 4;
                let texel = page.rgba.get(offset..offset + 4)?;
                (texel[3] != 0).then(|| [texel[0], texel[1], texel[2], texel[3]])
            });
        }
    }

    /// Rasterize one effect billboard: nearest-sampled, clipped to the
    /// framebuffer, with texture-entry-zero transparent (the page's zero
    /// alpha), an RGB multiply from the spawn's tint record and a half blend
    /// when the blend record calls for one.
    fn rasterize_effect(
        &mut self,
        page: &Image,
        quad: &EffectQuad,
        mut depth: Option<SpriteDepth<'_>>,
    ) {
        self.assert_software_3d();
        if page.width == 0 || page.height == 0 || quad.size[0] <= 0 || quad.size[1] <= 0 {
            return;
        }

        let page_width = page.width as usize;
        let (color, alpha) = quad.colour();
        let target_stride = self.width as usize;

        // `MarniDX::DrawSprite`: two unprojected triangles, `(x, y) (x1, y)
        // (x, y1)` and `(x, y1) (x1, y) (x1, y1)`, through the same llvmpipe
        // setup as the models. The vertex order fixes the plane rounding that
        // decides which texel a pixel centre on a texel edge lands on.
        let scale = self.scale as f32;
        let [x, y, w, h] =
            [quad.pos[0], quad.pos[1], quad.size[0], quad.size[1]].map(|v| v as f32 * scale);
        let (x1, y1) = (x + w, y + h);
        let [top, sheet_height] = quad.sheet.map(u32::from);
        let sheet_height = sheet_height.clamp(1, page.height.saturating_sub(top).max(1));
        let page_w = page.width as f32;
        let sheet_v = f32::from(quad.uv[1]) - top as f32;
        let u0 = f32::from(quad.uv[0]) / page_w;
        let v0 = sheet_v / sheet_height as f32;
        let u1 = (f32::from(quad.uv[0]) + f32::from(quad.source[0].max(1))) / page_w;
        let v1 = (sheet_v + f32::from(quad.source[1].max(1))) / sheet_height as f32;
        let (u0, u1) = if quad.mirror[0] { (u1, u0) } else { (u0, u1) };
        let (v0, v1) = if quad.mirror[1] { (v1, v0) } else { (v0, v1) };
        let corner = |x: f32, y: f32, u: f32, v: f32| crate::raster::GlVertex {
            x,
            y,
            depth: 0.0,
            w: 1.0,
            u,
            v,
            color: [1.0; 4],
        };
        let [[ax, ay], [bx, by], [cx, cy], [dx, dy]] = quad
            .corners
            .map_or([[x, y], [x1, y], [x, y1], [x1, y1]], |corners| {
                corners.map(|point| point.map(|v| v as f32 * scale))
            });
        let triangles = [
            [
                corner(ax, ay, u0, v0),
                corner(bx, by, u1, v0),
                corner(cx, cy, u0, v1),
            ],
            [
                corner(cx, cy, u0, v1),
                corner(bx, by, u1, v0),
                corner(dx, dy, u1, v1),
            ],
        ];
        let rgba = &mut self.rgba;
        if quad.op == EffectBlend::Smooth {
            // `MarniDrawTrianglesPersp`: bilinear, blended by coverage like
            // a ground shadow. `v` is sheet-relative; the sampler reads the
            // whole page.
            let whole_page = top == 0 && sheet_height == page.height;
            let page_v = |v: f32| {
                if whole_page {
                    v
                } else {
                    (v * sheet_height as f32 + top as f32) / page.height as f32
                }
            };
            for triangle in &triangles {
                crate::raster::draw_triangle_uv(triangle, self.width, self.height, |fragment| {
                    let texel = sample_bilinear(page, fragment.u, page_v(fragment.v));
                    if let Some(depth) = depth.as_mut()
                        && !depth.passes(fragment.y * target_stride + fragment.x)
                    {
                        return;
                    }
                    let target = (fragment.y * target_stride + fragment.x) * 4;
                    let Some(slot) = rgba.get_mut(target..target + 4) else {
                        return;
                    };
                    let mix = unorm8(f32::from(texel[3]) * (1.0 / 255.0) * alpha);
                    for (index, destination) in slot[..3].iter_mut().enumerate() {
                        let source = unorm8(f32::from(texel[index]) * (1.0 / 255.0) * color[index]);
                        *destination = blend_unorm8(source, *destination, mix);
                    }
                    slot[3] = 255;
                });
            }
            return;
        }
        // The colour and the level are whole 255ths (`EffectQuad::colour`).
        let tint = color.map(|channel| (channel * 255.0).round() as u32);
        let level = (alpha * 255.0).round() as u32;
        for triangle in &triangles {
            crate::raster::draw_triangle_uv(
                triangle,
                self.width,
                self.height,
                #[inline(always)]
                |fragment| {
                    let texel_x = clamp_texel(fragment.u, page.width);
                    let texel_y = top as usize + clamp_texel(fragment.v, sheet_height);
                    let source = texel_y * page_width * 4 + texel_x * 4;
                    let target = (fragment.y * target_stride + fragment.x) * 4;
                    let (Some(texel), Some(slot)) = (
                        page.rgba.get(source..source + 4),
                        rgba.get_mut(target..target + 4),
                    ) else {
                        return;
                    };
                    if texel[3] == 0 {
                        return;
                    }
                    if let Some(depth) = depth.as_mut()
                        && !depth.passes(fragment.y * target_stride + fragment.x)
                    {
                        return;
                    }
                    // `FlushSpriteCommands` hands the GPU an 8-bit vertex colour
                    // and alpha. llvmpipe stores the fragment's texel-times-colour
                    // as bytes and blends them in 8-bit fixed point, rounding
                    // each `x * y / 255` product.
                    let alpha = unorm8_product(u32::from(texel[3]), level);
                    for ((channel, &source), &tint) in
                        slot[..3].iter_mut().zip(&texel[..3]).zip(&tint)
                    {
                        let source = unorm8_product(u32::from(source), tint);
                        let frame = u32::from(*channel);
                        let blended = match quad.op {
                            EffectBlend::Normal => {
                                unorm_mul(source, alpha) + unorm_mul(frame, 255 - alpha)
                            }
                            EffectBlend::Add => frame + unorm_mul(source, alpha),
                            EffectBlend::Smooth => unreachable!("drawn above"),
                        };
                        *channel = blended.min(255) as u8;
                    }
                    slot[3] = 255;
                },
            );
        }
    }
}

thread_local! {
    /// The last depth buffer a draw finished with ([`recycle_depth`]).
    static DEPTH_POOL: std::cell::Cell<Vec<u32>> = const { std::cell::Cell::new(Vec::new()) };
}

/// Keep `depth`'s allocation for the next [`Framebuffer::depth_buffer`].
fn recycle_depth(depth: Vec<u32>) {
    DEPTH_POOL.with(|pool| pool.set(depth));
}

/// One draw of a scene list, as [`scene_draws`] hands them out.
enum SceneDraw<'i, 'a> {
    /// A ground shadow: depth tested, never written.
    Shadow(&'i ShadowPoly<'a>),
    /// A model triangle of `texture` under its page's flags; the triangle
    /// and the flags say whether it writes depth ([`writes_no_depth`]).
    Triangle {
        triangle: &'i Triangle,
        texture: &'i Texture8,
        page: PageFlags,
    },
    /// A mask sprite of `page`. `depth` is RE2's: its `sz` and whether it
    /// writes it; `None` paints over everything.
    Mask {
        quad: &'i MaskQuad,
        page: &'i Image,
        depth: Option<(f32, bool)>,
    },
    /// An effect billboard of `page`, with `depth` as a mask's.
    Effect {
        quad: &'i EffectQuad,
        page: &'i Image,
        depth: Option<(f32, bool)>,
    },
}

/// Hand `draw` a sorted scene list's items in the order they are painted.
///
/// Without `marni_half` that is the list's own, the painter's. With RE2's
/// `H / 2` the items are depth tested at Marni's `sz` and what Marni queues
/// is held back ([`MarniQueue`]): a shadow, a keyed or semi-transparent model
/// triangle and a keyed or semi-transparent sprite come after everything else,
/// farthest first, and write no depth; an opaque sprite is tested and
/// written in its place, and one Direct3D clips whole is left out.
fn scene_draws<'i, 'a>(
    textures: &[&'i Texture8],
    page: Option<&'i Image>,
    effect_pages: &[Option<&'i Image>],
    items: &'i [SceneItem<'a>],
    marni_half: Option<f32>,
    mut draw: impl FnMut(SceneDraw<'i, 'a>),
) {
    let mut twins = KnockoutTwins::default();
    let mut keyed_pages: Vec<((usize, u32, u32), bool)> = Vec::new();
    let mut keyed = |page: &Image, [top, height]: [u32; 2]| {
        cached(
            &mut keyed_pages,
            (page.rgba.as_ptr() as usize, top, height),
            || page_keyed(page, top, height),
        )
    };
    // An RE2 sprite's `sz`, `None` where Direct3D clips it whole: its
    // corners share it, so it is in front of the near plane or past the
    // far one together.
    let sprite_sz = |z: Option<i32>| {
        let sz = marni_sz(marni_half?, z? as f32);
        (0.0..=1.0).contains(&sz).then_some(sz)
    };
    // RE2's alpha queue: its shadows, and its keyed and semi-transparent
    // model triangles and sprites, drawn after everything opaque.
    let mut queue = MarniQueue::take();
    for (index, item) in items.iter().enumerate() {
        match item {
            // `TransObjectNgTin3_VinsNins` queues a shadow for its blend.
            SceneItem::Shadow(poly) if marni_half.is_some() => {
                queue.push(poly.queue_key, index, PageFlags::default());
            }
            SceneItem::Shadow(poly) => draw(SceneDraw::Shadow(poly)),
            SceneItem::Triangle(triangle) => {
                if let Some(&texture) = textures.get(triangle.texture) {
                    let page = twins.get(texture, triangle);
                    if marni_queues(triangle, &page) {
                        queue.push(triangle.queue_key, index, page);
                    } else {
                        draw(SceneDraw::Triangle {
                            triangle,
                            texture,
                            page,
                        });
                    }
                }
            }
            SceneItem::Mask(quad) => {
                let Some(page) = page else {
                    continue;
                };
                if marni_half.is_none() {
                    draw(SceneDraw::Mask {
                        quad,
                        page,
                        depth: None,
                    });
                    continue;
                }
                // `AddMask`'s sprite (`0x1002C`): opaque, it draws in its
                // place, depth tested and written; on a texture with a
                // transparent texel (its handle's `+0x30`), `TransSprPoly`
                // queues it.
                let Some(sz) = sprite_sz(quad.z) else {
                    continue;
                };
                if keyed(page, [0, page.height]) {
                    queue.push(marni_mean_sz([sz; 3]), index, PageFlags::default());
                } else {
                    draw(SceneDraw::Mask {
                        quad,
                        page,
                        depth: Some((sz, true)),
                    });
                }
            }
            SceneItem::Effect(quad) => {
                let Some(page) = effect_pages.get(quad.page).copied().flatten() else {
                    continue;
                };
                if marni_half.is_none() || quad.z.is_none() {
                    draw(SceneDraw::Effect {
                        quad,
                        page,
                        depth: None,
                    });
                    continue;
                }
                let Some(sz) = sprite_sz(quad.z) else {
                    continue;
                };
                if quad.semi_transparent() || keyed(page, quad.texture_rows(page)) {
                    queue.push(marni_mean_sz([sz; 3]), index, PageFlags::default());
                } else {
                    draw(SceneDraw::Effect {
                        quad,
                        page,
                        depth: Some((sz, true)),
                    });
                }
            }
        }
    }
    for (_, index, page_flags) in queue.sorted() {
        match &items[*index] {
            SceneItem::Triangle(triangle) => {
                if let Some(&texture) = textures.get(triangle.texture) {
                    draw(SceneDraw::Triangle {
                        triangle,
                        texture,
                        page: page_flags.clone(),
                    });
                }
            }
            SceneItem::Effect(quad) => {
                if let (Some(Some(page)), Some(sz)) =
                    (effect_pages.get(quad.page).copied(), sprite_sz(quad.z))
                {
                    draw(SceneDraw::Effect {
                        quad,
                        page,
                        depth: Some((sz, false)),
                    });
                }
            }
            SceneItem::Mask(quad) => {
                if let (Some(page), Some(sz)) = (page, sprite_sz(quad.z)) {
                    draw(SceneDraw::Mask {
                        quad,
                        page,
                        depth: Some((sz, false)),
                    });
                }
            }
            SceneItem::Shadow(poly) => draw(SceneDraw::Shadow(poly)),
        }
    }
    queue.recycle();
}

/// Whether [`Framebuffer::rasterize`] blends `triangle` and leaves the depth
/// alone: a semi-transparent packet, or an RE2 texture with transparent
/// texels (`FUN_0040EAF0`).
fn writes_no_depth(triangle: &Triangle, page: &PageFlags) -> bool {
    triangle.blend || (triangle.filtered && page.keyed)
}

/// Marni's alpha queue (`FUN_0040E820`): what `TransObjectNgTin3_VinsNins`
/// and `TransSprPoly` hold back from the opaque pass, kept in order of each
/// item's mean `sz`, farthest first, a new entry after the ones it ties.
/// `FUN_0040EC10` draws it once the opaque pass is done, depth tested and
/// writing no depth (`FUN_0040EAF0`). An entry is the index of a queued item
/// in its draw's list, with its page's flags.
struct MarniQueue {
    entries: Vec<(f32, usize, PageFlags)>,
}

thread_local! {
    /// The last queue's allocation ([`MarniQueue::recycle`]).
    static QUEUE_POOL: std::cell::Cell<Vec<(f32, usize, PageFlags)>> =
        const { std::cell::Cell::new(Vec::new()) };
}

impl MarniQueue {
    /// An empty queue in the allocation the last one left.
    fn take() -> Self {
        let mut entries = QUEUE_POOL.with(|pool| pool.take());
        entries.clear();
        Self { entries }
    }

    /// Queue item `index` under its mean `sz` ([`marni_mean_sz`]): larger
    /// is farther.
    fn push(&mut self, key: f32, index: usize, page: PageFlags) {
        self.entries.push((key, index, page));
    }

    /// The entries in the order the flush draws them, farthest first and
    /// ties in the order they were queued.
    fn sorted(&mut self) -> &[(f32, usize, PageFlags)] {
        self.entries.sort_by(|a, b| b.0.total_cmp(&a.0));
        &self.entries
    }

    /// Keep the queue's allocation for the next one.
    fn recycle(self) {
        QUEUE_POOL.with(|pool| pool.set(self.entries));
    }
}

/// An RE2 sprite against the scene's depth: `TransSprPoly` hands every
/// corner the same `sz` ([`marni_sz`]), tests it `LESS_EQUAL` and writes it
/// where the sprite is opaque.
struct SpriteDepth<'a> {
    buffer: &'a mut [u32],
    value: u32,
    write: bool,
}

impl<'a> SpriteDepth<'a> {
    fn new(buffer: &'a mut [u32], sz: f32, write: bool) -> Self {
        let value = (sz * crate::raster::DEPTH_CLEAR as f32).round_ties_even() as u32;
        Self {
            buffer,
            value,
            write,
        }
    }

    /// Whether the sprite's pixel at `pixel` passes, writing it if so.
    #[inline]
    fn passes(&mut self, pixel: usize) -> bool {
        match self.buffer.get_mut(pixel) {
            Some(stored) if self.value <= *stored => {
                if self.write {
                    *stored = self.value;
                }
                true
            }
            _ => false,
        }
    }
}

/// Whether a sprite texture, `height` rows of `page` from `top`, has a
/// transparent texel: Marni's texture handle `+0x30`, which `TransSprPoly`
/// queues the sprite for.
fn page_keyed(page: &Image, top: u32, height: u32) -> bool {
    let stride = page.width as usize * 4;
    let rows = page
        .rgba
        .get(top as usize * stride..(top + height) as usize * stride)
        .unwrap_or(&[]);
    rows.as_chunks::<4>().0.iter().any(|texel| texel[3] == 0)
}

/// Whether Marni queues an RE2 model triangle or a screen's sprite: a
/// semi-transparent packet, or one whose texture has a transparent texel
/// (`+0x2C`).
fn marni_queues(triangle: &Triangle, page: &PageFlags) -> bool {
    (triangle.filtered || triangle.marni_half > 0.0) && (triangle.blend || page.keyed)
}

/// `Marni::TransObjectNgTin3_VinsNins`' and `TransSprPoly`'s `sz` of a
/// corner at view Z `z`: `1 - (H / 2) / z`, in `f32`, `half` being the
/// integer `H / 2`.
#[inline]
pub(crate) fn marni_sz(half: f32, z: f32) -> f32 {
    1.0 - half / z
}

/// How far a Marni object is drawn from its display position, in display
/// pixels, both ways: Marni hands Direct3D the doubled positions as they are,
/// and Direct3D's pixel centres are on whole coordinates where the
/// rasterizer's are on halves.
const MARNI_OFFSET: f32 = 0.5;

/// `FUN_0040E820`'s key for a queued item: its three corners' `sz` summed in
/// order and times `0.33333334`, in `f32`.
fn marni_mean_sz(sz: [f32; 3]) -> f32 {
    (sz[0] + sz[1] + sz[2]) * 0.333_333_34
}

/// A model triangle's queue key, of its corners before the near clip.
fn marni_queue_key(raster: &[RasterVertex; 3], half: f32) -> f32 {
    marni_mean_sz(raster.map(|vertex| marni_sz(half, vertex.w)))
}

/// The fragment value `a / 255 * (b / 255)` of two 8-bit levels as llvmpipe
/// stores it, scaled by 255 and rounded: `a * b / 255` is never on a half
/// (510 doesn't divide `2ab + 255`, an odd number) and `f32`'s error is far
/// below the 1/510 that leaves, so it is the exact product rounded.
#[inline]
fn unorm8_product(a: u32, b: u32) -> u32 {
    (2 * a * b + 255) / 510
}

/// llvmpipe's `lp_build_mul` on 8-bit normalised values: `a * b / 255`,
/// rounded to nearest.
#[inline]
fn unorm_mul(a: u32, b: u32) -> u32 {
    let product = a * b + 0x80;
    (product + (product >> 8)) >> 8
}

/// Draw one frame of a parsed door animation over black.
///
/// Sets up the door VM camera (from/to points and focal length), draws every
/// order whose flags submit a draw (bit `0x8000` plus a low nibble of 1, 2 or
/// 3) with the door texture full-bright, then blends the frame's fade overlay.
/// The background stays black because the room behind the animation is hidden.
pub fn draw_door_scene(
    framebuffer: &mut Framebuffer,
    texture: &Texture8,
    frame: &crate::door::vm::Frame<'_>,
) {
    let draw = |framebuffer: &mut Framebuffer| {
        let full_bright = door_draws(frame)
            .all(|(order, _)| order.shading == crate::door::vm::DoorShading::FullBright);
        if full_bright {
            framebuffer.clear();
            let camera = door_camera(frame);
            let objects = door_draws(frame).map(|(order, mesh)| (mesh, &order.matrix));
            // An RE2 door's full-bright parts are `Marni_door_disp1`'s
            // sprites, their texels nearest.
            framebuffer.draw_objects_unlit(objects, texture, &camera, true);
        } else {
            // An RE2 door draws through the same scene the GPU renders.
            let door = DoorScene::new(frame);
            let meshes = door.meshes(texture);
            door.scene(&meshes).draw(framebuffer);
        }
        draw_fade_overlay(framebuffer, &frame.fade);
    };
    // RE2's door (its camera clips as its bodies' does) is drawn, faded and
    // all, on the 640x480 display.
    if frame.camera.near_clip {
        framebuffer.with_display(draw);
    } else {
        draw(framebuffer);
    }
}

/// The light an RE2 door part is drawn with through `camera`, over
/// `ambient` ([`re2_door_ambient`]).
///
/// `Door_Trans` sets `SetLightMatrix(door_ll * M)` and
/// `SetColorMatrix(door_lc)`, with `M` the part's composite view matrix
/// (`Sp_matrix` times its world matrix, both of the frame before: see
/// [`DoorScene::meshes`]). Marni (`FUN_004462e0`,
/// `TransObject`) then colours a corner
/// `min(255, ambient + sum_i (door_lc >> 4) * max(0, door_ll_i . (M n)))`
/// with `n` the unit normal, and multiplies it by the part's `0x80` doubled,
/// which leaves it as it is. The back colour never reaches Marni. A source
/// here adds `max(0, -(C R n) . (C dir) / 4096) * colour * 255 / 128` for the
/// camera `C` and part rotation `R`, so each `door_ll` row goes through
/// `C`'s transpose, negated and scaled by `(door_lc >> 4) / 255` at a colour
/// of `0x80`. Each row's Y is negated first: `FUN_004462e0` hands
/// Marni `door_ll * M` with its Y column negated, which against `C`'s
/// view (Y up, where `Sp_matrix`'s is down) is the row's Y turned over. A
/// part turned so its normals' Y meets the view's (409's ladder down into
/// 410, door `0x16`, its rungs and rails) shows it; a level one doesn't.
/// The turn holds only for a level camera, whose view keeps its Y apart, as
/// `Door_init`'s always is (from `(10000, 0, 0)` to the origin).
pub fn re2_door_light(camera: &Camera, ambient: [u8; 3]) -> EntityLight {
    use crate::door2::vm::{COLOUR_MATRIX, LIGHT_MATRIX};
    debug_assert_eq!(
        camera.from[1], camera.look_at[1],
        "a door's camera is level"
    );
    let view = stored_camera_matrix(camera.from, camera.look_at);
    EntityLight {
        ambient: ambient.map(f64::from),
        sources: std::array::from_fn(|light| {
            let scale = f64::from(COLOUR_MATRIX[0][light] >> 4) / CHANNEL_MAX;
            let [x, y, z] = LIGHT_MATRIX[light];
            let row = [x, -y, z];
            EntityLightSource {
                dir: std::array::from_fn(|axis| {
                    let world: f64 = (0..3)
                        .map(|k| f64::from(view[k][axis]) * f64::from(row[k]))
                        .sum::<f64>()
                        / 4096.0;
                    (-world * scale).round() as i32
                }),
                color: [0x80; 3],
            }
        }),
        full: 0x80,
    }
}

/// The ambient an RE2 door is lit over, out of 255: that of `room`'s current
/// camera, which `Game_loop` gave Marni (`Set_clear_color` at `0x4C05AD`)
/// before it waited for the door.
pub fn re2_door_ambient(room: &RoomState) -> [u8; 3] {
    let lighting = Lighting::from_room(room);
    if !lighting.is_re2() {
        return [0; 3];
    }
    lighting
        .latched([0; 3])
        .ambient
        .map(|channel| channel as u8)
}

/// The light of a full-bright door part: an ambient of 255 and no sources,
/// every texel as stored.
pub(crate) const FULL_BRIGHT_LIGHT: EntityLight = EntityLight {
    ambient: [CHANNEL_MAX; 3],
    sources: [EntityLightSource {
        dir: [0; 3],
        color: [0; 3],
    }; 3],
    full: 0xFF,
};

fn door_camera(frame: &crate::door::vm::Frame<'_>) -> Camera {
    let door = &frame.camera;
    if !door.near_clip {
        return Camera::from_points(door.from, door.to, door.focal);
    }
    // RE2's doors go through `MarniSortEmdGallery`'s prims (`Door_model_init`
    // types them 0x158) and `TransObject`, as its bodies do, and `Door_init`
    // (`0x44FEF0`) sets their view with `Set_view`.
    Camera {
        near_clip: true,
        ..Camera::from_set_view(door.from, door.to, door.focal)
    }
}

/// The orders of a door frame that submit a draw (bit `0x8000` plus a low
/// nibble of 1, 2 or 3), with their TMD object.
fn door_draws<'f, 'a>(
    frame: &'f crate::door::vm::Frame<'a>,
) -> impl Iterator<Item = (&'f crate::door::vm::OrderFrame<'a>, &'a TmdObject)> {
    frame.orders.iter().filter_map(|order| {
        let draws = order.flags & 0x8000 != 0 && matches!(order.flags & 0xF, 1..=3);
        if !draws {
            return None;
        }
        order.mesh.map(|mesh| (order, mesh))
    })
}

/// One frame of a door animation for the GPU scene: [`draw_door_scene`]'s
/// draws as one mesh, so the door's page can take a pack's HD replacement
/// like any model's. The fade is left to the overlay.
pub struct DoorScene {
    pub camera: Camera,
    /// No room lights: each mesh carries its own fixed light.
    pub lighting: Lighting,
    /// Each order's mesh copy (its vertex writes applied) as an object.
    mesh: Tmd,
    /// Each order's world matrix, a joint per object.
    joints: Vec<anim::Mat4x3>,
    /// The orders that don't draw this frame.
    hidden: u32,
    /// The drawing orders RE2's door light shades ([`re2_door_light`]); the
    /// others draw full-bright, as every RE1 door does.
    lit: u32,
    /// The rotation each order's light goes through ([`Self::meshes`]).
    light_rotations: Vec<[[i32; 3]; 3]>,
    /// The lit orders' ambient ([`crate::door::vm::Frame::ambient`]).
    ambient: [u8; 3],
}

/// `mesh` with direct UVs and CLUT row: the door TIM is one 128x256 page
/// with one CLUT row (see [`collect_triangles`]), so the page bits and the
/// VRAM CLUT row the primitives carry (page 5, row 31) select no other
/// texels.
///
/// `MarniPolygonObject::Open` (`0x430A60`), which makes `re2`'s, adds 128 to
/// the `u` of a primitive on an odd page. The door's texture is only that
/// wide and wraps, but a coordinate is over one less than the width, so the
/// texel is the next one, for a `u` under 128 as every door's is. The lift's
/// (door `0x28`) are the only primitives the files have on another page than
/// 0.
fn door_object(mesh: &TmdObject, re2: bool) -> TmdObject {
    let mut object = mesh.clone();
    for prim in &mut object.prims {
        if re2 && prim.textured && prim.tsb & 1 != 0 {
            for uv in &mut prim.uv {
                uv[0] = uv[0].wrapping_add(1);
            }
        }
        prim.tsb &= !0x1F;
        prim.clut = (prim.clut & !(0x01FF << 6)) | (480 << 6);
    }
    object
}

impl DoorScene {
    pub fn new(frame: &crate::door::vm::Frame<'_>) -> Self {
        let mut hidden = 0u32;
        let mut objects = Vec::new();
        let mut joints = Vec::new();
        let mut lit = 0u32;
        let mut light_rotations = Vec::new();
        for (index, order) in frame.orders.iter().take(32).enumerate() {
            let draws = order.flags & 0x8000 != 0 && matches!(order.flags & 0xF, 1..=3);
            match order.mesh {
                Some(mesh) if draws => {
                    let mut object = door_object(mesh, frame.camera.near_clip);
                    if order.shading == crate::door::vm::DoorShading::LitAdditive {
                        for prim in &mut object.prims {
                            prim.blend = true;
                            prim.mix = PacketMix::Add;
                        }
                    }
                    if order.shading != crate::door::vm::DoorShading::FullBright {
                        lit |= 1 << index;
                    }
                    objects.push(object);
                }
                _ => {
                    hidden |= 1 << index;
                    objects.push(TmdObject::default());
                }
            }
            joints.push(order.matrix);
            let back = std::array::from_fn(|row| {
                std::array::from_fn(|column| order.matrix.r[column][row])
            });
            light_rotations.push(mul_matrix0(&order.light_turn, &back));
        }
        Self {
            camera: door_camera(frame),
            lighting: Lighting {
                ambient: [0; 3],
                lights: [Light::default(); 3],
            },
            mesh: Tmd { objects },
            joints,
            hidden,
            lit,
            light_rotations,
            ambient: frame.ambient,
        }
    }

    /// The door as meshes over the same objects: the full-bright orders, then
    /// each lit one.
    ///
    /// `Door_Trans` (`0x450350`) makes a part's light matrix before its
    /// `Workm`, so the light falls on the part as it stood a frame ago, and
    /// not at all on its first frame, when that is still zero. The light's
    /// rows are turned to what this frame's matrix takes to the same.
    ///
    /// The lit parts come as Marni's ordering table hands them out
    /// (`table_slot`): the furthest slot first, and in a slot the last
    /// part put there. It shows where see-through parts tie in depth, as the
    /// bars of a folding gate do.
    pub fn meshes<'a>(&'a self, texture: &'a Texture8) -> Vec<EntityMesh<'a>> {
        let mesh = |hidden_joints, light, light_rotation, nearest| EntityMesh {
            mesh: &self.mesh,
            texture,
            joints: &self.joints,
            tint: [255; 3],
            blend_weight: None,
            joint_blend: false,
            hidden_joints,
            light_pos: None,
            per_joint_light: false,
            own_light: None,
            complex_object: None,
            view_z_shift: 0,
            light_rotation,
            fixed_light: Some(light),
            joint_colours: NO_JOINT_COLOURS,
            hd_name: None,
            marni: None,
            nearest,
        };
        let light = re2_door_light(&self.camera, self.ambient);
        // The full-bright parts are `Marni_door_disp1`'s sprites.
        let flat = mesh(self.hidden | self.lit, FULL_BRIGHT_LIGHT, None, true);
        let mut lit: Vec<usize> = (0..self.light_rotations.len())
            .rev()
            .filter(|index| self.lit & (1 << index) != 0)
            .collect();
        lit.sort_by_key(|&index| std::cmp::Reverse(self.table_slot(index)));
        let lit = lit.into_iter().map(|index| {
            mesh(
                !(1 << index),
                light,
                Some(self.light_rotations[index]),
                false,
            )
        });
        std::iter::once(flat).chain(lit).collect()
    }

    /// The slot of Marni's ordering table that `Marni_door_disp0` (`0x432C60`)
    /// puts lit part `index` in: its view Z over 16, up to 0x1000
    /// (`FUN_004462e0`), over 128, and 0 for an additive one.
    fn table_slot(&self, index: usize) -> i32 {
        let additive = (self.mesh.objects[index].prims.iter())
            .any(|prim| prim.blend && prim.mix == PacketMix::Add);
        if additive {
            return 0;
        }
        (view_z(&self.camera, &self.joints[index]) >> 4).clamp(0, 0x1000) >> 7
    }

    /// The scene over black: the meshes and nothing else.
    pub fn scene<'a>(&'a self, meshes: &'a [EntityMesh<'a>]) -> GameplayScene<'a> {
        GameplayScene {
            background: None,
            origin: [0, 0],
            torn_line: 0,
            colour: [255; 3],
            meshes,
            shadows: &[],
            ribbon: (&[], 0),
            camera: &self.camera,
            lighting: &self.lighting,
            mask_layer: None,
            effect_layer: None,
            // No mesh takes the room pass's light rotation: the door light
            // is in world space.
            mirror_from: 0,
            mirror: None,
            debug: &[],
        }
    }
}

/// Blend a full-screen fade overlay over the framebuffer.
///
/// `fade_type` 1 is a white flash and 2 (or anything else) is black. The
/// overlay alpha is `state >> 7` clamped to 0..=255, matching the original's
/// fading-rect brightness. The GPU blends with `round(src * (255 - alpha) +
/// target * alpha) / 255`; truncating here leaves the door and room-entry
/// fades one LSB dark over most of a fading frame.
pub fn draw_fade_overlay(framebuffer: &mut Framebuffer, fade: &crate::door::vm::Fade) {
    let alpha = (fade.state >> 7).clamp(0, 255) as u8;
    let colour = if fade.fade_type == 1 {
        crate::transition::FadeColor::White
    } else {
        crate::transition::FadeColor::Black
    };
    framebuffer.fade_to_color(colour, alpha);
}

/// A posed entity model ready to be interleaved with a room's mask layer.
#[derive(Debug, Clone, Copy)]
pub struct EntityMesh<'a> {
    /// The TMD mesh to draw.
    pub mesh: &'a Tmd,
    /// The mesh's texture page.
    pub texture: &'a Texture8,
    /// One 4.12 joint matrix per mesh object, in object order.
    pub joints: &'a [anim::Mat4x3],
    /// Per-channel RGB multiplier applied to every shaded triangle (default
    /// white); the shared plumbing for `model_op` and `objs_hide`.
    pub tint: [u8; 3],
    /// The record's background blend weight (the original's `+0x68` field),
    /// from `record_blend_weight` and the record's `DAT_004d2be0` override.
    /// `None` keeps the M16 per-packet half blend; `Some(weight)` mixes a
    /// blended texel as `source * (256 - weight) + background * weight`, so
    /// `Some(0)` draws opaque and `Some(0x30)` keeps 18.75% background.
    pub blend_weight: Option<u8>,
    /// Resolve the blend weight per mesh object instead: an RE1 entity's
    /// joints are separate TMD records, so `CreateTmdObjectInternal` weighs
    /// each one by its own first semi-transparent primitive
    /// (`object_blend_weight`). The GPU renderer draws such a mesh once per
    /// distinct weight (`gpu::scene::blend_groups`).
    pub joint_blend: bool,
    /// Joint draw gate: bit `i` set means joint `i` is hidden and never draws
    /// (not even in the mirror copy), the port's stand-in for the joint flag
    /// byte's bit 0.
    pub hidden_joints: u32,
    /// Where the room lights latch (`update_entity_lighting`): an entity's
    /// own matrix translation (`ent + 0x34`, its feet), not its root joint.
    /// `None` latches at the first joint, which for a room object or item
    /// record is the record position the original passes (`obj + 0x34`).
    pub light_pos: Option<[i32; 3]>,
    /// Yawn (ids `0x0D`/`0x12`): `render_entity` re-latches the lights at
    /// every joint's world translation before drawing it.
    pub per_joint_light: bool,
    /// The parts of an RE 2 body the room lights from their own place.
    pub own_light: Option<OwnLight>,
    /// The mesh object the reference draws through its complex pool
    /// (`ComplexTmdObjectSetup` / `FUN_00486df0`) instead of the TMD path:
    /// Plant 42's root ball. See `collect_complex_pool`.
    pub complex_object: Option<usize>,
    /// Added to the view-space Z of every joint, after the camera is composed
    /// (`RoomObjectRender` bumps `localMatrix.t[2]` for the heliport's rotors).
    pub view_z_shift: i32,
    /// The light matrix's right operand when it is not the identity:
    /// `SetLightMatrix(MulMatrix0(g_lightMatrix, rotation))`. The Tyrant's
    /// heart passes its anchor joint's world rotation.
    pub light_rotation: Option<[[i32; 3]; 3]>,
    /// A light that replaces the room's latched one: an RE2 door's
    /// ([`re2_door_light`]).
    pub fixed_light: Option<EntityLight>,
    /// Per-joint `JointSetColorTint` colours (1/128 multipliers); a non-zero
    /// entry draws the joint unlit in that colour.
    pub joint_colours: [[u8; 3]; 32],
    /// The stem under `hires/` that names the texture page's HD
    /// replacement (a room model's `room/<id>/object/<slot>`); the content hashes remain
    /// the fallback. `None` for a page with no stable name.
    pub hd_name: Option<&'a str>,
    /// An RE 2 character's texture layout ([`crate::model::Emd::marni`]).
    pub marni: Option<crate::model::MarniLayout>,
    /// RE 2's texels nearest, where its models are filtered: a flat door's
    /// parts, which `Marni_door_disp1` submits as sprites (type `0x1004D`)
    /// through `SetFiltering(0)`.
    pub nearest: bool,
}

/// The parts with `Be_flg`'s `0x1000`, by bit, and the room's lights.
/// `ko_joint_trans2` calls `Set_light` on such a part's `Workm` before it
/// draws it, but not `SetColorMatrix`: the lights reach the part from where it
/// is, with the colours they have at the body's first part.
#[derive(Debug, Clone, Copy)]
pub struct OwnLight {
    pub joints: u32,
    pub lighting: Lighting,
}

/// The joint carries no `JointSetColorTint` colour.
pub const NO_JOINT_COLOUR: [u8; 3] = [1; 3];

/// A skeleton with no tinted joint.
pub const NO_JOINT_COLOURS: [[u8; 3]; 32] = [NO_JOINT_COLOUR; 32];

/// The original's `GetTmdBlendMode` plus `CreateTmdObjectInternal`'s remap:
/// the background weight of the first semi-transparent primitive of `model`,
/// or `None` when the TMD carries none.
///
/// `GetTmdBlendMode` returns `blend_override` when it is set, otherwise the
/// primitive texpage ABR field's raw table value `{0x80, 0x00, 0x80, 0xD0}`.
/// `CreateTmdObjectInternal` then keeps only that value's zero/non-zero
/// distinction: `0x00` leaves the record opaque and every non-zero value
/// collapses to the `0x80` half blend, except the `cmd_omodel_set` `0x30`
/// override, which becomes the `0x33` (0.2) background weight. One primitive
/// marks every record of the TMD.
pub(crate) fn record_blend_weight(model: &Tmd, blend_override: Option<u8>) -> Option<u8> {
    let prim = model
        .objects
        .iter()
        .flat_map(|object| &object.prims)
        .find(|prim| prim.blend)?;
    Some(remap_blend_mode(prim, blend_override))
}

/// [`record_blend_weight`] for one TMD object: the weight an entity joint's
/// own record gets. `cmd_omodel_set`'s override is reset before any entity
/// record is built, so none applies.
pub(crate) fn object_blend_weight(object: &TmdObject) -> Option<u8> {
    let prim = object.prims.iter().find(|prim| prim.blend)?;
    Some(remap_blend_mode(prim, None))
}

/// `GetTmdBlendMode`'s ABR table value (or the override), remapped by
/// `CreateTmdObjectInternal` to the record's background weight.
fn remap_blend_mode(prim: &TmdPrim, blend_override: Option<u8>) -> u8 {
    const ABR_MODE: [u8; 4] = [0x80, 0x00, 0x80, 0xD0];
    match blend_override.unwrap_or(ABR_MODE[usize::from((prim.tsb >> 5) & 3)]) {
        0 => 0x00,
        0x30 => 0x33,
        _ => 0x80,
    }
}

impl EntityMesh<'_> {
    /// The blend weight `object` draws with: its own record's under
    /// [`joint_blend`](Self::joint_blend), the mesh's otherwise.
    pub(crate) fn object_blend_weight(&self, object: &TmdObject) -> Option<u8> {
        if self.joint_blend {
            object_blend_weight(object)
        } else {
            self.blend_weight
        }
    }

    /// `camera` with this mesh's [`view_z_shift`](Self::view_z_shift) folded
    /// into its view translation.
    pub(crate) fn view_camera(&self, camera: &Camera) -> Camera {
        let mut camera = *camera;
        camera.trans[2] += self.view_z_shift;
        camera.view_z_shift += self.view_z_shift;
        camera
    }

    /// Light the mesh by `lighting` in the room's place, latched where the
    /// room's would be; one with a light of its own keeps it.
    pub(crate) fn light_by(&mut self, lighting: &Lighting) {
        self.fixed_light.get_or_insert_with(|| {
            lighting.latched(self.light_pos.unwrap_or(root_position(self.joints)))
        });
        if let Some(own) = &mut self.own_light {
            own.lighting = *lighting;
        }
    }

    /// `light`, the mesh's own, as it reaches joint `index`: see [`OwnLight`].
    pub(crate) fn joint_light(&self, index: usize, mut light: EntityLight) -> EntityLight {
        if let Some(own) = &self.own_light
            && index < 32
            && own.joints & 1 << index != 0
            && let Some(joint) = self.joints.get(index)
        {
            let there = own.lighting.latched(joint.t);
            for (source, own) in light.sources.iter_mut().zip(there.sources) {
                source.dir = own.dir;
            }
        }
        light
    }

    /// The light the primary pass draws this mesh under, from the room's
    /// latched `light`: its [`fixed_light`](Self::fixed_light) and
    /// [`light_rotation`](Self::light_rotation).
    pub(crate) fn primary_light(&self, light: EntityLight) -> EntityLight {
        let light = self.fixed_light.unwrap_or(light);
        match &self.light_rotation {
            Some(rotation) => light.rotated(rotation),
            None => light,
        }
    }

    /// Whether joint `index` draws.
    pub(crate) fn joint_visible(&self, index: usize) -> bool {
        index < 32 && self.hidden_joints & (1 << index) == 0
    }
}

/// A ground shadow ready to be interleaved with the masks and the model.
///
/// The quad spans `[-half_x, +half_x] x [-half_z, +half_z]` around `shift`
/// in the entity's local frame, is yawed by `angle` and placed at `pos` (Y is
/// the floor height). `texture` is the baked coverage page: white texels whose alpha is
/// how far the destination is multiplied towards `tint`. `lift` is the
/// per-(room, camera) view-space Y offset of the placement record.
#[derive(Debug, Clone, Copy)]
pub struct Shadow<'a> {
    /// The baked shadow coverage page: white texels whose alpha is the
    /// darkening amount.
    pub texture: &'a Image,
    /// Ground point under the entity.
    pub pos: [i32; 3],
    /// Entity yaw; the quad rotates with it.
    pub angle: u16,
    /// Half-extent along the entity's local X.
    pub half_x: i32,
    /// Half-extent along the entity's local Z.
    pub half_z: i32,
    /// The quad's centre in the entity's local X/Z: an uneven
    /// `BillboardSetRect` (the player's stairway quad) sits off the entity.
    pub shift: [i32; 2],
    /// The placement record's view-space Y offset, added to the primitive's
    /// translation row. Positive values drop the quad down the screen.
    pub lift: i32,
    /// The colour the quad blends towards.
    pub tint: [u8; 3],
}

/// One camera's room-mask layer: its decoded page plus the ordering inputs.
///
/// The engine loads the camera's `room/<id>/mask/<camera>.bmp` entry from
/// the pack, decodes it with [`crate::bmp::decode_mask`] (which cuts the
/// page's black key colour to transparent) and pairs it with the camera's
/// [`Cut`]. [`MaskLayer::new`] starts from the cut's own
/// `mask_active` bits; a script toggle can pass an updated `active` instead.
#[derive(Debug, Clone, Copy)]
pub struct MaskLayer<'a> {
    /// Room identity, used to select the per-(room, camera) ordering records.
    pub room: RoomId,
    /// Camera index within the room.
    pub camera: usize,
    /// The camera's parsed cut, carrying its mask sprites in file order.
    pub cut: &'a Cut,
    /// The decoded mask page; sprite UVs index it directly.
    pub page: &'a Image,
    /// Visibility bits, one per one-based group id.
    pub active: u32,
}

impl<'a> MaskLayer<'a> {
    /// A layer whose active bits start at the cut's own `mask_active`.
    pub fn new(room: RoomId, camera: usize, cut: &'a Cut, page: &'a Image) -> Self {
        Self {
            room,
            camera,
            cut,
            page,
            active: cut.mask_active,
        }
    }
}

/// Every input of one gameplay frame, bundled so the software rasterizer
/// ([`GameplayScene::draw`]) and the optional GPU renderer (`crate::gpu`) draw
/// from the same description. The fields are the arguments of
/// [`draw_gameplay_scene_with_effects`].
#[derive(Debug, Clone, Copy)]
pub struct GameplayScene<'a> {
    pub background: Option<&'a Image>,
    pub origin: [i32; 2],
    /// The line `DrawMonitorEffect` tears the picture at, 0 for none: the
    /// background, the bodies, their shadows and the effects tear, the masks
    /// and the meshes before [`mirror_from`](Self::mirror_from) go over them.
    pub torn_line: u8,
    pub colour: [u8; 3],
    pub meshes: &'a [EntityMesh<'a>],
    pub shadows: &'a [Shadow<'a>],
    /// The Tyrant's slash ribbon this tick and its tint byte (`ribbon_polys`).
    pub ribbon: (&'a [[[i32; 3]; 4]], u8),
    pub camera: &'a Camera,
    pub lighting: &'a Lighting,
    pub mask_layer: Option<&'a MaskLayer<'a>>,
    pub effect_layer: Option<&'a EffectLayer<'a>>,
    pub mirror_from: usize,
    pub mirror: Option<&'a MirrorPass<'a>>,
    /// Debug triangles drawn over the scene, depth tested against the meshes
    /// ([`DebugVertex`]); empty outside the F4 debug views. The GPU renderer
    /// draws them; the software path leaves them to its caller.
    pub debug: &'a [DebugVertex],
}

/// `DrawMonitorEffect` (`0x442920`), RE 2's torn line on a monitor: the rows
/// it moves and how many pixels to the left, seven from `line` on. No rows
/// for line 0.
pub fn torn_rows(line: u8) -> impl Iterator<Item = (i32, i32)> {
    let rows = (i32::from(line)..HEIGHT as i32).zip([2, 3, 4, 4, 4, 3, 2]);
    rows.take(if line == 0 { 0 } else { 7 })
}

/// A texel times a vertex colour channel, as the reference's GL modulate
/// stores it: `round(texel * colour / 255)`. The RE1 epilogue's 0x60 backdrop
/// (colour 191) shows texel 41 as 31, where truncation gives 30.
fn modulate(texel: u8, colour: u8) -> u8 {
    ((u32::from(texel) * u32::from(colour) + 127) / 255) as u8
}

/// One corner of a debug triangle: a logical 320x240 screen position, the
/// view depth it sits at and a straight RGBA colour. `write` triangles write
/// depth, so the debug geometry occludes itself (and the meshes drawn
/// behind it); the others only test it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DebugVertex {
    pub position: [f32; 2],
    pub depth: f32,
    pub colour: [u8; 4],
    pub write: bool,
}

impl GameplayScene<'_> {
    /// Rasterize the scene in software; see [`draw_gameplay_scene_with_effects`].
    pub fn draw(&self, framebuffer: &mut Framebuffer) {
        draw_gameplay_scene_with_ribbon(
            framebuffer,
            self.background,
            self.origin,
            self.torn_line,
            self.colour,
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
    }
}

/// Draw one gameplay frame: the background, then the depth-sorted scene list.
///
/// The meshes' triangles are collected in slice order and pre-sorted
/// far-to-near with a stable sort, so at an exact tie the player, whose mesh
/// the caller places after the NPCs' (the original queues the enemies before
/// the player), paints over an NPC. The scene sprites are then merged in
/// (`scene_order`): a sprite paints before a triangle only when its key is
/// strictly greater than the triangle's mean view Z, and equal-key sprites
/// keep the original's queue order: the ground shadows, then the masks in
/// [`mask::mask_submission_order`]. Inactive groups and hidden entries
/// never reach the list. Each triangle keeps the index of its mesh's texture
/// page.
pub fn draw_gameplay_scene(
    framebuffer: &mut Framebuffer,
    background: Option<&Image>,
    meshes: &[EntityMesh<'_>],
    shadows: &[Shadow<'_>],
    camera: &Camera,
    lighting: &Lighting,
    mask_layer: Option<&MaskLayer<'_>>,
) {
    draw_gameplay_scene_with_effects(
        framebuffer,
        background,
        [0, 0],
        [255; 3],
        meshes,
        shadows,
        camera,
        lighting,
        mask_layer,
        None,
        0,
        None,
    );
}

/// [`draw_gameplay_scene`] with the room's effect billboards interleaved.
///
/// `origin` is the display origin the background samples through (screen
/// panning and shake; the sampled window shifts the opposite way, so a
/// positive X moves the image right) and `colour` its global colour
/// multiplier. The effect quads are queued after the ground shadows and before
/// the masks (the original's `update_2d_effects` runs after the entity pass
/// and before `DrawRoomSpr`), so at an exact key tie an effect paints over a
/// triangle or shadow and under a mask.
/// `mirror_from` is the first mesh index eligible for the mirror pass: the
/// room object and item meshes come first and are never reflected.
///
/// `mirror` appends the entity meshes' mirrored triangles, drawn through the
/// reflected camera where [`MirrorPass::shown_parts`] has them, after the primary
/// pass (the original's second submission). Hidden joints never draw and never
/// reach the mirror copy.
#[allow(clippy::too_many_arguments)]
pub fn draw_gameplay_scene_with_effects<'a>(
    framebuffer: &mut Framebuffer,
    background: Option<&Image>,
    origin: [i32; 2],
    colour: [u8; 3],
    meshes: &[EntityMesh<'_>],
    shadows: &[Shadow<'a>],
    camera: &Camera,
    lighting: &Lighting,
    mask_layer: Option<&MaskLayer<'_>>,
    effect_layer: Option<&EffectLayer<'_>>,
    mirror_from: usize,
    mirror: Option<&MirrorPass<'_>>,
) {
    draw_gameplay_scene_with_ribbon(
        framebuffer,
        background,
        origin,
        0,
        colour,
        meshes,
        shadows,
        (&[], 0),
        camera,
        lighting,
        mask_layer,
        effect_layer,
        mirror_from,
        mirror,
    );
}

/// [`draw_gameplay_scene_with_effects`] with the Tyrant's slash ribbon, which
/// the update submits to the shared queue before the ground shadows.
#[allow(clippy::too_many_arguments)]
fn draw_gameplay_scene_with_ribbon<'a>(
    framebuffer: &mut Framebuffer,
    background: Option<&Image>,
    origin: [i32; 2],
    torn_line: u8,
    colour: [u8; 3],
    meshes: &[EntityMesh<'_>],
    shadows: &[Shadow<'a>],
    ribbon: (&[[[i32; 3]; 4]], u8),
    camera: &Camera,
    lighting: &Lighting,
    mask_layer: Option<&MaskLayer<'_>>,
    effect_layer: Option<&EffectLayer<'_>>,
    mirror_from: usize,
    mirror: Option<&MirrorPass<'_>>,
) {
    framebuffer.clear();
    if let Some(background) = background {
        framebuffer.draw_background(background, origin, colour);
    }

    let items = gameplay_scene_items(
        meshes,
        shadows,
        ribbon,
        camera,
        lighting,
        mask_layer,
        effect_layer,
        mirror_from,
        mirror,
    );

    let textures: Vec<&Texture8> = meshes.iter().map(|mesh| mesh.texture).collect();
    let effect_pages: Vec<Option<&Image>> = effect_layer
        .map(|layer| layer.pages.to_vec())
        .unwrap_or_default();
    let re2 = lighting.is_re2() || camera.near_clip;
    let (items, over) = split_torn(items, torn_line, mirror_from);
    let draw = |framebuffer: &mut Framebuffer| {
        let mut depth = framebuffer.depth_buffer();
        let mut draw_items = |framebuffer: &mut Framebuffer, items: &[SceneItem<'_>]| {
            framebuffer.draw_scene(
                &textures,
                mask_layer.map(|layer| layer.page),
                &effect_pages,
                items,
                re2.then(|| re2_near_clip(camera.fov) as f32),
                &mut depth,
            );
        };
        draw_items(framebuffer, &items);
        if torn_line != 0 {
            framebuffer.tear(torn_line);
            draw_items(framebuffer, &over);
        }
        recycle_depth(depth);
    };
    // RE2 draws its scene on its 640x480 display: a room's, lit by the room,
    // or a door's, whose camera clips as RE2's does.
    if re2 {
        framebuffer.with_display(draw);
    } else {
        draw(framebuffer);
    }
}

/// A frame's list as `WinMain` draws it when [`torn_rows`] tear it: what
/// `Game_loop` queued, then, over the torn picture, what it left out
/// (`Psp_trans`' masks and `Om_trans`' objects), against the depth the first
/// draw left. Without a torn line the second list is empty.
fn split_torn<'a>(
    items: Vec<SceneItem<'a>>,
    torn_line: u8,
    mirror_from: usize,
) -> (Vec<SceneItem<'a>>, Vec<SceneItem<'a>>) {
    items.into_iter().partition(|item| match item {
        SceneItem::Mask(_) => torn_line == 0,
        SceneItem::Triangle(triangle) => torn_line == 0 || triangle.texture >= mirror_from,
        SceneItem::Shadow(_) | SceneItem::Effect(_) => true,
    })
}

/// A gameplay frame's painter's list: the meshes' triangles, the mirror's
/// copies after them, and the scene sprites, merged far to near
/// ([`scene_order`]). Each triangle keeps the index of its mesh's texture
/// page.
#[allow(clippy::too_many_arguments)]
fn gameplay_scene_items<'a>(
    meshes: &[EntityMesh<'_>],
    shadows: &[Shadow<'a>],
    ribbon: (&[[[i32; 3]; 4]], u8),
    camera: &Camera,
    lighting: &Lighting,
    mask_layer: Option<&MaskLayer<'_>>,
    effect_layer: Option<&EffectLayer<'_>>,
    mirror_from: usize,
    mirror: Option<&MirrorPass<'_>>,
) -> Vec<SceneItem<'a>> {
    let mut triangles = Vec::new();
    for (texture, mesh) in meshes.iter().enumerate() {
        let light = lighting.latched(mesh.light_pos.unwrap_or(root_position(mesh.joints)));
        // The room's own object and item models come first in the list (the
        // original's room pass, which uses its own D3D light setup); every
        // later mesh is an entity and uses the world-space dot.
        // RE2 gives its objects the same world-space dot as its bodies (`Om_trans`).
        let room_object = texture < mirror_from && lighting.lights[0].re2_gain.is_none();
        let camera = &mesh.view_camera(camera);
        for (index, (object, joint)) in mesh.mesh.objects.iter().zip(mesh.joints).enumerate() {
            if !mesh.joint_visible(index) {
                continue;
            }
            if mesh.complex_object == Some(index) {
                collect_complex_pool(object, joint, camera, texture, &mut triangles);
                continue;
            }
            let light = if mesh.per_joint_light {
                lighting.latched(joint.t)
            } else {
                light
            };
            if let Some(screen) = object.screen {
                collect_screen(object, screen, joint, camera, texture, &mut triangles);
                continue;
            }
            let light = mesh.joint_light(index, mesh.primary_light(light));
            let first = triangles.len();
            collect_triangles(
                object,
                joint,
                camera,
                Some(lighting),
                Some(light),
                true,
                texture,
                mesh.tint,
                mesh.joint_colours.get(index).copied(),
                mesh.object_blend_weight(object),
                room_object,
                &mut triangles,
            );
            MarniPart::mark(mesh.marni, index, object, &mut triangles, first);
            if mesh.nearest {
                for triangle in &mut triangles[first..] {
                    triangle.filtered = false;
                }
            }
        }
    }
    // The mirror copy is drawn through the reflected camera and submitted
    // after the primary pass; the stable sort keeps it after the live entity
    // at equal depth. Only the entity meshes reflect: the original's mirror
    // pass re-runs the character joints, never the room's own objects.
    if let Some(mirror) = mirror {
        for (texture, mesh) in meshes.iter().enumerate().skip(mirror_from) {
            let shown = mirror.shown_parts(texture, mesh);
            if shown == 0 {
                continue;
            }
            let mesh = &mirror.seen(texture, mesh);
            let light = lighting.latched(mesh.light_pos.unwrap_or(root_position(mesh.joints)));
            for (index, (object, joint)) in mesh.mesh.objects.iter().zip(mesh.joints).enumerate() {
                if !mesh.joint_visible(index) || index >= 32 || shown & 1 << index == 0 {
                    continue;
                }
                let light = if mesh.per_joint_light {
                    lighting.latched(joint.t)
                } else {
                    light
                };
                let light = mesh.joint_light(index, mesh.fixed_light.unwrap_or(light));
                let first = triangles.len();
                collect_triangles(
                    object,
                    joint,
                    &mirror.camera,
                    Some(lighting),
                    Some(light),
                    mirror.culls(),
                    texture,
                    mesh.tint,
                    mesh.joint_colours.get(index).copied(),
                    mesh.object_blend_weight(object),
                    false,
                    &mut triangles,
                );
                MarniPart::mark(mesh.marni, index, object, &mut triangles, first);
            }
        }
    }
    triangles.sort_by(|a, b| b.depth.total_cmp(&a.depth));

    // The scene sprites in the order the original queues them each frame: the
    // slash ribbon and the ground shadows (`DrawFadeSpr`), the effect
    // billboards (`update_2d_effects`), then the room masks (`DrawRoomSpr`).
    let mut sprites: Vec<SceneItem<'_>> = ribbon_polys(ribbon.0, ribbon.1, camera)
        .into_iter()
        .chain(shadow_polys(shadows, camera))
        .map(SceneItem::Shadow)
        .collect();
    if let Some(layer) = effect_layer {
        sprites.extend(layer.quads.iter().copied().map(SceneItem::Effect));
    }
    if let Some(layer) = mask_layer {
        collect_masks(layer, camera.screen, &mut sprites);
    }
    scene_order(triangles, sprites)
}

/// Merge the far-to-near triangles with the scene sprites into one paint order.
///
/// The original's flush walks the sorted triangles and, before each one, draws
/// every queued sprite whose key is strictly greater than the triangle's mean
/// view Z (a float). So a sprite that ties a triangle, or sits less than a
/// unit nearer than its mean, paints after it, and the sprites keep their
/// queue order among equal keys. For an integer key `k`, `k > depth` exactly
/// when `k > floor(depth)`, so the triangles go first into one stable sort on
/// [`triangle_depth_key`]'s floored key.
fn scene_order<'a>(triangles: Vec<Triangle>, sprites: Vec<SceneItem<'a>>) -> Vec<SceneItem<'a>> {
    let mut items: Vec<SceneItem<'a>> = triangles.into_iter().map(SceneItem::Triangle).collect();
    items.extend(sprites);
    mask::order_far_to_near(&mut items, SceneItem::key);
    items
}

/// The world position a mesh's light is latched from: its root joint's
/// translation, which the entity matrix sets to the entity's own position.
pub(crate) fn root_position(joints: &[anim::Mat4x3]) -> [i32; 3] {
    joints.first().map_or([0; 3], |joint| joint.t)
}

/// Append a layer's active mask sprites to `items`, farthest submission
/// first.
///
/// [`mask::mask_sprite_key`] folds together the shared per-(room, camera) bias
/// record, the room's per-entry overrides and the zero-depth rule (a computed
/// brightness depth of exactly zero sorts at the fixed key 550). `offset` is
/// the frame's screen offset (the shake), which the original adds to every
/// mask sprite's screen position.
fn collect_masks(layer: &MaskLayer<'_>, offset: [i32; 2], items: &mut Vec<SceneItem<'_>>) {
    items.extend(mask_quads(layer, offset).into_iter().map(SceneItem::Mask));
}

/// A layer's active mask sprites in the order they draw at an equal key, the list
/// [`collect_masks`] feeds the painter's sort.
pub(crate) fn mask_quads(layer: &MaskLayer<'_>, offset: [i32; 2]) -> Vec<MaskQuad> {
    if layer.cut.mask_dialect == crate::format::Dialect::Re2 {
        return re2_mask_quads(layer, offset);
    }
    let mut quads = Vec::new();
    for index in mask::mask_submission_order(layer.room, layer.camera, layer.cut.masks.len()) {
        let Some(sprite) = layer.cut.masks.get(index) else {
            continue;
        };
        if !mask::group_active(layer.active, sprite.group) {
            continue;
        }
        let Some(key) = mask::mask_sprite_key(layer.room, layer.camera, index, sprite) else {
            continue;
        };
        quads.push(MaskQuad {
            z: None,
            key,
            uv: (u32::from(sprite.uv.0), u32::from(sprite.uv.1)),
            pos: (sprite.pos.0 + offset[0], sprite.pos.1 + offset[1]),
            size: (u32::from(sprite.size.0), u32::from(sprite.size.1)),
        });
    }
    quads
}

/// [`mask_quads`] for an RE2 cut: [`mask::re2_draw_order`]'s, each at its
/// [`mask::re2_sprite_key`].
fn re2_mask_quads(layer: &MaskLayer<'_>, offset: [i32; 2]) -> Vec<MaskQuad> {
    mask::re2_draw_order(&layer.cut.masks, layer.active)
        .into_iter()
        .map(|sprite| MaskQuad {
            key: mask::re2_sprite_key(sprite, layer.cut.fov),
            uv: (u32::from(sprite.uv.0), u32::from(sprite.uv.1)),
            pos: (sprite.pos.0 + offset[0], sprite.pos.1 + offset[1]),
            size: (u32::from(sprite.size.0), u32::from(sprite.size.1)),
            z: Some(mask::re2_sprite_key(sprite, layer.cut.fov) as i32),
        })
        .collect()
}

/// Every ground shadow's projected commands in `DrawFadeSpr`'s queue order,
/// the items [`collect_shadow`] submits to the painter's sort. RE2
/// (`Kage_work_sort`) has no step from one to the next.
pub(crate) fn shadow_polys<'a>(shadows: &[Shadow<'a>], camera: &Camera) -> Vec<ShadowPoly<'a>> {
    let mut items = Vec::new();
    for (layer, &index) in shadow_order(shadows, camera).iter().enumerate() {
        collect_shadow(&shadows[index], layer as i32, camera, &mut items);
    }
    items
        .into_iter()
        .filter_map(|item| match item {
            SceneItem::Shadow(poly) => Some(poly),
            _ => None,
        })
        .collect()
}

/// `polys` in runs drawn with one key and one page: an RE2 shadow's triangles
/// are polygons of their own.
pub(crate) fn shadow_runs<'a, 'b>(
    polys: &'b [&'b ShadowPoly<'a>],
) -> impl Iterator<Item = &'b [&'b ShadowPoly<'a>]> {
    polys.chunk_by(|a, b| a.key == b.key && std::ptr::eq(a.texture, b.texture))
}

/// The Tyrant's slash ribbon as painter's items: `tyrant_trail_submit`.
///
/// Each quad's corners rotate through the stored camera the way
/// `ProjectEffectSprite` rotates a billboard, clip against view Z 128 around
/// the quad's ring, and project with float divides truncated to whole pixels.
/// The ribbon samples no real page: its colour is the tint byte over 128,
/// red only, at a fixed half alpha ([`RIBBON_PAGE`]). The painter's key is the
/// mean of the unclipped view Zs, held at the near plane so that a clipped
/// quad never sorts behind the room.
pub(crate) fn ribbon_polys(
    quads: &[[[i32; 3]; 4]],
    tint: u8,
    camera: &Camera,
) -> Vec<ShadowPoly<'static>> {
    const RIBBON_NEAR: i32 = 128;
    const RIBBON_LIMIT: i32 = 16000;
    let (matrix, translation) = ref_camera(camera);
    let red = (f32::from(tint) * (1.0 / 128.0)).min(1.0);
    // The queue stores the colour as a truncated byte.
    let red = f32::from((red * 255.0) as u8) * (1.0 / 255.0);
    let focal = camera.fov as f32;
    let page = RIBBON_PAGE.get_or_init(|| Image {
        width: 2,
        height: 2,
        rgba: [255, 255, 255, 128].repeat(4),
    });
    let mut polys = Vec::with_capacity(quads.len());
    for quad in quads {
        let view = quad.map(|corner| {
            let point = [corner[0], corner[1].wrapping_neg(), corner[2]];
            let out: [i32; 3] = std::array::from_fn(|row| {
                let sum = (0..3).fold(0i32, |sum, axis| {
                    sum.wrapping_add((matrix[row][axis] << 2).wrapping_mul(point[axis]))
                });
                sum.wrapping_add((sum >> 31) & 0x3FFF) >> 14
            });
            let depth = match out[2].wrapping_add(translation[2]) {
                0 => 1,
                depth => depth,
            };
            [
                out[0].wrapping_add(translation[0]),
                translation[1].wrapping_sub(out[1]),
                depth,
            ]
        });
        let mut ring: Vec<[i32; 3]> = Vec::with_capacity(5);
        for edge in 0..4 {
            let (a, b) = (view[edge], view[(edge + 1) & 3]);
            let a_in = a[2] >= RIBBON_NEAR;
            if a_in {
                ring.push(a);
            }
            if a_in != (b[2] >= RIBBON_NEAR) {
                let t = ((RIBBON_NEAR - a[2]) << 12) / (b[2] - a[2]);
                ring.push([
                    a[0] + (((b[0] - a[0]) * t) >> 12),
                    a[1] + (((b[1] - a[1]) * t) >> 12),
                    RIBBON_NEAR,
                ]);
            }
        }
        if ring.len() < 3 {
            continue;
        }
        let corner = |k: usize| {
            let [x, y, z] = ring[k];
            let project = |numerator: i32, centre: i32| {
                let pixel = (numerator as f32 * focal / z as f32) as i32 + centre;
                pixel.clamp(-RIBBON_LIMIT, RIBBON_LIMIT) as f32
            };
            let wz = z.min(30000) as f32;
            crate::raster::GlVertex {
                x: project(x, CENTER_X),
                y: project(y, CENTER_Y),
                depth: depth_ndc(wz),
                w: wz,
                u: 0.5,
                v: 0.5,
                color: [red, 0.0, 0.0, 1.0],
            }
        };
        let last = ring.len() - 1;
        let commands: &[[usize; 4]] = if ring.len() > 4 {
            &[[0, 1, 2, 3], [0, 3, 4, 4]]
        } else {
            &[[0, 1, 2, 3]]
        };
        let mut triangles = Vec::with_capacity(4);
        for command in commands {
            let corners = command.map(|k| corner(k.min(last)));
            triangles.push([corners[0], corners[1], corners[2]]);
            triangles.push([corners[0], corners[2], corners[3]]);
        }
        let sum: i64 = view.iter().map(|corner| i64::from(corner[2])).sum();
        polys.push(ShadowPoly {
            key: triangle_depth_key((sum / 4).max(i64::from(RIBBON_NEAR)) as f64),
            queue_key: 0.0,
            triangles,
            texture: page,
        });
    }
    polys
}

/// The white page `tyrant_trail_submit` draws the ribbon with, carrying the
/// material's fixed alpha: `FUN_004865a0`'s 0.5 as the queue's byte.
static RIBBON_PAGE: std::sync::OnceLock<Image> = std::sync::OnceLock::new();

/// `DrawFadeSpr`'s queue order: a selection pass over the shadows' mean
/// entity-corner depths (`RotAverage4`, clamped like the queue's sort key),
/// swapping whole records.
fn shadow_order(shadows: &[Shadow<'_>], camera: &Camera) -> Vec<usize> {
    let keys: Vec<u32> = shadows
        .iter()
        .map(|shadow| {
            let (rotation, t) = shadow_matrix(shadow, 0, camera);
            let (left, right) = (
                shadow.shift[0] - shadow.half_x,
                shadow.shift[0] + shadow.half_x,
            );
            let (back, front) = (
                shadow.shift[1] - shadow.half_z,
                shadow.shift[1] + shadow.half_z,
            );
            let sum: i32 = [(left, front), (right, front), (left, back), (right, back)]
                .iter()
                .map(|&(x, z)| {
                    let r = i32::from(rotation[2][0]) * x + i32::from(rotation[2][2]) * z;
                    (((r + ((r >> 31) & 0xFFF)) >> 12) + t[2]) >> 2
                })
                .sum();
            let depth = ((sum + ((sum >> 31) & 3)) >> 2) as u32;
            if depth > 0xFEF { 0xFF0 } else { depth }
        })
        .collect();
    let mut order: Vec<usize> = (0..shadows.len()).collect();
    for a in 0..order.len() {
        for b in a + 1..order.len() {
            if keys[order[b]] < keys[order[a]] {
                order.swap(a, b);
            }
        }
    }
    order
}

/// The shadow's composed matrix: `CompMatrix(g_RoomCameraData, local)` with
/// `local` the identity yawed by the entity angle and translated to the
/// ground point, lifted by `layer` steps of 2 so queued shadows never share a
/// plane.
fn shadow_matrix(shadow: &Shadow<'_>, layer: i32, camera: &Camera) -> ([[i16; 3]; 3], [i32; 3]) {
    let local = anim::Mat4x3 {
        r: crate::player::rot_matrix_y(shadow.angle),
        t: [shadow.pos[0], shadow.pos[1] + 2 * layer, shadow.pos[2]],
    };
    ref_composed(camera, &local)
}

/// Project and clip one ground shadow into the scene list (`DrawFadeSpr`
/// and `AddFadePoly`).
///
/// The drawn quad spans `+-halfW x +-halfH` from the record's corner 1, in
/// the composed matrix's integer 4.12 arithmetic. It is clipped against view
/// Z 128 along the edge ring 0->1->3->2 and projected with truncating integer
/// divides. A pentagon becomes two four-corner commands, each drawn as the
/// fan (0,1,2) + (0,2,3). The painter's key is the truncating mean of the four
/// *unclipped* corner view Zs.
fn collect_shadow<'a>(
    shadow: &Shadow<'a>,
    layer: i32,
    camera: &Camera,
    items: &mut Vec<SceneItem<'a>>,
) {
    const FADE_NEAR: i32 = 128;
    if shadow.texture.width == 0 || shadow.texture.height == 0 {
        return;
    }
    let half_w = shadow.shift[0] + shadow.half_x;
    let half_h = shadow.shift[1] + shadow.half_z;
    if half_w <= 0 || half_h <= 0 {
        return;
    }
    if camera.centre_only {
        collect_re2_shadow(shadow, [half_w, half_h], camera, items);
        return;
    }
    let (rotation, t) = shadow_matrix(shadow, layer, camera);
    let mut cvx = [0i32; 4];
    let mut cvy = [0i32; 4];
    let mut cvz = [0i32; 4];
    let mut cu = [0i32; 4];
    let mut cv = [0i32; 4];
    for corner in 0..4 {
        let cx = if corner == 0 || corner == 2 {
            -half_w
        } else {
            half_w
        };
        let cz = if corner == 0 || corner == 1 {
            half_h
        } else {
            -half_h
        };
        let rotate = |row: usize| {
            let r = i32::from(rotation[row][0]) * cx + i32::from(rotation[row][2]) * cz;
            ((r + ((r >> 31) & 0xFFF)) >> 12) + t[row]
        };
        cvx[corner] = rotate(0);
        cvy[corner] = rotate(1);
        cvz[corner] = rotate(2);
        cu[corner] = ((cx + half_w) << 12) / (2 * half_w);
        cv[corner] = ((half_h - cz) << 12) / (2 * half_h);
    }

    let edge = [0usize, 1, 3, 2];
    // (x, y, z, u, v) per clipped corner.
    let mut ring: Vec<[i32; 5]> = Vec::with_capacity(5);
    for step in 0..4 {
        let (a, b) = (edge[step], edge[(step + 1) & 3]);
        let (za, zb) = (cvz[a], cvz[b]);
        let a_in = za >= FADE_NEAR;
        if a_in {
            ring.push([cvx[a], cvy[a], za, cu[a], cv[a]]);
        }
        if a_in != (zb >= FADE_NEAR) {
            let t = ((FADE_NEAR - za) << 12) / (zb - za);
            let lerp = |from: i32, to: i32| from + (((to - from) * t) >> 12);
            ring.push([
                lerp(cvx[a], cvx[b]),
                lerp(cvy[a], cvy[b]),
                FADE_NEAR,
                lerp(cu[a], cu[b]),
                lerp(cv[a], cv[b]),
            ]);
        }
    }
    if ring.is_empty() {
        return;
    }

    let focal = camera.fov;
    let lift = shadow.lift;
    let t1 = t[1];
    let color = shadow.tint.map(|byte| f32::from(byte) * (1.0 / 255.0));
    // `DrawFadeSpr` projects about the fixed 160/120 centre: the shadow never
    // follows the screen offset or shake the models and masks do.
    let corner = |k: usize| {
        let [vx, vy, vz, u, v] = ring[k];
        let px = (vx * focal) / vz + CENTER_X;
        let py = ((t1 + lift - (vy - t1)) * focal) / vz + CENTER_Y;
        let wz = f32::from(vz.min(30000) as i16);
        crate::raster::GlVertex {
            x: f32::from(px as i16),
            y: f32::from(py as i16),
            depth: depth_ndc(wz),
            w: wz,
            u: f32::from(u as i16) * (1.0 / 4096.0),
            v: f32::from(v as i16) * (1.0 / 4096.0),
            color: [color[0], color[1], color[2], 1.0],
        }
    };
    let ring: Vec<_> = (0..ring.len()).map(corner).collect();
    let sort_z = (cvz[0] + cvz[1] + cvz[2] + cvz[3]) / 4;
    items.push(SceneItem::Shadow(ShadowPoly {
        key: triangle_depth_key(f64::from(sort_z.max(0))),
        queue_key: 0.0,
        triangles: shadow_fans(&ring),
        texture: shadow.texture,
    }));
}

/// A clipped shadow's two-triangle fans, one for up to four corners and two
/// for the fifth.
fn shadow_fans(ring: &[crate::raster::GlVertex]) -> Vec<[crate::raster::GlVertex; 3]> {
    let commands: &[[usize; 4]] = if ring.len() > 4 {
        &[[0, 1, 2, 3], [0, 3, 4, 4]]
    } else {
        &[[0, 1, 2, 3]]
    };
    let mut triangles = Vec::with_capacity(4);
    for command in commands {
        let quad = command.map(|k| ring[k.min(ring.len() - 1)]);
        triangles.push([quad[0], quad[1], quad[2]]);
        triangles.push([quad[0], quad[2], quad[3]]);
    }
    triangles
}

/// RE2's shadow (`Marni_kage_disp`): a flat grid of nine cells that Marni
/// transforms and projects as it does a model (`TransObjectNgTin3_VinsNins`),
/// in floating point ([`RefProjection`]), about the same centre and with the
/// same near plane. No corner is rounded to a whole pixel, as RE1's are. Each
/// cell maps its own part of the page (`shadow::re2_cells`), and each of its
/// two triangles is an item of its own, as Marni's queue has them.
fn collect_re2_shadow<'a>(
    shadow: &Shadow<'a>,
    [half_w, half_h]: [i32; 2],
    camera: &Camera,
    items: &mut Vec<SceneItem<'a>>,
) {
    let near = re2_near_clip(camera.fov);
    let local = anim::Mat4x3 {
        r: crate::player2::rot_matrix_y(i32::from(shadow.angle)),
        t: shadow.pos,
    };
    let projection = RefProjection::new(camera, &local, DrawSize::Whole);
    let lift = f64::from(shadow.lift);
    let color = shadow.tint.map(|byte| f32::from(byte) * (1.0 / 255.0));
    // The view-space place of a point of the quad, by its parts of the two
    // sides from the page's low corner.
    let place = |along: f64, down: f64| {
        let x = f64::from(half_w) * (2.0 * along - 1.0);
        let z = f64::from(half_h) * (1.0 - 2.0 * down);
        let [x, y, z] = projection.view([x, 0.0, z]);
        [x, y - lift, z]
    };
    // Marni culls its back (`D3DCULL_CCW`, as neither kind's flags have bit
    // 30): a camera under the floor sees none. The view's Y runs up.
    let (corner, along, down) = (place(0.0, 0.0), place(1.0, 0.0), place(0.0, 1.0));
    let [along, down] = [along, down].map(|end| {
        let side: [f64; 3] = std::array::from_fn(|axis| end[axis] - corner[axis]);
        side
    });
    let facing: f64 = (0..3)
        .map(|axis| {
            let (next, last) = ((axis + 1) % 3, (axis + 2) % 3);
            corner[axis] * (along[next] * down[last] - along[last] * down[next])
        })
        .sum();
    if facing >= 0.0 {
        return;
    }
    let vertex = |[vx, vy, vz, u, v]: [f64; 5]| {
        let [x, y] = projection.screen([vx, vy, vz]);
        let w = vz as f32;
        crate::raster::GlVertex {
            x,
            y,
            depth: depth_ndc(w),
            w,
            u: u as f32,
            v: v as f32,
            color: [color[0], color[1], color[2], 1.0],
        }
    };
    let (columns, rows) = (crate::shadow::re2_cells(), crate::shadow::re2_cells());
    let key = triangle_depth_key(place(0.5, 0.5)[2].max(0.0));
    for (row, down) in rows.iter().enumerate() {
        for (column, along) in columns.iter().enumerate() {
            let cell = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(x, y)| {
                let [px, py, pz] = place((column + x) as f64 / 3.0, (row + y) as f64 / 3.0);
                [px, py, pz, along[x], down[y]]
            });
            for corners in [[0, 1, 2], [1, 3, 2]].map(|side| side.map(|index| cell[index])) {
                let mut ring = Vec::with_capacity(4);
                for (index, a) in corners.iter().enumerate() {
                    let b = &corners[(index + 1) % 3];
                    let a_in = a[2] >= near;
                    if a_in {
                        ring.push(vertex(*a));
                    }
                    if a_in != (b[2] >= near) {
                        let t = (near - a[2]) / (b[2] - a[2]);
                        ring.push(vertex(std::array::from_fn(|axis| {
                            a[axis] + (b[axis] - a[axis]) * t
                        })));
                    }
                }
                if ring.is_empty() {
                    continue;
                }
                let sz = corners.map(|corner| marni_sz(near as f32, corner[2] as f32));
                items.push(SceneItem::Shadow(ShadowPoly {
                    key,
                    queue_key: marni_mean_sz(sz),
                    triangles: (2..ring.len())
                        .map(|last| [ring[0], ring[last - 1], ring[last]])
                        .collect(),
                    texture: shadow.texture,
                }));
            }
        }
    }
}

/// A cut camera: a 4.12 view rotation, a world-unit translation and the cut's
/// focal length in pixels.
///
/// `view` maps a world point to the screen's Y-down camera frame with a
/// truncating 4.12 multiply (see `Camera::view_position`); `trans` holds the
/// rotated eye. `roll` is the cut's 12-bit head roll and `screen` the frame's
/// screen-shake offset, both applied at projection time so the view matrix
/// stays the room's own. `from` and `look_at` are the source points the matrix
/// was built from; the mirror pass needs them to rebuild the view from
/// reflected points rather than composing a reflection into the matrix (the
/// game rebuilds the camera from a reflected record and only then flips its X
/// scale).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Camera {
    pub view: [[i32; 3]; 3],
    pub trans: [i32; 3],
    pub fov: i32,
    /// The cut's head-roll angle in 12-bit units, composed into the view.
    /// Every shipped RDT camera stores 0, so the path is synthetic-only.
    pub roll: i32,
    /// The frame's screen-shake offset in pixels, added at projection time.
    pub screen: [i32; 2],
    pub from: [i32; 3],
    pub look_at: [i32; 3],
    /// The camera was reflected about a mirror plane ([`Camera::mirrored`]);
    /// the reference negates this row of `g_RoomCameraData` to match, X's or,
    /// for a plane across Y, Y's.
    pub mirrored: Option<usize>,
    /// Added to the composed view Z of everything drawn through this camera
    /// ([`EntityMesh::view_z_shift`]).
    pub view_z_shift: i32,
    /// Everything drawn through this camera is clipped at RE2's near plane
    /// (`re2_near_clip`), lit or not: an RE2 door's camera. An RE2-lit
    /// draw is clipped whatever its camera.
    pub near_clip: bool,
    /// RE2's screen offset: it is the projection centre alone, a shadow's
    /// too (`Marni::TransMatrix`'s flag `0x400`), where RE1 tilts the models
    /// on top of it and leaves the shadows where they are.
    pub centre_only: bool,
    /// The game's own view matrix, in the Y-up form, and its translation,
    /// for a camera given as those ([`Camera::from_view`]): a model's
    /// projection takes them as they are, where it otherwise rebuilds the
    /// room camera's from `from` and `look_at` (`ref_camera`).
    pub stored: Option<([[i32; 3]; 3], [i32; 3])>,
}

/// `a * b` for two 4.12 rotation matrices, each product truncated toward zero
/// at 12 fractional bits and summed, the game's `MulMatrix0` composition.
fn mul_fixed3(a: &[[i32; 3]; 3], b: &[[i32; 3]; 3]) -> [[i32; 3]; 3] {
    std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            let mut sum = 0i64;
            for k in 0..3 {
                let product = i64::from(a[i][k]) * i64::from(b[k][j]);
                sum += (product + ((product >> 63) & 0xFFF)) >> FIXED_BITS;
            }
            sum as i32
        })
    })
}

/// The GTE-style integer square root of a non-negative length squared,
/// clamped to at least 1 so a degenerate direction never divides by zero.
fn direction_length(squared: i128) -> i64 {
    let clamped = squared.min(i128::from(i32::MAX)) as i32;
    i64::from(crate::sfx::integer_sqrt(clamped)).max(1)
}

/// A 12-bit angle from a sine and cosine numerator pair.
fn angle12(sin_numerator: i64, cos_numerator: i64) -> i32 {
    let radians = (sin_numerator as f64).atan2(cos_numerator as f64);
    ((radians * (2048.0 / std::f64::consts::PI)) as i32) & 0x0FFF
}

impl Camera {
    /// Build the view rotation and translation from a from/to point pair. The
    /// focal length is `fov`; the roll is 0 and the shake offset is zero.
    ///
    /// This is the door animation's `CAM_MATRIX` camera as well as the room
    /// cut camera: the same from/look-at construction the original's
    /// `MatrixToCamera` performs, with the scene's focal length in pixels.
    pub fn from_points(from: [i32; 3], to: [i32; 3], fov: i32) -> Self {
        Self::from_points_rolled(from, to, fov, 0)
    }

    /// [`Camera::from_points`] with the cut's head roll composed into the view.
    ///
    /// The original derives the view's pitch and yaw from the from/to vector,
    /// builds the basis from its 14-bit trig tables and truncates the 4.12
    /// result; the port does the same (`anim::rotation_matrix` with the
    /// GTE-style integer lengths), then composes `rotation_matrix(0, 0, roll)`
    /// into the view and computes the translation with a truncating `>>12`.
    /// Every shipped camera stores roll 0, so the composition is exercised by
    /// synthetic tests only.
    pub fn from_points_rolled(from: [i32; 3], to: [i32; 3], fov: i32, roll: i32) -> Self {
        let dx = i64::from(to[0]) - i64::from(from[0]);
        let dy = i64::from(to[1]) - i64::from(from[1]);
        let dz = i64::from(to[2]) - i64::from(from[2]);
        // The original normalises the horizontal direction with the GTE's
        // integer square root: h = sqrt(dx^2 + dz^2). The pitch is then
        // atan2(dy, h), i.e. sin pitch = dy/len and cos pitch = h/len for the
        // full length len = sqrt(dx^2 + dy^2 + dz^2).
        let h = direction_length(i128::from(dx) * i128::from(dx) + i128::from(dz) * i128::from(dz));
        // The view's rows are rotation_matrix(pitch, yaw, 0):
        //   row 0 = (cos yaw, 0, sin yaw)
        //   row 1 = (-sin pitch sin yaw, cos pitch, sin pitch cos yaw)
        //   row 2 = (-cos pitch sin yaw, -sin pitch, cos pitch cos yaw)
        // with sin yaw = -dx/h and sin pitch = dy/len, the original's basis.
        let yaw = angle12(-dx, dz);
        let pitch = angle12(dy, h);
        let mut view = anim::rotation_matrix(pitch, yaw, 0);
        // The game projects a world point by negating its Y before the camera
        // rotation and using a Y-flipped translation (the world's Y axis grows
        // downwards while the camera basis is built for screen-down Y). Fold
        // that into the stored matrix: negate the Y column, then compute the
        // translation with the flipped rows so the camera's look-at point maps
        // to the screen centre. `project` then stays a plain `120 - vy`.
        view = view.map(|row| [row[0], -row[1], row[2]]);
        if roll != 0 {
            view = mul_fixed3(&anim::rotation_matrix(0, 0, roll), &view);
        }
        let trans = view.map(|row| {
            let sum = i64::from(row[0]) * i64::from(from[0])
                + i64::from(row[1]) * i64::from(from[1])
                + i64::from(row[2]) * i64::from(from[2]);
            // `trans = R * (-from)` with the sum truncated toward zero.
            (-((sum + ((sum >> 63) & 0xFFF)) >> FIXED_BITS)) as i32
        });
        Self {
            view,
            trans,
            fov,
            roll,
            screen: [0, 0],
            from,
            look_at: to,
            mirrored: None,
            view_z_shift: 0,
            near_clip: false,
            centre_only: false,
            stored: None,
        }
    }

    /// A camera of the game's own view matrix and translation, which take a
    /// world point to a view whose Y grows down the screen: `view` has that
    /// row negated (see [`Camera::from_points_rolled`]), and a model is
    /// projected through the matrix itself ([`Camera::stored`]).
    ///
    /// The camera has no eye and no look-at point of its own, so
    /// [`Camera::mirrored`], which reflects those, doesn't keep the matrix.
    pub fn from_view(matrix: [[i32; 3]; 3], trans: [i32; 3], fov: i32) -> Self {
        let y_up = std::array::from_fn(|row| {
            std::array::from_fn(|column| {
                if (row == 1) != (column == 1) {
                    matrix[row][column].wrapping_neg()
                } else {
                    matrix[row][column]
                }
            })
        });
        Self {
            stored: Some((y_up, trans)),
            view: [matrix[0], matrix[1].map(i32::wrapping_neg), matrix[2]],
            trans: [trans[0], trans[1].wrapping_neg(), trans[2]],
            fov,
            roll: 0,
            screen: [0, 0],
            from: [0; 3],
            look_at: [0; 3],
            mirrored: None,
            view_z_shift: 0,
            near_clip: false,
            centre_only: false,
        }
    }

    /// RE 2's `Set_view` (0x502DB0), its rooms' and gallery's camera: the
    /// view from `from` towards `to`, a pitch about X times a yaw about Y.
    ///
    /// Each sine and cosine is a 4.12 quotient by a length from the table
    /// square root (`sca::square_root0`), which rounds down coarsely:
    /// a length of 4900 reads 4884, and the view's rows are that much longer
    /// than a rotation's. Every sum is made in 32 bits and floored at 12
    /// fractional bits, and the matrix keeps the low 16 bits of each, which
    /// the translation is then made from. A view straight up or down has no
    /// yaw.
    pub fn from_set_view(from: [i32; 3], to: [i32; 3], fov: i32) -> Self {
        let [dx, dy, dz]: [i32; 3] = std::array::from_fn(|axis| to[axis].wrapping_sub(from[axis]));
        let square = |value: i32| value.wrapping_mul(value);
        let level = square(dx).wrapping_add(square(dz));
        let length = crate::sca::square_root0(level.wrapping_add(square(dy)));
        let across = crate::sca::square_root0(level);
        let quotient = |value: i32, by: i32| {
            if by == 0 {
                0
            } else {
                i32::from(value.wrapping_mul(0x1000).wrapping_div(by) as i16)
            }
        };
        // `MulMatrix0` and `ApplyMatrixLV`: each sum in 32 bits, floored,
        // and a `MATRIX` holds shorts.
        let dot = |a: [i32; 3], b: [i32; 3]| {
            (0..3).fold(0i32, |sum, k| sum.wrapping_add(a[k].wrapping_mul(b[k]))) >> FIXED_BITS
        };
        let mul = |a: &[[i32; 3]; 3], b: &[[i32; 3]; 3]| -> [[i32; 3]; 3] {
            std::array::from_fn(|i| {
                std::array::from_fn(|j| i32::from(dot(a[i], [b[0][j], b[1][j], b[2][j]]) as i16))
            })
        };
        // A negated sine is a short again: -0x8000 stays as it is.
        let negated = |sin: i32| i32::from(sin.wrapping_neg() as i16);
        let (cos, sin) = (quotient(across, length), quotient(dy, length));
        let mut view = [[0x1000, 0, 0], [0, cos, negated(sin)], [0, sin, cos]];
        if across != 0 {
            let (cos, sin) = (quotient(dz, across), quotient(dx, across));
            view = mul(
                &view,
                &[[cos, 0, negated(sin)], [0, 0x1000, 0], [sin, 0, cos]],
            );
        }
        let trans = view.map(|row| dot(row, from.map(i32::wrapping_neg)));
        Self {
            from,
            look_at: to,
            ..Self::from_view(view, trans, fov)
        }
    }

    /// The camera of an RE 2 room's cut: `Cut_change`'s `Set_view`, whose
    /// matrix everything in the room is drawn through ([`Camera::stored`]).
    /// Its screen offset is the projection centre's alone.
    pub fn from_re2_cut(cut: &Cut) -> Self {
        Self::from_re2_view(cut.pos, cut.look_at, cut.fov)
    }

    /// [`Camera::from_re2_cut`] for a view that is no cut's: a game over's or
    /// a door's own `Set_view`.
    pub fn from_re2_view(from: [i32; 3], to: [i32; 3], fov: i32) -> Self {
        Self {
            centre_only: true,
            ..Self::from_set_view(from, to, fov)
        }
    }

    /// Build the view rotation and translation from the cut's position and
    /// look-at point, composing its roll. The focal length is `cut.fov`.
    pub fn from_cut(cut: &Cut) -> Self {
        Self::from_points_rolled(cut.pos, cut.look_at, cut.fov, cut.roll)
    }

    /// The camera with its matrix's `m[0][0]` negated and nothing else, the
    /// translation kept: RE 2's KEYCONFIG reflection (`FUN_0044db30`), which
    /// isn't a reflection about a plane ([`Camera::mirrored`]). A camera
    /// with no stored matrix takes the one a model's projection rebuilds
    /// from its points (`ref_camera`) as its stored one first, so the
    /// models and the points both see the negation.
    pub fn with_x_scale_negated(mut self) -> Self {
        let (mut view, trans) = self.stored.unwrap_or_else(|| stored_from_points(&self));
        view[0][0] = view[0][0].wrapping_neg();
        self.stored = Some((view, trans));
        self.view[0][0] = self.view[0][0].wrapping_neg();
        self
    }

    /// The camera reflected about a room mirror plane, with the handedness
    /// flip the original applies after rebuilding the view.
    ///
    /// `across` is the coordinate the plane is across, which is folded: 0 for
    /// `X = plane`, 2 for `Z = plane` and, in RE 2 alone, 1 for `Y = plane`;
    /// `plane` is `g_mirrorPlaneCoord`. The view matrix's X scale is negated
    /// to undo the reflection's handedness, or for a plane across Y its Y
    /// scale. The roll and screen offset carry over from the live camera.
    pub fn mirrored(&self, across: usize, plane: i32) -> Camera {
        let fold = plane.wrapping_mul(2);
        let mirror = |mut point: [i32; 3]| {
            point[across] = fold.wrapping_sub(point[across]);
            point
        };
        // RE 2's `Mirror_matrix_set` (`0x4C5720`) runs `Set_view` on the
        // reflected points.
        let mut camera = if self.stored.is_some() {
            Camera {
                centre_only: self.centre_only,
                ..Camera::from_set_view(mirror(self.from), mirror(self.look_at), self.fov)
            }
        } else {
            Camera::from_points_rolled(mirror(self.from), mirror(self.look_at), self.fov, self.roll)
        };
        camera.screen = self.screen;
        let row = usize::from(across == 1);
        camera.view[row] = camera.view[row].map(|entry| -entry);
        camera.trans[row] = -camera.trans[row];
        camera.mirrored = Some(row);
        camera
    }

    /// Project a world-space point to screen pixels with truncating integer
    /// math: `sx = (vx*f)/vz + 160 + shake_x`, `sy = 120 + shake_y - (vy*f)/vz`,
    /// every quotient truncated toward zero.
    ///
    /// `None` when the point is behind or inside the near plane
    /// (`view_z < 2*fov`; the plane itself is accepted).
    pub fn project(&self, world: [i32; 3]) -> Option<[i32; 2]> {
        let [vx, vy, vz] = self.view_position(world);
        let fov = i64::from(self.fov);
        let vz = i64::from(vz);
        if vz <= 0 || vz < 2 * fov {
            return None;
        }
        let sx = i64::from(vx) * fov / vz + i64::from(CENTER_X) + i64::from(self.screen[0]);
        // `vy` is already in the screen-down frame (see `from_cut`).
        let sy = i64::from(CENTER_Y) + i64::from(self.screen[1]) - i64::from(vy) * fov / vz;
        Some([sx as i32, sy as i32])
    }

    /// RE 2's `Sp_matrix`, its Y down the screen: the matrix of a camera that
    /// holds one ([`Camera::stored`]), or what `Set_view` makes of the
    /// camera's points ([`Camera::from_set_view`]), which isn't quite
    /// [`Camera::from_points_rolled`]'s.
    pub(crate) fn set_view(&self) -> crate::player2::Matrix {
        let camera = match self.stored {
            Some(_) => *self,
            None => Self::from_set_view(self.from, self.look_at, self.fov),
        };
        let [right, up, ahead] = camera.view;
        crate::player2::Matrix {
            m: [right, up.map(i32::wrapping_neg), ahead].map(|row| row.map(|entry| entry as i16)),
            t: [
                camera.trans[0],
                camera.trans[1].wrapping_neg(),
                camera.trans[2],
            ],
        }
    }

    /// `RotTransPers` (`0x451190`), which RE2's effects are placed by, of
    /// `point` through `view` ([`Camera::set_view`], or a matrix composed on
    /// it): the centre is added before the truncation, a point at the eye
    /// divides by 1, one behind it is turned over by its negative depth and
    /// drawn all the same, and the place is kept in shorts. Beside it is the
    /// view Z.
    pub(crate) fn rot_trans_pers(
        &self,
        view: &crate::player2::Matrix,
        point: [i32; 3],
    ) -> ([i32; 2], i32) {
        let [vx, vy, vz] = std::array::from_fn(|row| {
            let sum: i32 = (0..3)
                .map(|k| i32::from(view.m[row][k]) * i32::from(point[k] as i16))
                .sum();
            (sum >> 12).wrapping_add(view.t[row])
        });
        let vz = if vz == 0 { 1 } else { vz };
        // `__ftol` of a float the original's `short` then cuts. The product
        // comes before the division, as it does there: the other way round
        // rounds some whole pixels down.
        let place = |v: i32, centre: i32, shake: i32| {
            let from_centre = f64::from(v) * f64::from(self.fov) / f64::from(vz);
            i32::from((from_centre + f64::from(centre)) as i32 as i16) + shake
        };
        let [shake_x, shake_y] = self.screen;
        let place = [place(vx, CENTER_X, shake_x), place(vy, CENTER_Y, shake_y)];
        (place, vz)
    }

    /// [`Camera::project`] without the truncation: the screen position at
    /// sub-pixel precision, for a renderer drawing above 320x240.
    pub fn project_exact(&self, world: [i32; 3]) -> Option<[f32; 2]> {
        let [vx, vy, vz] = self.view_position(world);
        if vz <= 0 || i64::from(vz) < 2 * i64::from(self.fov) {
            return None;
        }
        let scale = self.fov as f32 / vz as f32;
        Some([
            vx as f32 * scale + (CENTER_X + self.screen[0]) as f32,
            (CENTER_Y + self.screen[1]) as f32 - vy as f32 * scale,
        ])
    }

    /// The 4.12 fixed-point view-space position of a world point.
    pub(crate) fn view_position(&self, world: [i32; 3]) -> [i32; 3] {
        std::array::from_fn(|row| {
            let r = self.view[row];
            let sum = i128::from(r[0]) * i128::from(world[0])
                + i128::from(r[1]) * i128::from(world[1])
                + i128::from(r[2]) * i128::from(world[2]);
            clamp_i32((sum >> FIXED_BITS) + i128::from(self.trans[row]))
        })
    }
}

/// The mirror visibility probe.
///
/// `axis_x` selects the plane `X = plane` (else `Z = plane`), `plane` is the
/// plane coordinate and the extents bound the crossing coordinate along the
/// other axis. Returns the crossing coordinate when the camera and the point
/// lie on the same side of the plane and the camera-to-point segment crosses
/// the plane inside the mirror's extent, `None` otherwise.
pub fn mirror_point_visible(
    axis_x: bool,
    plane: i32,
    extent_min: u16,
    extent_max: u16,
    camera: [i32; 3],
    point: [i32; 3],
) -> Option<i32> {
    let plane_coord = |p: [i32; 3]| {
        if axis_x { (p[0], p[2]) } else { (p[2], p[0]) }
    };
    let (point_plane, point_cross) = plane_coord(point);
    let (camera_plane, camera_cross) = plane_coord(camera);

    // The camera and the point must lie on the same side of the plane.
    if ((camera_plane - plane) ^ (point_plane - plane)) & i32::MIN != 0 {
        return None;
    }

    let denominator = point_plane
        .wrapping_sub(plane.wrapping_mul(2))
        .wrapping_add(camera_plane);
    if denominator == 0 {
        return None;
    }
    let product = (point_cross - camera_cross).wrapping_mul(camera_plane.wrapping_sub(plane));
    let crossing = camera_cross.wrapping_add(product / denominator);
    let span = u32::from(extent_max).wrapping_sub(u32::from(extent_min));
    if (crossing as u32).wrapping_sub(u32::from(extent_min)) < span {
        Some(crossing)
    } else {
        None
    }
}

/// One frame's mirror pass: the reflected camera, and what is drawn through
/// it.
#[derive(Debug, Clone, Copy)]
pub struct MirrorPass<'a> {
    /// The reflected camera the reflection is drawn through.
    pub camera: Camera,
    pub shows: MirrorShows<'a>,
}

/// Which parts of the scene's meshes a mirror shows.
#[derive(Debug, Clone, Copy)]
pub enum MirrorShows<'a> {
    /// RE 1's joints, each by its own place.
    Joints(MirrorSpan),
    /// RE 2's parts: its mirror tests a body by the body's place
    /// (`Mirror_trans`).
    Parts {
        /// Those it shows, as bits by the mesh's place in the scene's list.
        shown: &'a [u32],
        /// The meshes that it has parts of elsewhere, by the same place.
        moved: &'a std::collections::BTreeMap<usize, MovedParts>,
        /// Part 0 of the body each mesh is of, by the same place: a tongue or
        /// an added part has its own joints. A mesh without one has its own
        /// first.
        roots: &'a std::collections::BTreeMap<usize, [i32; 3]>,
    },
}

/// A mesh's parts as a mirror has them, where the scene has them elsewhere:
/// its [`EntityMesh::joints`] and [`EntityMesh::hidden_joints`] there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedParts {
    pub joints: Vec<anim::Mat4x3>,
    pub hidden: u32,
}

/// The mirror geometry each of RE 1's joints is tested against.
#[derive(Debug, Clone, Copy)]
pub struct MirrorSpan {
    /// The plane is `X = plane` (else `Z = plane`).
    pub axis_x: bool,
    /// The plane coordinate.
    pub plane: i32,
    /// Extent minimum along the cross axis.
    pub extent_min: u16,
    /// Extent maximum along the cross axis.
    pub extent_max: u16,
    /// The camera's world position (the original tests against the camera
    /// record's eye).
    pub camera_pos: [i32; 3],
}

impl MirrorPass<'_> {
    /// The parts of `mesh`, the scene's `index`th, that this mirror shows.
    pub fn shown_parts(&self, index: usize, mesh: &EntityMesh<'_>) -> u32 {
        match &self.shows {
            MirrorShows::Joints(span) => (mesh.joints.iter().enumerate().take(32))
                .filter(|(_, joint)| span.joint_visible(joint.t))
                .fold(0, |shown, (part, _)| shown | 1 << part),
            MirrorShows::Parts { shown, .. } => shown.get(index).copied().unwrap_or(0),
        }
    }

    /// `mesh`, the scene's `index`th, with its parts as this mirror has them.
    pub fn seen<'a>(&'a self, index: usize, mesh: &EntityMesh<'a>) -> EntityMesh<'a> {
        let moved = match &self.shows {
            MirrorShows::Joints(_) => None,
            MirrorShows::Parts { moved, .. } => moved.get(&index),
        };
        EntityMesh {
            joints: moved.map_or(mesh.joints, |moved| &moved.joints),
            hidden_joints: moved.map_or(mesh.hidden_joints, |moved| moved.hidden),
            // `Mirror_trans` runs `Joint_trans2` again, whose `Set_light`
            // finds the body's part 0 where the first run has just put it.
            light_pos: match &self.shows {
                MirrorShows::Joints(_) => mesh.light_pos,
                MirrorShows::Parts { roots, .. } => {
                    let own = || root_position(mesh.joints);
                    Some(roots.get(&index).copied().unwrap_or_else(own))
                }
            },
            ..*mesh
        }
    }

    /// Whether the reflection's back faces are left out, by the winding the
    /// reflection turns over: RE 2 draws its own copies of the models, whose
    /// polygons `FUN_00446150` turned over. RE 1's reflection is submitted
    /// unculled (the original culls with the flipped scale baked into its
    /// projection).
    pub fn culls(&self) -> bool {
        matches!(self.shows, MirrorShows::Parts { .. })
    }
}

impl MirrorSpan {
    /// Whether a joint at `pos` is visible in this mirror.
    pub fn joint_visible(&self, pos: [i32; 3]) -> bool {
        mirror_point_visible(
            self.axis_x,
            self.plane,
            self.extent_min,
            self.extent_max,
            self.camera_pos,
            pos,
        )
        .is_some()
    }
}

/// The room's ambient colour and its three lights.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lighting {
    pub ambient: [i16; 3],
    pub lights: [Light; 3],
}

impl Lighting {
    /// The room's lighting for its current cut: the cut's own when it has
    /// one (an RE2 camera's LIT record), else the room's.
    pub fn from_room(room: &RoomState) -> Self {
        match room.cuts.get(room.current_cut).and_then(|cut| cut.light) {
            Some(light) => Self {
                ambient: light.ambient,
                lights: light.lights,
            },
            None => Self {
                ambient: room.ambient,
                lights: room.lights,
            },
        }
    }

    /// Whether these are an RE2 camera's lights, which a part's normals meet
    /// in its own space (`re2_vertex_shade`).
    pub fn is_re2(&self) -> bool {
        self.lights[0].re2_gain.is_some()
    }

    /// Latch the room's lights for one entity at `entity_pos`.
    ///
    /// The original samples the lights once per entity and then evaluates each
    /// vertex normal against the latched directions. A point light's falloff is
    /// measured on X and Z only, `radius - sqrt(dx^2 + dz^2)` clamped at zero,
    /// and its colour is attenuated with a truncating integer division. The
    /// light's stored direction points from the light towards the entity; the
    /// latched `direction` is its negation, the direction from the entity
    /// towards the light, so a normal `N` gets `max(0, dot(N, direction))`.
    /// The per-channel colour caps at `0x80` before the `0..255` conversion.
    /// The 12-bit ambient truncates to eight bits with `(value * 255) / 4096`.
    /// An RE2 light goes by `re2_light_source` instead.
    pub fn latched(&self, entity_pos: [i32; 3]) -> EntityLight {
        let ambient = self.ambient.map(|channel| {
            let channel = i32::from(channel).clamp(0, 0x1000);
            f64::from((channel * 255) / 4096)
        });
        let sources = std::array::from_fn(|index| {
            let light = &self.lights[index];
            if let Some(gain) = light.re2_gain {
                return re2_light_source(light, gain, entity_pos);
            }
            let (offset, color) = if light.kind == 0 {
                let offset = [
                    entity_pos[0] - light.pos[0],
                    entity_pos[1] - light.pos[1],
                    entity_pos[2] - light.pos[2],
                ];
                // The original reads the radius as unsigned: 0xFFFF is the
                // widest falloff, and only an exact zero disables the light.
                let radius = i64::from(light.radius);
                let color = if radius == 0 {
                    [0; 3]
                } else {
                    let dx = i64::from(offset[0]);
                    let dz = i64::from(offset[2]);
                    let attenuation = (radius - integer_sqrt(dx * dx + dz * dz)).max(0);
                    light.color.map(|channel| {
                        ((u64::from(channel) * attenuation as u64) / radius as u64) as u8
                    })
                };
                (offset, color)
            } else {
                (light.pos, light.color)
            };
            // The original's normalize clamps a near-zero length to 1.0, then
            // stores the 4.12 fixed-point vector with its Y negated
            // (`FUN_0040ac80`). The colour caps at `0x80` in the same record.
            let length = (f64::from(offset[0]).powi(2)
                + f64::from(offset[1]).powi(2)
                + f64::from(offset[2]).powi(2))
            .sqrt()
            .max(1.0);
            EntityLightSource {
                dir: [
                    (f64::from(offset[0]) / length * 4096.0) as i32,
                    (-f64::from(offset[1]) / length * 4096.0) as i32,
                    (f64::from(offset[2]) / length * 4096.0) as i32,
                ],
                color: color.map(|channel| channel.min(0x80)),
            }
        });
        EntityLight {
            ambient,
            sources,
            full: if self.is_re2() { 0xFF } else { 0x80 },
        }
    }
}

/// `Set_light` (`0x502F00`) and `Set_Light_data` (`0x503070`) for one of a
/// camera's lights, at a body whose part 0 is at `at`: the direction is worked
/// out from the offset in sixteenths of the units, and only then takes the
/// record's gain, and the falloff from [`crate::sca::square_root0`]'s table.
///
/// The original stores `-gain * normal`, and the PC port negates the light
/// matrix's Y column for Direct3D (`0x4463f3`), so the row here is signed as
/// RE1's is, whose negation lights the same side.
fn re2_light_source(light: &Light, gain: u8, at: [i32; 3]) -> EntityLightSource {
    let (offset, color) = if light.kind == 0 {
        let offset: [i32; 3] =
            std::array::from_fn(|axis| at[axis].wrapping_sub(light.pos[axis]) >> 4);
        let square = offset[2]
            .wrapping_mul(offset[2])
            .wrapping_add(offset[0].wrapping_mul(offset[0]));
        let radius = i32::from(light.radius >> 4);
        let reach = radius.wrapping_sub(crate::sca::square_root0(square)).max(0);
        // The original divides by zero for a radius under 16, which no room's
        // light has while it is in use.
        let color = (light.color).map(|channel| {
            (i32::from(channel) * reach)
                .checked_div(radius)
                .unwrap_or(0) as u8
        });
        (offset, color)
    } else {
        (light.pos, light.color)
    };
    let stored = crate::weapon2::vector_normal(offset)
        .map(|axis| i32::from((-(i32::from(gain).wrapping_mul(axis))) as i16));
    EntityLightSource {
        dir: [-stored[0], stored[1], -stored[2]],
        color,
    }
}

/// One entity's latched room lighting: the ambient colour and the three light
/// directions/colours, all in the rasterizer's `0..=255` colour scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EntityLight {
    /// Ambient colour.
    pub ambient: [f64; 3],
    /// The room's three lights, latched at the entity's position.
    pub sources: [EntityLightSource; 3],
    /// What a source's colour byte is at full: `0x80` in RE1, `0xFF` in RE2,
    /// whose light matrix Marni takes as it is (`0x4462E0`).
    pub full: u8,
}

impl EntityLight {
    /// The lit colour a unit of a source's colour byte is worth.
    pub(crate) fn unit(&self) -> f32 {
        255.0 / f32::from(self.full)
    }

    /// The light rows after `MulMatrix0(g_lightMatrix, rotation, &out)` into
    /// a separate output: each light row times `rotation`, the same product
    /// the room-object pass applies per vertex.
    pub fn rotated(mut self, rotation: &[[i32; 3]; 3]) -> Self {
        for source in &mut self.sources {
            source.dir = mul_matrix0(&[source.dir, [0; 3], [0; 3]], rotation)[0];
        }
        self
    }
}

/// One latched light in the reference's stored form: the 4.12 direction
/// `F * normalize(entity - light)` (`FUN_0040ac80`) and its attenuated,
/// `0x80`-capped colour byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntityLightSource {
    pub dir: [i32; 3],
    pub color: [u8; 3],
}

/// A textured polygon in screen pixels, which
/// [`Framebuffer::draw_screen_polygons`] draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenPolygon {
    /// The corners, in the PlayStation's order; only `count` are used.
    pub corners: [[i32; 2]; 4],
    /// Each corner's texel in the page.
    pub uv: [[u8; 2]; 4],
    /// 3 or 4.
    pub count: usize,
    /// The page's CLUT row.
    pub palette_row: usize,
}

/// The ABE (semi-transparency) bit of a primitive's CLUT word.
pub(crate) const ABE_BIT: u16 = 0x8000;

/// Integer square root with truncation, as the original's `SquareRoot0` does.
fn integer_sqrt(value: i64) -> i64 {
    if value <= 0 {
        return 0;
    }
    let mut root = (value as f64).sqrt() as i64;
    while root * root > value {
        root -= 1;
    }
    while (root + 1) * (root + 1) <= value {
        root += 1;
    }
    root
}

/// One projected vertex ready for rasterization, in the reference's GL
/// vertex terms ([`crate::raster::GlVertex`]).
#[derive(Debug, Clone, Copy)]
struct RasterVertex {
    /// Screen position (game pixels, Y down).
    position: [f32; 2],
    /// View-space Z.
    w: f32,
    /// Texture coordinates in texels; the rasterizer normalises them.
    u: f32,
    v: f32,
    /// Vertex colour, `1.0` = the texel as stored.
    shade: [f32; 3],
}

/// Per draw, each page's [`PageFlags`]: which (page, palette row) pairs have
/// an STP knock-out twin, and which RE2 surfaces have keyed texels.
#[derive(Default)]
struct KnockoutTwins {
    twins: Vec<((usize, usize), bool)>,
    keyed: Vec<((usize, MarniPalette, u32), bool)>,
    texels: Vec<((usize, MarniPalette), std::rc::Rc<MarniTexels>)>,
}

/// `key`'s entry in a draw's small cache, made by `make` the first time.
fn cached<K: PartialEq, V: Clone>(cache: &mut Vec<(K, V)>, key: K, make: impl FnOnce() -> V) -> V {
    if let Some((_, value)) = cache.iter().find(|(known, _)| *known == key) {
        return value.clone();
    }
    let value = make();
    cache.push((key, value.clone()));
    value
}

/// What a triangle's page asks of [`Framebuffer::rasterize`].
#[derive(Debug, Clone, Default)]
struct PageFlags {
    /// The blend has a knock-out twin: by the texture in RE1's reference, by
    /// the object in RE2 ([`PacketMix::KnockOut`]).
    twin: bool,
    /// RE2's Direct3D texture has a texel whose alpha isn't full (Marni's
    /// `+0x2c`, `MarniSurface2::Blt`), so `TransObjectNgTin3_VinsNins` queues the
    /// triangle: alpha-blended by the filtered texel's alpha, with no depth
    /// write.
    keyed: bool,
    /// An RE2 model's texels as its Direct3D texture holds them, made once
    /// per draw.
    texels: Option<std::rc::Rc<MarniTexels>>,
}

impl KnockoutTwins {
    /// `triangle`'s page flags.
    fn get(&mut self, texture: &Texture8, triangle: &Triangle) -> PageFlags {
        let ptr = texture.indices.as_ptr() as usize;
        let twin = triangle.blend
            && triangle.flat.is_none()
            && if triangle.view_depth {
                triangle.mix == PacketMix::KnockOut
            } else {
                cached(&mut self.twins, (ptr, triangle.palette_row), || {
                    texture.has_knockout_twin(triangle.palette_row)
                })
            };
        if !triangle.filtered || triangle.flat.is_some() {
            return PageFlags {
                twin,
                ..PageFlags::default()
            };
        }
        let palette = MarniPalette::of(triangle);
        let texels = cached(&mut self.texels, (ptr, palette), || {
            std::rc::Rc::new(MarniTexels::new(texture, palette))
        });
        let surface = marni_surface(triangle, texture);
        let keyed = cached(&mut self.keyed, (ptr, palette, surface.base), || {
            texels.keyed(texture, surface)
        });
        PageFlags {
            twin,
            keyed,
            texels: Some(texels),
        }
    }
}

/// One triangle ready for rasterization.
#[derive(Debug, Clone, Copy)]
struct Triangle {
    raster: [RasterVertex; 3],
    depth: f64,
    /// Painter's key shared with the mask sprites; see [`triangle_depth_key`].
    key: u32,
    /// Index of the mesh's texture page in the frame's texture list.
    texture: usize,
    palette_row: usize,
    /// A solid gouraud colour; `None` samples the texture instead.
    flat: Option<[u8; 3]>,
    /// The packet's semi-transparency bit: rasterize with a per-texel blend
    /// where the sampled CLUT entry carries the STP bit.
    blend: bool,
    /// The record's background blend weight in 256ths. `None` is the M16
    /// per-packet half blend; see [`EntityMesh::blend_weight`].
    blend_weight: Option<u8>,
    /// How a blending texel meets the background (`TmdPrim::mix`); only
    /// [`PacketMix::Weighted`] reads `blend_weight`.
    mix: PacketMix,
    /// Per corner, `PSXObject_Store`'s degenerate-UV nudge: bit 0 adds
    /// `0.003` to the normalised u, bit 1 to v.
    uv_nudge: [u8; 3],
    /// Each pixel's depth is `TmdDepthNdc` of its own view Z
    /// ([`crate::raster::draw_triangle_depth`]): RE2's near-clipped models.
    view_depth: bool,
    /// RE2's Direct3D model: bilinear-filtered at the 640x480 display and
    /// halved ([`sample_marni`]), where the others sample the nearest texel.
    filtered: bool,
    /// The packet's texture page's first column, which picks the Direct3D
    /// texture it samples ([`marni_surface`]).
    page_x: u16,
    /// An RE 2 character's part: its texture's strips and surfaces.
    marni: Option<MarniPart>,
    /// Its place in Marni's alpha queue ([`marni_queue_key`]), taken before
    /// the near clip, so every piece of a clipped triangle sorts as the
    /// whole.
    queue_key: f32,
    /// RE2's `H / 2`, when its depth is Marni's `sz` ([`marni_sz`]); 0 for
    /// the others' linear view Z.
    marni_half: f32,
}

/// A ground shadow's projected commands, ready for rasterization.
#[derive(Debug, Clone)]
pub(crate) struct ShadowPoly<'a> {
    /// Painter's key from [`triangle_depth_key`].
    pub(crate) key: u32,
    /// Its place in Marni's alpha queue ([`marni_mean_sz`]), where RE2's
    /// shadows are drawn, a triangle of the grid at a time.
    pub(crate) queue_key: f32,
    /// The commands' triangles in draw order.
    pub(crate) triangles: Vec<[crate::raster::GlVertex; 3]>,
    /// The baked coverage page this polygon samples.
    pub(crate) texture: &'a Image,
}

/// One mask sprite of a camera's page, ready for rasterization.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MaskQuad {
    /// Painter's key from [`mask::mask_sprite_key`].
    pub(crate) key: u32,
    /// Top-left texel of the sprite in the page bitmap.
    pub(crate) uv: (u32, u32),
    /// Top-left screen pixel.
    pub(crate) pos: (i32, i32),
    /// Sprite size in pixels; equals the sampled region, so sampling is 1:1.
    pub(crate) size: (u32, u32),
    /// RE2's `AddMask` depth: the sprite is depth tested and written there.
    pub(crate) z: Option<i32>,
}

/// One decoded effect billboard, ready for rasterization.
///
/// The page index selects an entry of [`EffectLayer::pages`]; the UV rect is in
/// page texels; `source` is the billboard's unscaled texel size and `size` its
/// projected screen size, so nearest sampling maps the frame across the quad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectQuad {
    /// Painter's key: `(proj_depth >> 4) * 0x40 - scale_y`.
    pub key: u32,
    /// Index into the frame's effect-page list.
    pub page: usize,
    /// `[u, v, pivot_x, pivot_y]` in page texels.
    pub uv: [u8; 4],
    /// Unscaled billboard texel size.
    pub source: [u8; 2],
    /// Top-left screen pixel after the pivot scale.
    pub pos: [i32; 2],
    /// Scaled screen size in pixels.
    pub size: [i32; 2],
    /// A turned quad's corners, top left, top right, bottom left, bottom right
    /// in the texture, instead of `pos` and `size`.
    pub corners: Option<[[i32; 2]; 4]>,
    /// Per-channel tint record multiplier.
    pub tint: [u8; 3],
    /// The texels' weight in 256ths, for a blend and for
    /// [`EffectBlend::Add`]; `0x00` opaque, or added whole.
    pub blend: u8,
    /// `[top, height]` of the texture the original samples, in page rows: a
    /// weapon sheet is its own `256 x height` texture cut from the page at
    /// `top`, so its UVs normalise against that height; anything else samples
    /// the whole page.
    pub sheet: [u16; 2],
    /// How the texels meet the frame.
    pub op: EffectBlend,
    /// `[u, v]` flips: the header word's bits 7 and 6, which rounds of debris
    /// pick at random.
    pub mirror: [bool; 2],
    /// The view Z RE2 hands Marni with the sprite (`Esp_trans_main`'s
    /// `RotTransPers` depth, before its bucket): an opaque one is depth
    /// tested and written in its place, a semi-transparent one goes into
    /// the alpha queue. `None` keeps the painter's order with no depth.
    pub z: Option<i32>,
}

/// How an effect billboard's texels meet the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EffectBlend {
    #[default]
    /// By [`EffectQuad::blend`].
    Normal,
    /// The frame plus the texel: fire.
    Add,
    /// Bilinear-sampled and mixed by the texel's alpha, the way the
    /// original's perspective-triangle path draws a textured quad (the lab
    /// computer's spinning Umbrella-mark wedges).
    Smooth,
}

impl EffectQuad {
    /// `[top, height]` of the Direct3D texture it samples: its weapon sheet,
    /// or the whole page.
    fn texture_rows(&self, page: &Image) -> [u32; 2] {
        let [top, height] = self.sheet.map(u32::from);
        [top, height.clamp(1, page.height.saturating_sub(top).max(1))]
    }

    /// Whether `TransSprPoly` blends it, and so queues it: a semi-transparent
    /// mode (`0x1002D` with its `DWORD_00524e24` bits).
    pub(crate) fn semi_transparent(&self) -> bool {
        self.op == EffectBlend::Add || (self.op == EffectBlend::Normal && self.blend != 0)
    }

    /// `SubmitEffectSprite`'s vertex colour and alpha: the tint is scaled by
    /// 0x80 and `g_ColorScaleFactor / 255` and truncated to a byte, and the
    /// blend level becomes `blend / 256` (opaque when zero), truncated to a
    /// byte.
    pub(crate) fn colour(&self) -> ([f32; 3], f32) {
        let tint_scale = (2.0f32 / 255.0) * (1.0f32 / 255.0);
        let color = self.tint.map(|channel| {
            let value = (f32::from(channel) * 128.0 * tint_scale * 255.0) as i32;
            value.clamp(0, 255) as f32 / 255.0
        });
        let level = f32::from(self.blend) * 0.003_906_25;
        let level = if level == 0.0 { 1.0 } else { level };
        let alpha = ((level * 255.0) as i32).clamp(0, 255) as f32 / 255.0;
        (color, alpha)
    }
}

/// The effect pages of one frame plus the billboards that sample them.
///
/// `pages` holds the four base texture pages followed by the variant CLUT-row
/// pages (`4 + page * 3 + (row - 1)`); [`EffectQuad::page`] indexes it.
#[derive(Debug, Clone, Copy)]
pub struct EffectLayer<'a> {
    /// Decoded effect texture pages; a missing entry is a page this room does
    /// not have art for.
    pub pages: &'a [Option<&'a Image>],
    /// The named HD composite of each page, indexed like `pages`; a missing
    /// entry leaves the GPU renderer to the page's content hash
    /// ([`crate::effects::hd`]). The software renderer ignores it.
    pub hd: &'a [Option<&'a crate::hires::Replacement>],
    /// This frame's live billboards, in pool submission order.
    pub quads: &'a [EffectQuad],
}

/// One item of a frame's painter's list.
enum SceneItem<'a> {
    Shadow(ShadowPoly<'a>),
    Mask(MaskQuad),
    Triangle(Triangle),
    Effect(EffectQuad),
}

impl SceneItem<'_> {
    /// The item's far-to-near key; larger keys are farther away.
    fn key(&self) -> u32 {
        match self {
            SceneItem::Shadow(poly) => poly.key,
            SceneItem::Mask(quad) => quad.key,
            SceneItem::Triangle(triangle) => triangle.key,
            SceneItem::Effect(quad) => quad.key,
        }
    }
}

/// The painter's key of one player triangle: its mean view-space Z.
///
/// The key needs no scaling to sit next to [`mask::mask_sprite_key`]: the
/// original submits an overlay at `fade << 4` and a triangle enters the same
/// ordering table at `mean_z >> 4`, which is exactly the port's
/// `OT index * 16` depth-sort scale. This engine sorts on integer keys, so the
/// mean is floored: a sprite's integer key is greater than the mean exactly
/// when it is greater than the floor, which is the comparison
/// [`scene_order`] needs. Negative depths cannot reach here (the near plane
/// drops them), but clamp anyway so a key can never wrap.
fn triangle_depth_key(depth: f64) -> u32 {
    if depth <= 0.0 {
        0
    } else {
        depth.floor() as u32
    }
}

/// Project and shade one TMD object into `triangles`.
///
/// `lighting` selects the gameplay path (room lights, the primitive's own
/// palette row and paged UVs); `None` is the full-bright door path (white
/// shade, palette row 0, direct UVs). `light` is the entity's latched lights,
/// evaluated per packet normal. `cull` drops back-facing packets. `texture` is
/// the page index every emitted triangle samples. `tint` is the per-channel
/// RGB multiplier applied when the triangle is shaded.
///
/// The original decides the near-plane and backface tests once per *packet*,
/// so a quad never loses only one of its halves; RE 1's parser carries the quad's
/// four vertex indices in [`TmdPrim::quad`] so this can test all of them.
/// RE2's lighting draws as RE2's Direct3D path does instead: no packet is
/// dropped near the eye, and each triangle is clipped where its view Z falls
/// below `fov / 2` ([`clip_triangle_near`]).
#[allow(clippy::too_many_arguments)]
fn collect_triangles(
    object: &TmdObject,
    joint: &anim::Mat4x3,
    camera: &Camera,
    lighting: Option<&Lighting>,
    light: Option<EntityLight>,
    cull: bool,
    texture: usize,
    tint: [u8; 3],
    colour: Option<[u8; 3]>,
    blend_weight: Option<u8>,
    room_object: bool,
    triangles: &mut Vec<Triangle>,
) {
    collect_triangles_with(
        object,
        joint,
        camera,
        lighting,
        light,
        cull,
        texture,
        tint,
        colour,
        blend_weight,
        room_object,
        None,
        triangles,
    );
}

/// [`collect_triangles`], RE 2's lit corners taken by the gallery's
/// lighting when `gallery` gives its modulate ([`CharacterShade::Lit`]).
#[allow(clippy::too_many_arguments)]
fn collect_triangles_with(
    object: &TmdObject,
    joint: &anim::Mat4x3,
    camera: &Camera,
    lighting: Option<&Lighting>,
    light: Option<EntityLight>,
    cull: bool,
    texture: usize,
    tint: [u8; 3],
    colour: Option<[u8; 3]>,
    blend_weight: Option<u8>,
    room_object: bool,
    gallery: Option<u8>,
    triangles: &mut Vec<Triangle>,
) {
    // A `JointSetColorTint` colour turns the reference's unlit path on: the
    // colour (1/128 scale) replaces the lighting outright. All-zero is a real
    // black tint (TmdRenderer's unlit path reads it unconditionally).
    let colour = colour.filter(|colour| *colour != NO_JOINT_COLOUR);
    // The reference transforms and projects every vertex in floating point
    // through `camera * joint` (see [`RefProjection`]). The vertex buffer
    // holds `(x, -y, z)`; the raw-Y form skips the negation, and its pool is
    // built lazily so the common path pays nothing.
    let projection = RefProjection::new(camera, joint, object.size);
    // A view that reflects (a negative determinant, as KEYCONFIG's
    // `m[0][0]`-negated one) turns every face's winding on the screen, so a
    // front face is one that seems to face away.
    let reflected = cull && view_reflects(camera);
    // RE2's models go to Direct3D as pretransformed vertices with nothing
    // culled on the CPU: the device clips each triangle at `sz = 0`
    // ([`re2_near_clip`]).
    let re2_near = (camera.near_clip || lighting.is_some_and(Lighting::is_re2))
        .then(|| re2_near_clip(camera.fov));
    let project_pool = |sign: f64| -> Vec<Option<ViewCorner>> {
        object
            .vertices
            .iter()
            .map(|vertex| {
                let vertex = [
                    f64::from(vertex[0]),
                    sign * f64::from(vertex[1]),
                    f64::from(vertex[2]),
                ];
                match re2_near {
                    Some(_) => projection.view_corner(vertex),
                    None => projection
                        .project(vertex)
                        .map(|(position, depth)| ViewCorner {
                            view: [0.0; 3],
                            position,
                            depth,
                        }),
                }
            })
            .collect()
    };
    let vertices = project_pool(-1.0);
    let mut raw_vertices: Option<Vec<Option<ViewCorner>>> = None;
    // The reference lights the normal through the object's draw matrix and
    // the light rows through `g_RoomCameraData`. An RE 2 part, the only kind
    // with a size, is lit by its joint alone.
    let light_camera = ref_camera(camera).0;
    let normal_matrix = projection.rotation.map(|row| row.map(|entry| entry as f32));

    for prim in &object.prims {
        let pool = if prim.raw_y {
            raw_vertices.get_or_insert_with(|| project_pool(1.0))
        } else {
            &vertices
        };
        let corner = |index: u16| pool.get(usize::from(index)).copied().flatten();
        // The whole packet is dropped when any corner is inside the near
        // plane, and culled on its first three corners in index order - for a
        // quad, its first fan triangle - so a quad never loses only one half.
        let packet = match prim.quad {
            Some(quad) => {
                if quad.iter().any(|&index| corner(index).is_none()) {
                    continue;
                }
                [quad[0], quad[1], quad[3]]
            }
            None => prim.vertices,
        };
        let (Some(first), Some(second), Some(third)) =
            (corner(packet[0]), corner(packet[1]), corner(packet[2]))
        else {
            continue;
        };
        if cull && packet_faces_camera([first, second, third], re2_near.is_some()) == reflected {
            continue;
        }
        let (Some(corner0), Some(corner1), Some(corner2)) = (
            corner(prim.vertices[0]),
            corner(prim.vertices[1]),
            corner(prim.vertices[2]),
        ) else {
            continue;
        };
        let (position0, depth0) = (corner0.position, corner0.depth);
        let (position1, depth1) = (corner1.position, corner1.depth);
        let (position2, depth2) = (corner2.position, corner2.depth);

        // The packet's CLUT word carries the ABE bit; a packet with it blends
        // and is drawn full-bright, so the room lights do not apply. The TIM
        // decoder keeps each palette entry's STP flag for the per-texel blend.
        // A record with a blend weight is the reference's transparent TMD:
        // every primitive blends at the record weight (none at weight 0) and
        // draws full-bright.
        let blend = match blend_weight {
            Some(weight) => weight != 0,
            None => prim.blend || prim.clut & ABE_BIT != 0,
        };
        // An additive packet stays lit, and so does any of RE2's, a door's
        // included: Marni leaves the lights out by the packet's bit 31 alone
        // (0x407690), which the mesh's own light stands for, whatever its
        // blend.
        let full_bright =
            blend_weight.is_some() || (blend && prim.mix != PacketMix::Add && re2_near.is_none());
        let (page_x, page_y, palette_row) = match lighting {
            Some(_) => (
                f64::from(u32::from(prim.tsb & 0xF) * 128),
                f64::from(u32::from((prim.tsb >> 4) & 1) * 256),
                usize::from(((prim.clut >> 6) & 0x01FF).saturating_sub(480)),
            ),
            // The door TIM is a single 128x256 page with one CLUT row and its
            // UVs are direct, so neither the primitive's page bits nor its
            // VRAM CLUT word offset the lookup.
            None => (0.0, 0.0, 0),
        };

        // Corner normals. `tmd::parse` already pointed every missing corner
        // (a flat packet's corners 1 and 2, a zero-length normal) at its
        // kind's first normal, the one the original substitutes; a zero
        // normal that remains lights at the ambient level.
        let corner_normals = [
            object.normals.get(usize::from(prim.normals[0])).copied(),
            object.normals.get(usize::from(prim.normals[1])).copied(),
            object.normals.get(usize::from(prim.normals[2])).copied(),
        ];

        // An untextured packet's colour word is a per-corner vertex colour in
        // the original's 1/1024 scale; the sampled flat colour is white and the
        // shade carries the packet colour.
        let vertex_scale = prim
            .flat_color
            .map(|colour| colour.map(|channel| f64::from(channel) / 1024.0));

        let corners = [
            (position0, depth0, &prim.uv[0], corner_normals[0]),
            (position1, depth1, &prim.uv[1], corner_normals[1]),
            (position2, depth2, &prim.uv[2], corner_normals[2]),
        ];
        let raster: [RasterVertex; 3] = std::array::from_fn(|corner| {
            let (position, depth, uv, normal) = corners[corner];
            // A `JointSetColorTint` colour replaces the lighting outright, so
            // it is tested before the lighting arms.
            let shade = match colour {
                Some(colour) => colour.map(|channel| f64::from(channel) / 128.0 * CHANNEL_MAX),
                None => match (lighting, light) {
                    // The gameplay path evaluates each corner normal against
                    // the latched light directions, clamps the accumulated
                    // light, then folds in the vertex colour and the mesh tint.
                    (Some(lighting), Some(light)) if !full_bright => {
                        let mut shade = match normal {
                            Some(normal) if lighting.is_re2() => {
                                re2_vertex_shade(&joint.r, normal, &light)
                            }
                            Some(normal) => reference_vertex_shade(
                                &light_camera,
                                &normal_matrix,
                                normal,
                                &light,
                                room_object.then_some(&joint.r),
                            ),
                            None => light.ambient,
                        };
                        for (channel, &scale) in shade.iter_mut().zip(&tint) {
                            // Marni keeps the lit channel as a byte, and
                            // its product with the part's colour as another.
                            *channel = if re2_near.is_some() {
                                let lit = channel.clamp(0.0, CHANNEL_MAX) as u32;
                                f64::from(lit * u32::from(scale) / 255)
                            } else {
                                channel.min(CHANNEL_MAX) * f64::from(scale) / CHANNEL_MAX
                            };
                        }
                        if let Some(scale) = vertex_scale {
                            for (channel, &scale) in shade.iter_mut().zip(&scale) {
                                *channel *= scale;
                            }
                        }
                        if let Some(modulate) = gallery {
                            // The lit channel as a byte, then `* m / 255`.
                            for channel in &mut shade {
                                let lit = channel.clamp(0.0, CHANNEL_MAX) as u32;
                                *channel = f64::from(lit * u32::from(modulate) / 255);
                            }
                        }
                        shade
                    }
                    // A blended packet on a lit mesh and every door/item
                    // polygon are full-bright: the mesh tint alone.
                    (Some(_), _) => tint.map(f64::from),
                    (None, _) => [CHANNEL_MAX; 3],
                },
            };
            RasterVertex {
                position,
                w: depth,
                u: (f64::from(uv[0]) + page_x) as f32,
                v: (f64::from(uv[1]) + page_y) as f32,
                shade: shade.map(|channel| (channel / CHANNEL_MAX) as f32),
            }
        });

        // The sort key is the mean view Z, stored as a float.
        let depth = f64::from(
            ((f64::from(depth0) + f64::from(depth1) + f64::from(depth2)) * f64::from(1.0f32 / 3.0))
                as f32,
        );
        let marni_half = re2_near.map_or(0.0, |near| near as f32);
        let queue_key = marni_queue_key(&raster, marni_half);
        let triangle = Triangle {
            raster,
            depth,
            key: triangle_depth_key(depth),
            texture,
            palette_row,
            // An untextured packet paints its per-corner colour through the
            // shade; the sampled colour is white.
            flat: prim.flat_color.map(|_| [255, 255, 255]),
            blend,
            blend_weight,
            mix: if blend { prim.mix } else { PacketMix::Weighted },
            uv_nudge: prim.uv_nudge,
            view_depth: re2_near.is_some(),
            filtered: re2_near.is_some(),
            page_x: page_x as u16,
            marni: None,
            queue_key,
            marni_half,
        };
        match re2_near {
            Some(near) => clip_triangle_near(
                triangle,
                [corner0.view, corner1.view, corner2.view],
                near,
                &projection,
                triangles,
            ),
            None => triangles.push(triangle),
        }
    }
}

/// A quad flat to the screen ([`flat_quad`]): its corners in the object they
/// were given in, and its two triangles, each with its face to the camera.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlatQuad {
    pub corners: [[i16; 3]; 4],
    pub fans: [[usize; 3]; 2],
}

/// `Mizu_sub0` (`0x43E4C0`): the quad of the screen that stands for one of an
/// object's, whose `corners` are as in its triangles `(0, 1, 2)` and
/// `(1, 3, 2)`. Each corner is projected to a whole pixel of the 320 by 240
/// screen (`Calc_prj`, `0x4335A0`, which chops), the last one put under the
/// third if the quad is `narrow`, and all four take the mean of their view
/// Zs, so that the quad's texels step evenly and a mask is in front of all of
/// it or none (`0x40BCF0`). Those are places in the view again here, and in
/// the object. None if one of them is out of the object's reach.
pub fn flat_quad(
    camera: &Camera,
    joint: &anim::Mat4x3,
    corners: [[i16; 3]; 4],
    narrow: bool,
) -> Option<FlatQuad> {
    let projection = RefProjection::new(camera, joint, DrawSize::Whole);
    let mut on_screen = [[0.0; 2]; 4];
    let mut depth = 0;
    for (at, [x, y, z]) in on_screen.iter_mut().zip(corners) {
        let view = projection.view([f64::from(x), -f64::from(y), f64::from(z)]);
        let iz = projection.focal / if view[2] == 0.0 { 1.0 } else { view[2] };
        *at = [
            (f64::from(CENTER_X) + view[0] * iz).trunc(),
            (f64::from(CENTER_Y) - view[1] * iz).trunc(),
        ];
        depth += i32::from(view[2] as i16);
    }
    if narrow {
        on_screen[3][0] = on_screen[2][0];
    }
    let depth = f64::from(depth / 4);
    let fans = [[0, 1, 2], [1, 3, 2]].map(|[a, b, c]: [usize; 3]| {
        let [[x0, y0], [x1, y1], [x2, y2]] = [a, b, c].map(|corner| on_screen[corner]);
        let area = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0);
        if faces_camera(area) {
            [a, b, c]
        } else {
            [b, a, c]
        }
    });
    let [a, b, c] = projection.rotation;
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let columns = [cross(b, c), cross(c, a), cross(a, b)];
    let scale = a[0] * columns[0][0] + a[1] * columns[0][1] + a[2] * columns[0][2];
    let mut placed = [[0; 3]; 4];
    for (corner, [x, y]) in placed.iter_mut().zip(on_screen) {
        let view = [
            (x - f64::from(CENTER_X)) * depth / projection.focal,
            (f64::from(CENTER_Y) - y) * depth / projection.focal,
            depth,
        ];
        let view: [f64; 3] = std::array::from_fn(|axis| view[axis] - projection.translation[axis]);
        for (axis, (place, sign)) in corner.iter_mut().zip([1.0, -1.0, 1.0]).enumerate() {
            let sum: f64 = (0..3).map(|row| columns[row][axis] * view[row]).sum();
            let at = (sign * sum / scale).round();
            *place = (at.abs() < 32768.0).then_some(at as i16)?;
        }
    }
    Some(FlatQuad {
        corners: placed,
        fans,
    })
}

/// A packet corner through [`RefProjection`]: the view-space point (kept for
/// RE2's near clip, zero otherwise), the screen position and the view Z.
#[derive(Debug, Clone, Copy)]
struct ViewCorner {
    view: [f64; 3],
    position: [f32; 2],
    depth: f32,
}

/// RE2's near plane: `Marni::TransObjectNgTin3_VinsNins` hands Direct3D each
/// vertex's `sz = 1 - (H / 2) / z` (`H / 2` an integer halving), so the
/// device clips a triangle where its view Z falls below `H / 2`.
pub(crate) fn re2_near_clip(fov: i32) -> f64 {
    f64::from(fov / 2)
}

/// Whether a packet's first three corners face the camera. The screen
/// winding decides, as before, while all three are in front of the eye; a
/// corner at or behind it (only RE2's near clip keeps those) has no screen
/// position, so the triangle's facing in view space decides, which is the
/// same test where the winding is defined.
/// Whether `camera`'s matrix reflects, which turns the screen's winding.
fn view_reflects(camera: &Camera) -> bool {
    let (m, _) = ref_camera(camera);
    let m = m.map(|row| row.map(i64::from));
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    det < 0
}

fn packet_faces_camera(corners: [ViewCorner; 3], re2: bool) -> bool {
    if !re2 || corners.iter().all(|corner| corner.view[2] > 0.0) {
        let [[x0, y0], [x1, y1], [x2, y2]] = corners.map(|corner| corner.position.map(f64::from));
        return faces_camera((x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0));
    }
    let [a, b, c] = corners.map(|corner| corner.view);
    // The screen flips view Y, so a front face's view-space triple product
    // is negative.
    let cross = [
        b[1] * c[2] - b[2] * c[1],
        b[2] * c[0] - b[0] * c[2],
        b[0] * c[1] - b[1] * c[0],
    ];
    faces_camera(-(a[0] * cross[0] + a[1] * cross[1] + a[2] * cross[2]))
}

/// The device's clip of one RE2 triangle at view Z `near` (`sz = 0`): a
/// triangle wholly in front is kept as it is and one wholly behind goes; one
/// across the plane is cut along it, each new corner's place, texture and
/// shade taken where the cut crosses its edge in view space (the clip is in
/// homogeneous space, so the attributes stay perspective-correct), and the
/// polygon left drawn as a fan.
fn clip_triangle_near(
    triangle: Triangle,
    view: [[f64; 3]; 3],
    near: f64,
    projection: &RefProjection,
    triangles: &mut Vec<Triangle>,
) {
    let inside = view.map(|point| point[2] >= near);
    if inside.iter().all(|&inside| inside) {
        triangles.push(triangle);
        return;
    }
    let mut polygon: Vec<(RasterVertex, u8)> = Vec::with_capacity(4);
    for edge in 0..3 {
        let next = (edge + 1) % 3;
        if inside[edge] {
            polygon.push((triangle.raster[edge], triangle.uv_nudge[edge]));
        }
        if inside[edge] != inside[next] {
            let (a, b) = (view[edge], view[next]);
            let t = (near - a[2]) / (b[2] - a[2]);
            let point: [f64; 3] = std::array::from_fn(|axis| a[axis] + (b[axis] - a[axis]) * t);
            let (from, to) = (triangle.raster[edge], triangle.raster[next]);
            let lerp = |a: f32, b: f32| (f64::from(a) + (f64::from(b) - f64::from(a)) * t) as f32;
            polygon.push((
                RasterVertex {
                    position: projection.screen([point[0], point[1], near]),
                    w: near as f32,
                    u: lerp(from.u, to.u),
                    v: lerp(from.v, to.v),
                    shade: std::array::from_fn(|channel| {
                        lerp(from.shade[channel], to.shade[channel])
                    }),
                },
                0,
            ));
        }
    }
    for fan in 1..polygon.len().saturating_sub(1) {
        let corners = [polygon[0], polygon[fan], polygon[fan + 1]];
        triangles.push(Triangle {
            raster: corners.map(|(vertex, _)| vertex),
            uv_nudge: corners.map(|(_, nudge)| nudge),
            ..triangle
        });
    }
}

/// `Om_disp`'s sprite packet for an RE 2 monitor's screen
/// ([`crate::col_chg2::Screen`]): its corners go through `RotTransPers4`, whose
/// mean depth, a quarter of the view Z in whole units, is the packet's one.
/// Direct3D clips it whole, before the near plane.
fn collect_screen(
    object: &TmdObject,
    screen: crate::col_chg2::Screen,
    joint: &anim::Mat4x3,
    camera: &Camera,
    texture: usize,
    triangles: &mut Vec<Triangle>,
) {
    use crate::col_chg2::{OFF_LEVEL, Picture};
    let model = crate::player2::Matrix {
        m: crate::player2::flip_y(joint.r).map(|row| row.map(|entry| entry as i16)),
        t: joint.t,
    };
    let view = camera.set_view().comp(&model);
    let mut corners = [([0; 2], 0); 4];
    for (corner, &vertex) in corners.iter_mut().zip(&screen.corners) {
        let Some(&at) = object.vertices.get(usize::from(vertex)) else {
            return;
        };
        *corner = camera.rot_trans_pers(&view, at.map(i32::from));
    }
    let depth = corners.iter().map(|(_, z)| z >> 2).sum::<i32>() / 4;
    let depth = f32::from((depth as i16).wrapping_mul(4));
    let marni_half = re2_near_clip(camera.fov) as f32;
    if depth < marni_half {
        return;
    }
    // One that is off shows its last picture, dimmed.
    let Some((row, uv)) = screen.last else {
        return;
    };
    let level = match screen.picture {
        Picture::Off => f32::from(OFF_LEVEL) / 255.0,
        Picture::Cut { .. } => 1.0,
    };
    let raster = [0, 1, 2, 3].map(|corner: usize| {
        let uv = uv[usize::from(screen.corners[corner]) & 3];
        RasterVertex {
            position: corners[corner].0.map(|at| at as f32),
            w: depth,
            u: f32::from(uv[0]),
            v: f32::from(uv[1]),
            shade: [level; 3],
        }
    });
    for corners in [[0, 1, 2], [1, 3, 2]] {
        let raster = corners.map(|corner: usize| raster[corner]);
        triangles.push(Triangle {
            raster,
            depth: f64::from(depth),
            key: triangle_depth_key(f64::from(depth)),
            texture,
            palette_row: usize::from(row),
            flat: None,
            blend: screen.half,
            blend_weight: None,
            mix: PacketMix::Weighted,
            uv_nudge: [0; 3],
            view_depth: true,
            filtered: false,
            page_x: 0,
            marni: None,
            queue_key: marni_queue_key(&raster, marni_half),
            marni_half,
        });
    }
}

/// Project one object the way the reference's complex pool draws it.
///
/// `ComplexTmdObjectSetup` turns every textured triangle packet of the object
/// into its own double-sided, unlit object (vertex colour 1.0), keyed by the
/// view Z of its vertex centroid (`ApplyMatrixSV`). `FUN_00486df0` then
/// selection-sorts the keys near to far and writes each object the raw GTE
/// matrix - no `FUN_00486190` shake tilt - with its view Z pushed back by its
/// sorted rank, so the `i`-th nearest triangle projects through `t[2] + i`.
fn collect_complex_pool(
    object: &TmdObject,
    joint: &anim::Mat4x3,
    camera: &Camera,
    texture: usize,
    triangles: &mut Vec<Triangle>,
) {
    let (rotation, _) = ref_composed(camera, joint);
    let rotation = rotation.map(|row| row.map(i32::from));
    let prims: Vec<&crate::model::TmdPrim> = object
        .prims
        .iter()
        .filter(|prim| prim.textured && prim.quad.is_none() && !prim.raw_y)
        .collect();
    let mut keys: Vec<i32> = prims
        .iter()
        .map(|prim| {
            let positions = prim.vertices.map(|index| {
                object
                    .vertices
                    .get(usize::from(index))
                    .copied()
                    .unwrap_or_default()
            });
            // `(short)(a + b + c) / 3` per axis.
            let centroid: [i32; 3] = std::array::from_fn(|axis| {
                let sum: i32 = positions.iter().map(|p| i32::from(p[axis])).sum();
                i32::from(sum as i16) / 3
            });
            apply_matrix_sv(&rotation, centroid)[2] as i16 as i32
        })
        .collect();
    let mut ids: Vec<usize> = (0..prims.len()).collect();
    // The original's selection sort, verbatim (it is not stable).
    for i in 0..prims.len().saturating_sub(1) {
        for j in i..prims.len() {
            if keys[j] < keys[i] {
                keys.swap(i, j);
                ids.swap(i, j);
            }
        }
    }
    for (rank, &id) in ids.iter().enumerate() {
        let prim = prims[id];
        let projection = RefProjection::new_complex(camera, joint, rank);
        let corner = |index: u16| {
            object.vertices.get(usize::from(index)).and_then(|vertex| {
                projection.project([
                    f64::from(vertex[0]),
                    -f64::from(vertex[1]),
                    f64::from(vertex[2]),
                ])
            })
        };
        let (Some(first), Some(second), Some(third)) = (
            corner(prim.vertices[0]),
            corner(prim.vertices[1]),
            corner(prim.vertices[2]),
        ) else {
            continue;
        };
        let [x0, y0] = first.0.map(f64::from);
        let [x1, y1] = second.0.map(f64::from);
        let [x2, y2] = third.0.map(f64::from);
        // Both windings are listed, so exactly one survives the backface
        // test unless the triangle is edge-on.
        let area = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0);
        if area == 0.0 || area.is_nan() {
            continue;
        }
        let order = if faces_camera(area) {
            [0, 1, 2]
        } else {
            [0, 2, 1]
        };
        let corners = [first, second, third];
        let page_x = f64::from(u32::from(prim.tsb & 0xF) * 128);
        let page_y = f64::from(u32::from((prim.tsb >> 4) & 1) * 256);
        let raster: [RasterVertex; 3] = order.map(|corner| {
            let (position, depth) = corners[corner];
            let uv = prim.uv[corner];
            RasterVertex {
                position,
                w: depth,
                u: (f64::from(uv[0]) + page_x) as f32,
                v: (f64::from(uv[1]) + page_y) as f32,
                shade: [1.0; 3],
            }
        });
        let depth = f64::from(
            ((f64::from(first.1) + f64::from(second.1) + f64::from(third.1))
                * f64::from(1.0f32 / 3.0)) as f32,
        );
        triangles.push(Triangle {
            raster,
            depth,
            key: triangle_depth_key(depth),
            texture,
            palette_row: usize::from(((prim.clut >> 6) & 0x01FF).saturating_sub(480)),
            flat: None,
            blend: false,
            blend_weight: None,
            mix: PacketMix::Weighted,
            uv_nudge: [0; 3],
            view_depth: false,
            filtered: false,
            page_x: 0,
            marni: None,
            queue_key: 0.0,
            marni_half: 0.0,
        });
    }
}

/// The reference's `g_RoomCameraData` view matrix (4.12) from the camera's
/// from/look-at points, `MatrixToCamera` (0x0040a680). Every lighting stage
/// uses this matrix, and it differs slightly from
/// [`Camera::from_points_rolled`]'s angle-built view, so the port rebuilds it
/// here rather than reusing the projection matrix. Roll is omitted exactly
/// like the reference (every shipped RDT camera stores zero).
pub(crate) fn stored_camera_matrix(from: [i32; 3], to: [i32; 3]) -> [[i32; 3]; 3] {
    let dx = f64::from(to[0] - from[0]);
    let dy = f64::from(to[1] - from[1]);
    let dz = f64::from(to[2] - from[2]);
    let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1.0);
    let h = (dx * dx + dz * dz).sqrt().max(1.0);
    [
        [(dz / h * 4096.0) as i32, 0, (-dx / h * 4096.0) as i32],
        [
            (dx * dy / (h * len) * 4096.0) as i32,
            (h / len * 4096.0) as i32,
            (dy * dz / (h * len) * 4096.0) as i32,
        ],
        [
            (dx / len * 4096.0) as i32,
            (-dy / len * 4096.0) as i32,
            (dz / len * 4096.0) as i32,
        ],
    ]
}

/// `ApplyMatrixLV`: rotate a long vector by a 4.12 matrix with the GTE's Y
/// negation on input and output and per-product rounding toward zero.
fn apply_matrix_lv(m: &[[i32; 3]; 3], v: [i32; 3]) -> [i32; 3] {
    let source = [i64::from(v[0]), -i64::from(v[1]), i64::from(v[2])];
    let row = |row: usize| -> i64 {
        (0..3)
            .map(|k| {
                let value = i64::from(m[row][k]) * source[k];
                (value + ((value >> 63) & 0xFFF)) >> FIXED_BITS
            })
            .sum()
    };
    [row(0) as i32, -row(1) as i32, row(2) as i32]
}

/// The reference's float projection of one object (`FlushTmdObjects`).
///
/// The object's matrix is `CompMatrix(g_RoomCameraData, joint)` pushed
/// through `SetRotAndTransMatrix` (translation Y negated), and every vertex
/// is transformed and projected in floating point without ever rounding to
/// whole pixels: `sx = cx + vx * (f / vz)`, `sy = cy - vy * (f / vz)`. The
/// x87 build keeps the intermediates in extended precision, which doubles
/// stand in for; only the stored screen position and view Z round to `f32`.
struct RefProjection {
    rotation: [[f64; 3]; 3],
    translation: [f64; 3],
    center: [f64; 2],
    focal: f64,
    near: f64,
}

impl RefProjection {
    fn new(camera: &Camera, joint: &anim::Mat4x3, size: DrawSize) -> Self {
        let (rotation, mut translation) = sized_composed(camera, joint, size);
        // `SetRotAndTransMatrix` negates the translation's Y.
        translation[1] = translation[1].wrapping_neg();
        let focal = f64::from(camera.fov);
        let mut rotation = rotation.map(|row| row.map(|entry| f32::from(entry) / 4096.0));
        let mut translation = translation.map(|entry| entry as f32);
        if let Some(tilt) = shake_tilt(camera) {
            // `FUN_0048c730` then `FUN_0048c820`: the tilt rotates the
            // object's rotation and translation alike.
            rotation = std::array::from_fn(|row| {
                std::array::from_fn(|column| {
                    rotation[0][column] * tilt[row][0]
                        + rotation[1][column] * tilt[row][1]
                        + rotation[2][column] * tilt[row][2]
                })
            });
            translation = std::array::from_fn(|row| {
                tilt[row][0] * translation[0]
                    + tilt[row][1] * translation[1]
                    + tilt[row][2] * translation[2]
            });
        }
        Self {
            rotation: rotation.map(|row| row.map(f64::from)),
            translation: translation.map(f64::from),
            center: [
                f64::from(CENTER_X + camera.screen[0]),
                f64::from(CENTER_Y + camera.screen[1]),
            ],
            focal,
            near: (2.0 * focal).max(1.0),
        }
    }

    /// The complex pool's projection ([`collect_complex_pool`]): the raw GTE
    /// matrix with no shake tilt and the view Z pushed back by `rank` (the
    /// original's `M[14] = (float)i + (float)t[2]`).
    fn new_complex(camera: &Camera, joint: &anim::Mat4x3, rank: usize) -> Self {
        let (rotation, mut translation) = ref_composed(camera, joint);
        translation[1] = translation[1].wrapping_neg();
        let focal = f64::from(camera.fov);
        let rotation = rotation.map(|row| row.map(|entry| f32::from(entry) / 4096.0));
        let translation = [
            translation[0] as f32,
            translation[1] as f32,
            rank as f32 + translation[2] as f32,
        ];
        Self {
            rotation: rotation.map(|row| row.map(f64::from)),
            translation: translation.map(f64::from),
            center: [
                f64::from(CENTER_X + camera.screen[0]),
                f64::from(CENTER_Y + camera.screen[1]),
            ],
            focal,
            near: (2.0 * focal).max(1.0),
        }
    }

    /// Project one vertex-buffer position (`x, -y, z`, or the raw Y form):
    /// the screen position and view Z, or `None` inside the near plane.
    fn project(&self, vertex: [f64; 3]) -> Option<([f32; 2], f32)> {
        let view = self.view(vertex);
        if view[2].is_nan() || view[2] < self.near {
            return None;
        }
        Some((self.screen(view), view[2] as f32))
    }

    /// The view-space point of a vertex-buffer position.
    fn view(&self, vertex: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|row| {
            let m = self.rotation[row];
            m[0] * vertex[0] + m[1] * vertex[1] + m[2] * vertex[2] + self.translation[row]
        })
    }

    /// The screen position of a view-space point in front of the eye.
    fn screen(&self, view: [f64; 3]) -> [f32; 2] {
        let iz = self.focal / view[2];
        [
            (self.center[0] + view[0] * iz) as f32,
            (self.center[1] - view[1] * iz) as f32,
        ]
    }

    /// RE2's corner: nothing is dropped on the CPU, so the point is kept
    /// wherever it is (its screen position only means something in front of
    /// the eye), and only a non-number goes.
    fn view_corner(&self, vertex: [f64; 3]) -> Option<ViewCorner> {
        let view = self.view(vertex);
        if view.iter().any(|axis| axis.is_nan()) {
            return None;
        }
        let position = if view[2] > 0.0 {
            self.screen(view)
        } else {
            [0.0; 2]
        };
        Some(ViewCorner {
            view,
            position,
            depth: view[2] as f32,
        })
    }
}

/// The reference's view transform of one object drawn through `camera` with
/// `joint` at `size` ([`RefProjection`]): the rotation applied to a vertex-buffer
/// position, the translation, and the near limit inside which a packet is
/// dropped. The GPU renderer projects through the same terms.
pub(crate) fn object_view(
    camera: &Camera,
    joint: &anim::Mat4x3,
    size: DrawSize,
) -> ([[f64; 3]; 3], [f64; 3], f64) {
    let projection = RefProjection::new(camera, joint, size);
    (projection.rotation, projection.translation, projection.near)
}

/// `FUN_00486190`'s view rotation while the screen is shaken: the look-at from
/// `(0, 0, -f)` towards `(-shake_x, shake_y, 0)` (`FUN_0048cc50`), which the
/// reference folds into every TMD object's matrix on top of the shifted
/// projection centre. At rest it is the identity and is skipped.
fn shake_tilt(camera: &Camera) -> Option<[[f32; 3]; 3]> {
    if camera.screen == [0, 0] || camera.centre_only {
        return None;
    }
    let dx = -camera.screen[0] as f32;
    let dy = camera.screen[1] as f32;
    let dz = camera.fov as f32;
    let mut length = (dx * dx + dy * dy + dz * dz).sqrt();
    if length == 0.0 {
        length = 1.0;
    }
    let inverse = 1.0 / length;
    let ny = -(dy * inverse);
    let horizontal = (1.0 - ny * ny).sqrt();
    let (nx, nz) = if horizontal == 0.0 {
        (0.0, 1.0)
    } else {
        (-((dx * inverse) / horizontal), (dz * inverse) / horizontal)
    };
    Some([
        [nz, 0.0, nx],
        [-(nx * ny), horizontal, nz * ny],
        [-(nx * horizontal), -ny, nz * horizontal],
    ])
}

/// The stored rotation and translation a camera without one has, rebuilt
/// from its points.
fn stored_from_points(camera: &Camera) -> ([[i32; 3]; 3], [i32; 3]) {
    let view = stored_camera_matrix(camera.from, camera.look_at);
    (
        view,
        apply_matrix_lv(&view, camera.from.map(i32::wrapping_neg)),
    )
}

/// `g_RoomCameraData`: the stored camera rotation and translation.
pub(crate) fn ref_camera(camera: &Camera) -> ([[i32; 3]; 3], [i32; 3]) {
    let (mut view, mut view_t) = camera.stored.unwrap_or_else(|| stored_from_points(camera));
    if let Some(row) = camera.mirrored {
        // `entity_draw_mirror_reflection` composes a negated-X identity
        // into the reflected camera, rotation and translation alike
        // (`Mirror_matrix_set` a negated-Y one for a plane across y).
        view[row] = view[row].map(|entry| -entry);
        view_t[row] = -view_t[row];
    }
    view_t[2] += camera.view_z_shift;
    (view, view_t)
}

/// `CompMatrix(g_RoomCameraData, joint)`: the camera composed onto `joint`,
/// as the 4.12 short rotation and the integer translation.
fn ref_composed(camera: &Camera, joint: &anim::Mat4x3) -> ([[i16; 3]; 3], [i32; 3]) {
    let (view, view_t) = ref_camera(camera);
    if camera.stored.is_some() {
        // RE 2's `CompMatrix` (`0x450E10`) floors each sum of three products,
        // with the Y down that both matrices have there.
        let y_down = |m: [[i32; 3]; 3], t| crate::player2::Matrix {
            m: crate::player2::flip_y(m).map(|row| row.map(|entry| entry as i16)),
            t,
        };
        let composed = y_down(view, view_t).comp(&y_down(joint.r, joint.t));
        let rotation = y_down(composed.m.map(|row| row.map(i32::from)), [0; 3]).m;
        return (rotation, composed.t);
    }
    // `MulMatrix0` stores shorts.
    let rotation = mul_matrix0(&view, &joint.r).map(|row| row.map(|entry| entry as i16));
    let moved = apply_matrix_lv(&view, joint.t);
    let translation = std::array::from_fn(|axis| moved[axis].wrapping_add(view_t[axis]));
    (rotation, translation)
}

/// [`ref_composed`] of an RE 2 part drawn at `size` (`Jh_sort`, `0x4B4E70`,
/// and `ko_joint_trans2`, `0x4C0E40`).
fn sized_composed(
    camera: &Camera,
    joint: &anim::Mat4x3,
    size: DrawSize,
) -> ([[i16; 3]; 3], [i32; 3]) {
    match size {
        DrawSize::Whole => ref_composed(camera, joint),
        // `ScaleMatrix` (`0x4512E0`) rounds each product toward zero.
        DrawSize::Own(size) => {
            let (rotation, translation) = ref_composed(camera, joint);
            let scale = |row: [i16; 3]| {
                std::array::from_fn(|axis| {
                    (i32::from(row[axis]) * i32::from(size[axis]) / 0x1000) as i16
                })
            };
            (rotation.map(scale), translation)
        }
        // `MulMatrix0` (`0x450C20`) floors the product of the size's matrix
        // and the part's, which have Y down.
        DrawSize::Room(size) => {
            let mut turn = crate::player2::flip_y(joint.r);
            for (row, size) in turn.iter_mut().zip(size) {
                *row = row.map(|entry| i32::from(((entry * i32::from(size)) >> 12) as i16));
            }
            let sized = anim::Mat4x3 {
                r: crate::player2::flip_y(turn),
                t: joint.t,
            };
            ref_composed(camera, &sized)
        }
    }
}

/// The view Z of `joint`'s origin.
pub(crate) fn view_z(camera: &Camera, joint: &anim::Mat4x3) -> i32 {
    ref_composed(camera, joint).1[2]
}

/// A projected corner: screen position and view Z.
type Projected = ([f32; 2], f32);

/// `TmdDepthNdc`: view Z on the linear `[0, 1]` depth-buffer ramp.
pub(crate) fn depth_ndc(view_z: f32) -> f32 {
    const NEAR: f32 = 1.0;
    const FAR: f32 = 131_072.0;
    ((view_z - NEAR) * (1.0 / (FAR - NEAR))).clamp(0.0, 1.0)
}

/// `MulMatrix0`: `m2 = m0 * m1` over 4.12 matrices with the reference's
/// per-product rounding.
pub(crate) fn mul_matrix0(a: &[[i32; 3]; 3], b: &[[i32; 3]; 3]) -> [[i32; 3]; 3] {
    anim::mul_matrix0(a, b)
}

/// `ApplyMatrixSV`: the PS1 GTE convention, Y negated on input and output,
/// 4.12 in and out. Unlike `MulMatrix0` and `ApplyMatrixLV`, which round each
/// product, it sums the three products and rounds the sum toward zero once.
pub(crate) fn apply_matrix_sv(m: &[[i32; 3]; 3], v: [i32; 3]) -> [i32; 3] {
    let source = [v[0], -v[1], v[2]];
    let mut out = [0i32; 3];
    for row in 0..3 {
        let sum: i64 = (0..3)
            .map(|k| i64::from(m[row][k]) * i64::from(source[k]))
            .sum();
        out[row] = ((sum + ((sum >> 63) & 0xFFF)) >> FIXED_BITS) as i32;
    }
    [out[0], -out[1], out[2]]
}

/// The reference's `TmdComputeLight` (TmdRenderer.cpp) for one vertex.
///
/// `camera` is `g_RoomCameraData`; `matrix` is the object's float draw matrix
/// ([`RefProjection`]'s rotation: `camera * rot` as 4.12 shorts, turned by the
/// shake tilt when the screen is shaken); `normal` is the raw TMD normal. Room objects multiply
/// the stored light row by the object's rotation before the camera transform
/// (`RoomObjectRender`), the item viewer by the camera itself
/// (`MulMatrix0(&g_lightMatrix, &g_RoomCameraData)`), both through
/// `light_rot`; entities use the stored row as-is. Every path then
/// rotate the normal (Y-negated and scaled like the vertex buffer's
/// `PSXObjVtx`) by the draw matrix, negate the transformed light direction,
/// and accumulate `max(0, -(n_view . l)) * colour` over the ambient. The light
/// rows never see the shake tilt. The scale of the dot is 4.12 (the light
/// vectors) against unit (the normal).
pub(crate) fn reference_vertex_shade(
    camera: &[[i32; 3]; 3],
    matrix: &[[f32; 3]; 3],
    normal: [i16; 3],
    light: &EntityLight,
    light_rot: Option<&[[i32; 3]; 3]>,
) -> [f64; 3] {
    // The reference accumulates in 32-bit floats (`TmdComputeLight`), so the
    // port matches its rounding exactly rather than using doubles.
    let normal = [
        f32::from(normal[0]) / 4096.0,
        -f32::from(normal[1]) / 4096.0,
        f32::from(normal[2]) / 4096.0,
    ];
    let n_view: [f32; 3] = std::array::from_fn(|row| {
        matrix[row][0] * normal[0] + matrix[row][1] * normal[1] + matrix[row][2] * normal[2]
    });
    let mut shade = light.ambient.map(|value| value as f32);
    for source in &light.sources {
        let vec = match light_rot {
            Some(light_rot) => mul_matrix0(&[source.dir, [0; 3], [0; 3]], light_rot)[0],
            None => source.dir,
        };
        let l = apply_matrix_sv(camera, vec);
        let d =
            -(n_view[0] * l[0] as f32 + n_view[1] * l[1] as f32 + n_view[2] * l[2] as f32) / 4096.0;
        if d > 0.0 {
            for (channel, &value) in shade.iter_mut().zip(&source.color) {
                *channel += d * value as f32 * light.unit();
            }
        }
    }
    shade.map(f64::from)
}

/// RE2's light for one vertex, in the part's own space.
///
/// `ko_joint_trans2` sets the light matrix to `MulMatrix0(llMatrix, Workm)`,
/// the latched rows turned by the part's world rotation, and Marni
/// (`TransObjectNgTin3_VinsNins`) dots each row with the stored normal, with
/// no camera in between: the colour is the ambient plus
/// `colour * max(0, row . n)` per light. `rotation` is the part's world
/// rotation in arklay's Y-up form and `normal` the raw normal, which takes
/// that form with its Y negated. RE1's `TmdComputeLight` instead rotates the
/// light row by the camera with the GTE's Y flip ([`reference_vertex_shade`]);
/// that equals this only for a camera with no pitch, so a camera looking down
/// at a body lit from above drew it too dark (#383).
pub(crate) fn re2_vertex_shade(
    rotation: &[[i32; 3]; 3],
    normal: [i16; 3],
    light: &EntityLight,
) -> [f64; 3] {
    let normal = [
        f32::from(normal[0]) / 4096.0,
        -f32::from(normal[1]) / 4096.0,
        f32::from(normal[2]) / 4096.0,
    ];
    let mut shade = light.ambient.map(|value| value as f32);
    for source in &light.sources {
        let row = re2_light_row(source.dir, rotation);
        let d =
            -(normal[0] * row[0] as f32 + normal[1] * row[1] as f32 + normal[2] * row[2] as f32)
                / 4096.0;
        if d > 0.0 {
            for (channel, &value) in shade.iter_mut().zip(&source.color) {
                *channel += d * value as f32 * light.unit();
            }
        }
    }
    shade.map(f64::from)
}

/// Where a mesh's corner normals meet its latched light rows; an RE2 mesh's
/// meet in the part's own space (`re2_vertex_shade`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightSpace {
    /// RE1's entities: the stored row through the camera
    /// (`reference_vertex_shade`).
    Camera,
    /// RE1's room objects: the row turned by the object's rotation, then
    /// through the camera.
    RoomObject,
}

impl LightSpace {
    /// The space of a mesh; `room_object` is one of the room pass.
    pub fn of(room_object: bool) -> Self {
        if room_object {
            Self::RoomObject
        } else {
            Self::Camera
        }
    }
}

/// `MulMatrix0(llMatrix, Workm)` (`0x450C20`) for one latched light row: the
/// row RE2 dots with a part's normals ([`re2_vertex_shade`]). The three
/// products are summed whole and floored once, on the original's signs: the
/// row here is its negated but for Y, and a rotation has Y up.
pub(crate) fn re2_light_row(dir: [i32; 3], rotation: &[[i32; 3]; 3]) -> [i32; 3] {
    let stored = [-dir[0], dir[1], -dir[2]];
    let down = |axis: usize| if axis == 1 { -1 } else { 1 };
    let row: [i32; 3] = std::array::from_fn(|column| {
        let sum = (0..3).fold(0i32, |sum, k| {
            let turn = rotation[k][column] * down(k) * down(column);
            sum.wrapping_add(stored[k].wrapping_mul(turn))
        });
        i32::from((sum >> FIXED_BITS) as i16)
    });
    [-row[0], row[1], -row[2]]
}

/// Project and shade one `.ivm` object into `triangles`.
///
/// Item prims carry their own vertex and normal pools like TMD objects but a
/// richer packet set: textured triangles and quads (quads fan-split around
/// their corner ring (0, 1, 3, 2) into two triangles), flat textured triangles,
/// and untextured gouraud triangles which interpolate their three per-corner
/// packet colours. The viewer goes through `FlushTmdObjects` like every other
/// model ([`RefProjection`]): a packet culls on its first three corners in
/// index order and a quad drops whole when any of its four corners is inside
/// the near plane. The viewer uses a single palette row, so a textured prim
/// samples row 0 and shades white.
fn collect_ivm_triangles(
    object: &crate::ivm::IvmObject,
    joint: &anim::Mat4x3,
    camera: &Camera,
    light: Option<&EntityLight>,
    triangles: &mut Vec<Triangle>,
) {
    // The viewer's matrix is the raw GTE one too: its `camera.screen` is the
    // menu's projection centre (`SetSubpixelOffset`), not a shake.
    let projection = RefProjection::new_complex(camera, joint, 0);
    let light_camera = ref_camera(camera).0;
    let normal_matrix = projection.rotation.map(|row| row.map(|entry| entry as f32));
    let vertices: Vec<Option<Projected>> = object
        .vertices
        .iter()
        .map(|vertex| {
            projection.project([
                f64::from(vertex[0]),
                -f64::from(vertex[1]),
                f64::from(vertex[2]),
            ])
        })
        .collect();
    let corner = |index: u16| vertices.get(usize::from(index)).copied().flatten();

    for prim in &object.prims {
        let (order, packet): (&[usize], [usize; 3]) = if prim.vertex_count == 4 {
            if prim.vertices.iter().any(|&index| corner(index).is_none()) {
                continue;
            }
            (&[0, 1, 3, 0, 3, 2], [0, 1, 3])
        } else {
            (&[0, 1, 2], [0, 1, 2])
        };
        let (Some(first), Some(second), Some(third)) = (
            corner(prim.vertices[packet[0]]),
            corner(prim.vertices[packet[1]]),
            corner(prim.vertices[packet[2]]),
        ) else {
            continue;
        };
        let [x0, y0] = first.0.map(f64::from);
        let [x1, y1] = second.0.map(f64::from);
        let [x2, y2] = third.0.map(f64::from);
        if !faces_camera((x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0)) {
            continue;
        }
        // An untextured gouraud polygon rasterizes white so the interpolated
        // per-corner colours come out exactly; a textured polygon samples its
        // page and keeps the white shade.
        let flat = match prim.kind {
            crate::ivm::IvmPrimKind::Gouraud => Some([255, 255, 255]),
            _ => None,
        };
        let gouraud = prim.kind == crate::ivm::IvmPrimKind::Gouraud;
        for corners in order.as_chunks::<3>().0 {
            let projected = corners.map(|index| corner(prim.vertices[index]));
            let [Some(corner0), Some(corner1), Some(corner2)] = projected else {
                continue;
            };
            let corner_data = [
                (corner0, corners[0]),
                (corner1, corners[1]),
                (corner2, corners[2]),
            ];
            let raster: [RasterVertex; 3] = std::array::from_fn(|slot| {
                let ((position, depth), index) = corner_data[slot];
                // The packet colour the lit sum multiplies: an untextured
                // polygon's own colour, white for a textured one.
                let colour = if gouraud {
                    prim.colors[index.min(2)].map(f64::from)
                } else {
                    [CHANNEL_MAX; 3]
                };
                let shade = match light {
                    Some(light) => {
                        // A flat packet carries one normal for every corner.
                        let normal_slot = if prim.kind == crate::ivm::IvmPrimKind::TexturedFlat {
                            0
                        } else {
                            index
                        };
                        let normal = object
                            .normals
                            .get(usize::from(prim.normals[normal_slot]))
                            .copied();
                        let mut shade = match normal {
                            Some(normal) => reference_vertex_shade(
                                &light_camera,
                                &normal_matrix,
                                normal,
                                light,
                                Some(&light_camera),
                            ),
                            None => light.ambient,
                        };
                        for (channel, &scale) in shade.iter_mut().zip(&colour) {
                            *channel = channel.min(CHANNEL_MAX) * scale / CHANNEL_MAX;
                        }
                        shade
                    }
                    None => colour,
                };
                RasterVertex {
                    position,
                    w: depth,
                    u: f32::from(prim.uv[index][0]),
                    v: f32::from(prim.uv[index][1]),
                    shade: shade.map(|channel| (channel / CHANNEL_MAX) as f32),
                }
            });

            // The sort key is the mean view Z, stored as a float.
            let depth = f64::from(
                ((f64::from(corner0.1) + f64::from(corner1.1) + f64::from(corner2.1))
                    * f64::from(1.0f32 / 3.0)) as f32,
            );
            triangles.push(Triangle {
                raster,
                depth,
                key: triangle_depth_key(depth),
                texture: 0,
                palette_row: 0,
                flat,
                blend: prim.blend,
                blend_weight: None,
                mix: PacketMix::Weighted,
                uv_nudge: [0; 3],
                view_depth: false,
                filtered: false,
                page_x: 0,
                marni: None,
                queue_key: 0.0,
                marni_half: 0.0,
            });
        }
    }
}

/// Transform a vertex by a joint's 4.12 rotation and translation.
///
/// The joint matrices follow the game's convention; a room-space point maps
/// through `D * R * D * v + t`.
#[cfg(test)]
fn fixed_mul(joint: &anim::Mat4x3, vertex: [i16; 3]) -> [i32; 3] {
    let v = [
        i128::from(vertex[0]),
        -i128::from(vertex[1]),
        i128::from(vertex[2]),
    ];
    std::array::from_fn(|row| {
        let r = joint.r[row];
        let sum = i128::from(r[0]) * v[0] + i128::from(r[1]) * v[1] + i128::from(r[2]) * v[2];
        let mut scaled = (sum + ((sum >> 127) & i128::from(0xFFF))) >> FIXED_BITS;
        if row == 1 {
            scaled = -scaled;
        }
        clamp_i32(scaled + i128::from(joint.t[row]))
    })
}

/// Clamp an intermediate to the `i32` range.
fn clamp_i32(value: i128) -> i32 {
    value.clamp(i128::from(i32::MIN), i128::from(i32::MAX)) as i32
}

/// Whether a projected triangle shows its outward side.
///
/// Screen-space signed area of an outward-facing triangle is positive under
/// the camera projection (verified against the model's stored corner normals).
fn faces_camera(area: f64) -> bool {
    area > 0.0
}

/// A blending packet's vertex alpha: the foreground weight of a record's
/// background `weight`, or the M16 per-packet half blend for `None`.
pub(crate) fn blend_alpha(weight: Option<u8>) -> f32 {
    match weight {
        // `CreateTmdObjectInternal`'s 0.2f background weight.
        Some(0x33) => 1.0 - 0.2f32,
        weight => 1.0 - f32::from(weight.unwrap_or(0x80)) / 256.0,
    }
}

/// `PSXObject_Store`'s normalised texture coordinates of one corner: the
/// texel position over the page size, a degenerate corner (`nudge`, see
/// [`crate::model::TmdPrim::uv_nudge`]) nudged by 0.003 on the stored float.
fn stored_uv(vertex: &RasterVertex, nudge: u8, texture: &Texture8) -> [f32; 2] {
    let mut u = (f64::from(vertex.u) / f64::from(texture.width)) as f32;
    let mut v = (f64::from(vertex.v) / f64::from(texture.height)) as f32;
    let step = f64::from(if nudge & 4 != 0 { 0.0001f32 } else { 0.003f32 });
    if nudge & 1 != 0 {
        u = (f64::from(u) + step) as f32;
    }
    if nudge & 2 != 0 {
        v = (f64::from(v) + step) as f32;
    }
    [u, v]
}

/// GL_NEAREST under CLAMP_TO_EDGE: the texel under a normalised coordinate.
#[inline]
fn clamp_texel(coordinate: f32, size: u32) -> usize {
    // A float to integer cast truncates and takes a negative (or NaN) to 0,
    // which is the floor clamped at 0.
    ((coordinate * size as f32) as usize).min(size as usize - 1)
}

/// llvmpipe's float to unorm8 conversion: clamp, scale by 255 and round to
/// nearest even.
#[inline]
fn unorm8(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8
}

/// One ground shadow's fragments (`MarniDrawTrianglesPersp`): the model
/// pipeline with bilinear sampling, depth tested against `depth` (when
/// given) but never written, each the texel times the vertex colour with
/// the coverage it blends by, at its pixel's index in a `width` by
/// `height` frame (`scale` of its pixels a game pixel), its depth as
/// `kind` forms it ([`crate::raster::draw_triangle_depth`] for the view
/// Z's).
fn shadow_fragments(
    poly: &ShadowPoly,
    width: u32,
    height: u32,
    scale: f32,
    depth: Option<&[u32]>,
    kind: ShadowDepth,
    mut put: impl FnMut(usize, [u8; 3], u8),
) {
    let texture = poly.texture;
    if texture.width == 0 || texture.height == 0 {
        return;
    }
    let (view_depth, marni_half) = match kind {
        ShadowDepth::Plane => (false, None),
        ShadowDepth::ViewZ => (true, None),
        ShadowDepth::Marni(half) => (false, Some(half)),
    };
    let offset = marni_half.map_or(0.0, |_| MARNI_OFFSET);
    for triangle in &poly.triangles {
        let triangle = triangle.map(|vertex| crate::raster::GlVertex {
            x: vertex.x * scale + offset,
            y: vertex.y * scale + offset,
            depth: marni_half.map_or(vertex.depth, |half| marni_sz(half, vertex.w)),
            ..vertex
        });
        crate::raster::draw_triangle_depth(&triangle, width, height, view_depth, |fragment| {
            let pixel = fragment.y * width as usize + fragment.x;
            if let Some(depth) = depth
                && depth
                    .get(pixel)
                    .is_none_or(|&stored| fragment.depth > stored)
            {
                return;
            }
            let texel = sample_bilinear(texture, fragment.u, fragment.v);
            let alpha = unorm8(f32::from(texel[3]) * (1.0 / 255.0) * fragment.color[3]);
            let colour = std::array::from_fn(|index| {
                unorm8(f32::from(texel[index]) * (1.0 / 255.0) * fragment.color[index])
            });
            put(pixel, colour, alpha);
        });
    }
}

/// How a shadow fragment's depth is formed ([`shadow_fragments`]).
#[derive(Debug, Clone, Copy)]
enum ShadowDepth {
    /// The vertex depths' plane: play's RE 1 shadows.
    Plane,
    /// Each fragment's own perspective-correct view Z.
    ViewZ,
    /// Marni's `sz` under RE2's `H / 2`, which Direct3D interpolates across
    /// the screen.
    Marni(f32),
}

/// `source` over `under`, both straight (not premultiplied) RGBA: a layer
/// that the 2D pass later blends by its alpha as the frame would have.
fn over_straight(source: [u8; 4], under: [u8; 4]) -> [u8; 4] {
    let (alpha, below) = (u32::from(source[3]), u32::from(under[3]));
    let kept = below * (255 - alpha) / 255;
    let total = alpha + kept;
    if total == 0 {
        return [0; 4];
    }
    let mix = |channel: usize| {
        ((u32::from(source[channel]) * alpha + u32::from(under[channel]) * kept + total / 2)
            / total) as u8
    };
    [mix(0), mix(1), mix(2), total.min(255) as u8]
}

/// llvmpipe's AoS bilinear fetch of an RGBA8 clamp-to-edge texture.
///
/// Each coordinate becomes 8.8 fixed point centred on the texels,
/// `round(c * size * 256) - 128`; the integer part picks the two clamped
/// neighbours and the low byte weights them. The lerps run in 16-bit lanes
/// with llvmpipe's rounding (`lp_build_lerp` on normalised 8-bit values).
fn sample_bilinear(texture: &Image, u: f32, v: f32) -> [u8; 4] {
    let axis = |coordinate: f32, size: u32| {
        let scaled = (coordinate * (size as f32 * 256.0)).round_ties_even();
        let fixed = scaled.clamp(-(1 << 24) as f32, (1 << 24) as f32) as i32 - 128;
        let whole = fixed >> 8;
        let last = size as i32 - 1;
        (
            whole.clamp(0, last) as usize,
            (whole + 1).clamp(0, last) as usize,
            (fixed & 0xFF) as u16,
        )
    };
    let (x0, x1, fx) = axis(u, texture.width);
    let (y0, y1, fy) = axis(v, texture.height);
    let width = texture.width as usize;
    let fetch = |x: usize, y: usize, channel: usize| {
        texture
            .rgba
            .get((y * width + x) * 4 + channel)
            .copied()
            .unwrap_or(0)
    };
    std::array::from_fn(|channel| {
        let top = lerp_unorm8(fx, fetch(x0, y0, channel), fetch(x1, y0, channel));
        let bottom = lerp_unorm8(fx, fetch(x0, y1, channel), fetch(x1, y1, channel));
        lerp_unorm8(fy, top, bottom)
    })
}

/// The Direct3D texture an RE2 model triangle samples. `Pl_load_texture`
/// (`0x443F70`) makes a TIM wider than 256 two textures, its first 256
/// columns and the rest from column 256 (`textureHandle1`), so a packet on
/// a page from column 256 samples the second; anything else is one texture
/// as wide as its TIM, at most 256. A character's is 256 wide whatever its
/// TIM fills of it, since Classic Rebirth's loader stands in for
/// `Pl_load_texture`: the columns past the TIM's are memory it never writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MarniSurface {
    /// The surface's first column in the TIM.
    base: u32,
    /// Its width in texels.
    width: u32,
    /// The TIM column the packet's coordinates count from: the surface's
    /// first, or 256 for a character's packet past column 256 drawn through
    /// its first surface, whose coordinates wrap into it.
    origin: u32,
}

fn marni_surface(triangle: &Triangle, texture: &Texture8) -> MarniSurface {
    let character = triangle.marni.is_some();
    let surface = |base: u32, origin: u32| MarniSurface {
        base,
        width: if character {
            256
        } else {
            texture.width.saturating_sub(base).clamp(1, 256)
        },
        origin,
    };
    let past_256 = u32::from(triangle.page_x) >= 256 && texture.width > 256;
    match triangle.marni.map(|part| part.surface) {
        Some(MarniTexture::From128) if texture.width > 128 => surface(128, 128),
        Some(MarniTexture::Second) if texture.width > 256 => surface(256, 256),
        Some(_) => surface(0, if past_256 { 256 } else { 0 }),
        None if past_256 => surface(256, 256),
        None => surface(0, 0),
    }
}

/// Which of `Pl_load_texture`'s Direct3D textures a character's packet
/// samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum MarniTexture {
    /// `textureHandle`, the first 256 columns.
    First,
    /// `textureHandle1`, the columns from 256.
    Second,
    /// `textureHandle2`, the 256 columns from 128.
    From128,
}

/// An RE 2 character's packet as `Pl_load_texture` and `Marni_mapping_tmd`
/// (`0x443620`) leave it for Direct3D.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct MarniPart {
    /// The palette each 128-column strip of the texture is baked through.
    strips: [u8; 4],
    surface: MarniTexture,
}

/// The objects `Marni_mapping_tmd` makes of one of a model's parts, by its
/// pages (bit `k` page `k`).
enum MarniObjects {
    /// The whole part as it is, and again with its coordinates 128 back.
    Whole,
    /// `FUN_00445bf0`'s: the packets on `first`'s pages, then a second
    /// object of those on `second`'s pages that `MarniSortEmdGallery` draws
    /// through `textureHandle1`. A packet on neither is drawn by neither.
    Split { first: u32, second: u32 },
}

impl MarniPart {
    /// `Marni_mapping_tmd`'s objects for part `part` of enemy `id`.
    fn objects(id: Option<u8>, part: usize) -> MarniObjects {
        match (id, part) {
            (Some(0x30), 3 | 4) | (Some(0x31), 0 | 4) | (Some(0x33), 0xB) | (Some(0x34), 10) => {
                MarniObjects::Split {
                    first: 0b0011,
                    second: 0b0100,
                }
            }
            (Some(0x36), 2) => MarniObjects::Split {
                first: 0b0011,
                second: 0b1000,
            },
            (Some(0x34), 5) => MarniObjects::Split {
                first: 0b0100,
                second: 0,
            },
            _ => MarniObjects::Whole,
        }
    }

    /// Mark the triangles from `first` that part `part` of a model laid out
    /// as `layout`, `object`, gave, and drop those Marni draws in neither of
    /// its objects. `FUN_004444b0` draws a part through the texture its
    /// pages select (`FUN_00445b30`): pages 1 and 2 exactly, the column-128
    /// texture with the coordinates 128 back; pages from 2 alone, the second;
    /// anything else, the first, through which a packet past column 256
    /// wraps.
    fn mark(
        layout: Option<crate::model::MarniLayout>,
        part: usize,
        object: &TmdObject,
        triangles: &mut Vec<Triangle>,
        first: usize,
    ) {
        let Some(layout) = layout else {
            return;
        };
        let pages = object
            .prims
            .iter()
            .filter(|prim| prim.textured)
            .fold(0u32, |pages, prim| pages | 1 << (prim.tsb & 0xF));
        let primary = if pages == 0b0110 {
            MarniTexture::From128
        } else if pages != 0 && pages & !0b1100 == 0 {
            MarniTexture::Second
        } else {
            MarniTexture::First
        };
        let objects = Self::objects(layout.id, part);
        let mut index = first;
        while index < triangles.len() {
            let page = 1u32 << (triangles[index].page_x / 128).min(31);
            let surface = match objects {
                MarniObjects::Whole => Some(primary),
                MarniObjects::Split { first, second } => {
                    if page & first != 0 {
                        Some(if primary == MarniTexture::Second {
                            MarniTexture::Second
                        } else {
                            MarniTexture::First
                        })
                    } else if page & second != 0 {
                        Some(MarniTexture::Second)
                    } else {
                        None
                    }
                }
            };
            match surface {
                Some(surface) => {
                    triangles[index].marni = Some(Self {
                        strips: layout.strips,
                        surface,
                    });
                    index += 1;
                }
                None => {
                    triangles.remove(index);
                }
            }
        }
    }
}

/// Which palette a texel of an RE 2 model's Direct3D texture went through:
/// its packet's CLUT row, or a character's strip at its column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum MarniPalette {
    Row(usize),
    Strips([u8; 4]),
}

impl MarniPalette {
    fn of(triangle: &Triangle) -> Self {
        match triangle.marni {
            Some(part) => Self::Strips(part.strips),
            None => Self::Row(triangle.palette_row),
        }
    }

    /// The palette row of the texel at `column` of the TIM.
    #[inline]
    fn row(self, column: usize) -> usize {
        match self {
            Self::Row(row) => row,
            Self::Strips(strips) => usize::from(strips[(column / 128).min(3)]),
        }
    }
}

impl MarniSurface {
    /// `Marni::TransObjectNgTin3_VinsNins`' normalised texture coordinates of
    /// one corner: the texel position in the surface over one less than its
    /// size, plus `Adjust_v` (0, `Marni::Init`).
    fn uv(self, vertex: &RasterVertex, texture: &Texture8) -> [f32; 2] {
        let scale = |size: u32| (size.max(2) - 1) as f32;
        [
            (vertex.u - self.origin as f32) / scale(self.width),
            vertex.v / scale(texture.height),
        ]
    }

    /// The surface's texel at `(x, y)` through CLUT `row` as its Direct3D
    /// texture holds it, and its STP bit. A colour of 0 is the transparent
    /// texel (alpha 0); `Pl_load_texture` first turns an STP black past entry
    /// 0 of a character's into 0x8001, so it stays opaque. An object's or a
    /// door's stays black, and `MarniSurface::GetPaletteColor` (0x413730)
    /// clears it.
    #[cfg(test)]
    fn texel(
        self,
        texture: &Texture8,
        palette: MarniPalette,
        x: usize,
        y: usize,
    ) -> ([u8; 4], bool) {
        let column = self.base as usize + x;
        let width = texture.width as usize;
        if column >= width {
            return ([0; 4], false);
        }
        let index = texture
            .indices
            .get(y * width + column)
            .copied()
            .unwrap_or(0);
        Self::colour(texture, palette, column, index)
    }

    /// Entry `index` of the CLUT row `palette` has at `column`, as the
    /// original's loader bakes it.
    fn colour(
        texture: &Texture8,
        palette: MarniPalette,
        column: usize,
        index: u8,
    ) -> ([u8; 4], bool) {
        let row = palette.row(column);
        let character = matches!(palette, MarniPalette::Strips(_));
        let colour = texture.palette(row, index);
        let stp = texture.palette_stp(row, index);
        match (colour[..3] == [0, 0, 0], character && stp && index != 0) {
            (true, true) => ([8, 0, 0, 255], stp),
            (true, false) => ([0, 0, 0, 0], stp),
            _ => ([colour[0], colour[1], colour[2], 255], stp),
        }
    }

    /// Whether any texel of the surface is transparent (Marni's `+0x2c`).
    #[cfg(test)]
    fn keyed(self, texture: &Texture8, palette: MarniPalette) -> bool {
        (0..texture.height as usize)
            .any(|y| (0..self.width as usize).any(|x| self.texel(texture, palette, x, y).0[3] == 0))
    }
}

/// One axis of a bilinear fetch under `D3DTADDRESS_WRAP`: the two texels a
/// normalised coordinate falls between and the second's weight in 256ths,
/// from the coordinate in 8.8 fixed point centred on the texels,
/// `round(c * size * 256) - 128`, as llvmpipe forms it.
///
/// Inlined always, with [`MarniTexels::sample`]: compiled for the
/// rasterizer's FMA it rounds in one instruction, on its own by a call.
#[inline(always)]
fn wrapped_axis(coordinate: f32, size: u32) -> (usize, usize, u16) {
    let scaled = (coordinate * (size as f32 * 256.0)).round_ties_even();
    let fixed = scaled.clamp(-(1 << 24) as f32, (1 << 24) as f32) as i32 - 128;
    let whole = fixed >> 8;
    let size = size as i32;
    // Nearly every texel is on the texture already, and a division is slow.
    let wrap = |texel: i32| {
        if (0..size).contains(&texel) {
            texel
        } else {
            texel.rem_euclid(size)
        }
    };
    (
        wrap(whole) as usize,
        wrap(whole + 1) as usize,
        (fixed & 0xFF) as u16,
    )
}

/// RE2's model texel at a normalised `(u, v)` of its surface:
/// `Marni::SetFiltering(1)` with `GraphicTextureInterpolation` on (the
/// recordings' `config.ini`) sets `D3DFILTER_LINEAR` magnification and
/// minification over a wrapped texture, which Wine's Direct3D runs on
/// llvmpipe (the 8-bit AoS lerps of [`lerp_unorm8`]) over the texture's
/// RGBA, its transparent texels' alpha included. The STP bit is the nearest
/// texel's.
#[inline]
#[cfg(test)]
fn sample_marni(
    texture: &Texture8,
    surface: MarniSurface,
    palette: MarniPalette,
    u: f32,
    v: f32,
) -> ([u8; 4], bool) {
    MarniTexels::new(texture, palette).sample(texture, surface, u, v)
}

/// An RE 2 model texture's colours through one [`MarniPalette`] as its
/// Direct3D texture holds them ([`MarniSurface::texel`]), each palette entry
/// of each strip once.
#[derive(Debug)]
struct MarniTexels {
    /// 256 entries for each strip, a CLUT row's one strip for all columns.
    entries: Vec<([u8; 4], bool)>,
    strips: bool,
}

impl MarniTexels {
    fn new(texture: &Texture8, palette: MarniPalette) -> Self {
        let strips = matches!(palette, MarniPalette::Strips(_));
        let entries = (0..if strips { 4 } else { 1 })
            .flat_map(|strip| {
                (0..=255u8)
                    .map(move |index| MarniSurface::colour(texture, palette, strip * 128, index))
            })
            .collect();
        Self { entries, strips }
    }

    /// The surface's texel at `(x, y)`, as [`MarniSurface::texel`] gives it:
    /// transparent past the TIM's last column, which stands for whatever the
    /// memory there held.
    #[inline(always)]
    fn texel(
        &self,
        texture: &Texture8,
        surface: MarniSurface,
        x: usize,
        y: usize,
    ) -> ([u8; 4], bool) {
        let column = surface.base as usize + x;
        let width = texture.width as usize;
        if column >= width {
            return ([0; 4], false);
        }
        let index = texture
            .indices
            .get(y * width + column)
            .copied()
            .unwrap_or(0);
        let strip = if self.strips {
            (column / 128).min(3)
        } else {
            0
        };
        self.entries[strip * 256 + usize::from(index)]
    }

    /// Whether any texel of `surface` is transparent (Marni's `+0x2c`).
    fn keyed(&self, texture: &Texture8, surface: MarniSurface) -> bool {
        (0..texture.height as usize).any(|y| {
            (0..surface.width as usize).any(|x| self.texel(texture, surface, x, y).0[3] == 0)
        })
    }

    /// The texel at a normalised `(u, v)` of `surface` ([`sample_marni`]'s
    /// rules).
    #[inline(always)]
    fn sample(&self, texture: &Texture8, surface: MarniSurface, u: f32, v: f32) -> ([u8; 4], bool) {
        if texture.width == 0 || texture.height == 0 {
            return ([0; 4], false);
        }
        let (x0, x1, fx) = wrapped_axis(u, surface.width);
        let (y0, y1, fy) = wrapped_axis(v, texture.height);
        let texel = |x: usize, y: usize| self.texel(texture, surface, x, y);
        let corners = [texel(x0, y0), texel(x1, y0), texel(x0, y1), texel(x1, y1)];
        let channel = |index: usize| {
            let top = lerp_unorm8(fx, corners[0].0[index], corners[1].0[index]);
            let bottom = lerp_unorm8(fx, corners[2].0[index], corners[3].0[index]);
            lerp_unorm8(fy, top, bottom)
        };
        let nearest = corners[usize::from(fx >= 0x80) + 2 * usize::from(fy >= 0x80)].1;
        (std::array::from_fn(channel), nearest)
    }
}

/// A 2x2 block of one channel reduced to one pixel as Pillow's box resize
/// halves the recordings' 640x480 frames: each row's pair averaged and
/// rounded, then the two rows'.
#[inline]
fn halve_block(block: [[u8; 2]; 2]) -> u8 {
    let pair = |a: u8, b: u8| ((u16::from(a) + u16::from(b) + 1) >> 1) as u8;
    pair(
        pair(block[0][0], block[0][1]),
        pair(block[1][0], block[1][1]),
    )
}

/// `lp_build_lerp` for normalised 8-bit values in 16-bit lanes: the weight
/// times the wrapped difference, rounded by `0x7F` plus the product's bit 8,
/// shifted down and added back modulo 256.
#[inline]
fn lerp_unorm8(weight: u16, from: u8, to: u8) -> u8 {
    let delta = u16::from(to).wrapping_sub(u16::from(from));
    let mut product = weight.wrapping_mul(delta);
    product = product.wrapping_add(0x7F + ((product & 0x100) >> 8));
    u16::from(from).wrapping_add(product >> 8) as u8
}

/// llvmpipe's 8-bit normalised multiply, `round(a * b / 255)` (the
/// `lp_build_mul_norm` double-blend trick).
#[inline]
fn mul_unorm8(a: u8, b: u8) -> u32 {
    let product = u32::from(a) * u32::from(b) + 128;
    (product + (product >> 8)) >> 8
}

/// The reference's `GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA` blend as llvmpipe
/// runs it on an RGBA8 target: both terms in unorm8, added with saturation.
#[inline]
fn blend_unorm8(source: u8, destination: u8, alpha: u8) -> u8 {
    (mul_unorm8(source, alpha) + mul_unorm8(destination, 255 - alpha)).min(255) as u8
}

/// Marni's `0x700000` packet blend, `SRCCOLOR` on both sides: the source
/// times itself plus the destination times the source, each term in unorm8.
fn source_colour_unorm8(source: u8, destination: u8) -> u8 {
    (mul_unorm8(source, source) + mul_unorm8(destination, source)).min(255) as u8
}

/// The nearest view depth of `meshes` at each pixel of a `width` x `height`
/// frame (`f32::INFINITY` where none draws), for debug overlays that depth
/// test against the scene's models.
pub fn mesh_depth(meshes: &[EntityMesh<'_>], camera: &Camera, width: u32, height: u32) -> Vec<f32> {
    let (w, h) = (width as i32, height as i32);
    let mut depth = vec![f32::INFINITY; width as usize * height as usize];
    let mut triangles: Vec<Triangle> = Vec::new();
    for mesh in meshes {
        let camera = &mesh.view_camera(camera);
        for (index, (object, joint)) in mesh.mesh.objects.iter().zip(mesh.joints).enumerate() {
            if !mesh.joint_visible(index) {
                continue;
            }
            collect_triangles(
                object,
                joint,
                camera,
                None,
                None,
                false,
                0,
                [255; 3],
                None,
                None,
                false,
                &mut triangles,
            );
        }
    }
    for triangle in &triangles {
        let [a, b, c] = &triangle.raster;
        let area = (b.position[0] - a.position[0]) * (c.position[1] - a.position[1])
            - (c.position[0] - a.position[0]) * (b.position[1] - a.position[1]);
        if area.abs() < 1e-6 {
            continue;
        }
        let xs = [a.position[0], b.position[0], c.position[0]];
        let ys = [a.position[1], b.position[1], c.position[1]];
        let x0 = (xs.iter().copied().fold(f32::MAX, f32::min).floor() as i32).max(0);
        let x1 = (xs.iter().copied().fold(f32::MIN, f32::max).ceil() as i32).min(w - 1);
        let y0 = (ys.iter().copied().fold(f32::MAX, f32::min).floor() as i32).max(0);
        let y1 = (ys.iter().copied().fold(f32::MIN, f32::max).ceil() as i32).min(h - 1);
        let inv = [1.0 / a.w.max(1.0), 1.0 / b.w.max(1.0), 1.0 / c.w.max(1.0)];
        for y in y0..=y1 {
            for x in x0..=x1 {
                let p = [x as f32 + 0.5, y as f32 + 0.5];
                let edge = |s: &RasterVertex, t: &RasterVertex| {
                    (t.position[0] - s.position[0]) * (p[1] - s.position[1])
                        - (p[0] - s.position[0]) * (t.position[1] - s.position[1])
                };
                let l0 = edge(b, c) / area;
                let l1 = edge(c, a) / area;
                let l2 = edge(a, b) / area;
                if l0 < 0.0 || l1 < 0.0 || l2 < 0.0 {
                    continue;
                }
                let z = 1.0 / (l0 * inv[0] + l1 * inv[1] + l2 * inv[2]);
                let slot = &mut depth[y as usize * width as usize + x as usize];
                if z < *slot {
                    *slot = z;
                }
            }
        }
    }
    depth
}

#[cfg(test)]
mod tests {
    use super::marni_scene::{MarniDraw, MarniSampling, MarniTriangle};
    use super::*;
    use crate::model::{TmdObject, TmdPrim};

    #[test]
    fn a_psx_tile_blends_in_each_semi_transparency_mode() {
        let mut framebuffer = Framebuffer::new();
        let at = |framebuffer: &Framebuffer, x: usize| framebuffer.rgba[x * 4..x * 4 + 3].to_vec();
        framebuffer.fill_rect([0, 0, 8, 1], [100, 200, 250, 255]);
        framebuffer.psx_tile([0, 0, 2, 1], 0, 40);
        framebuffer.psx_tile([2, 0, 2, 1], 1, 40);
        framebuffer.psx_tile([4, 0, 2, 1], 2, 210);
        framebuffer.psx_tile([6, 0, 1, 1], 3, 40);
        assert_eq!(at(&framebuffer, 0), [70, 120, 145], "averaged");
        assert_eq!(at(&framebuffer, 2), [140, 240, 255], "added, clamped");
        assert_eq!(at(&framebuffer, 4), [18, 35, 44], "taken away as a product");
        assert_eq!(at(&framebuffer, 6), [110, 210, 255], "a quarter added");
        assert_eq!(at(&framebuffer, 7), [100, 200, 250], "outside the tile");
    }

    #[test]
    fn draw_line_covers_the_quad_and_skips_offscreen_pixels() {
        let mut framebuffer = Framebuffer::new();
        let pixel = |framebuffer: &Framebuffer, x: i32, y: i32| {
            let offset = (y as usize * framebuffer.width as usize + x as usize) * 4;
            framebuffer.rgba[offset..offset + 3].to_vec()
        };
        // A horizontal run keeps the lower of the two tied rows, and the
        // quad's far cap drops the last column.
        framebuffer.draw_line([10, 10], [13, 10], [255, 0, 0]);
        for x in 10..=12 {
            assert_eq!(pixel(&framebuffer, x, 10), [255, 0, 0], "column {x}");
        }
        assert_eq!(pixel(&framebuffer, 13, 10), [0, 0, 0], "the far column");
        // Painted left-to-right or right-to-left, the run is the same.
        let mut reversed = Framebuffer::new();
        reversed.draw_line([13, 10], [10, 10], [255, 0, 0]);
        assert_eq!(reversed.rgba, framebuffer.rgba);
        // A diagonal keeps one pixel per step and drops the far one.
        framebuffer.draw_line([0, 0], [5, 5], [0, 255, 0]);
        for step in 0..5 {
            assert_eq!(pixel(&framebuffer, step, step), [0, 255, 0], "step {step}");
        }
        assert_eq!(pixel(&framebuffer, 5, 5), [0, 0, 0]);
        // A vertical run keeps the column left of the segment (the quad's left
        // edge is the one the fill rule keeps) and drops the far row.
        framebuffer.draw_line([20, 30], [20, 34], [0, 0, 255]);
        for y in 30..34 {
            assert_eq!(pixel(&framebuffer, 19, y), [0, 0, 255], "row {y}");
            assert_eq!(pixel(&framebuffer, 20, y), [0, 0, 0], "row {y}");
        }
        assert_eq!(pixel(&framebuffer, 19, 34), [0, 0, 0]);
        // A 3-4-5 diagonal's tie lands on the edge the rule drops on one
        // heading and keeps on the other.
        framebuffer.draw_line([3, 0], [0, 4], [0, 255, 255]);
        assert_eq!(pixel(&framebuffer, 2, 1), [0, 0, 0], "the dropped tie");
        let mut mirrored = Framebuffer::new();
        mirrored.draw_line([0, 0], [3, 4], [0, 255, 255]);
        assert_eq!(pixel(&mirrored, 0, 1), [0, 255, 255], "the kept tie");
        // Off-screen runs neither panic nor paint, and a crossing run paints.
        framebuffer.draw_line([-5, -5], [-1, -1], [255, 255, 255]);
        framebuffer.draw_line([-100, 100], [400, 100], [255, 255, 255]);
        assert_eq!(pixel(&framebuffer, 0, 100), [255, 255, 255]);
    }

    #[test]
    fn a_punched_rect_covers_its_rect_within_the_clip_with_unmasked_art() {
        let replacement = std::sync::Arc::new(crate::hires::Replacement {
            image: Image {
                width: 1,
                height: 1,
                rgba: vec![9; 4],
            },
            frame: [1, 1],
        });
        let mut framebuffer = Framebuffer::new();
        // Outside a replaced draw the rect is left alone.
        framebuffer.punch_rect([0, 0, 4, 4]);
        assert_eq!(&framebuffer.rgba[..4], &[0, 0, 0, 0]);
        framebuffer.record();
        framebuffer.punch_rect([0, 0, 4, 4]);
        assert!(framebuffer.list().unwrap().items.is_empty());

        framebuffer.set_clip_rect(Some([12, 0, 100, 100]));
        framebuffer.draw_replaced(
            replacement.clone(),
            [10.0, 10.0, 14.0, 13.0],
            [0.0, 0.0, 1.0, 1.0],
            [1.0; 3],
            |framebuffer| framebuffer.punch_rect([10, 10, 4, 3]),
        );
        let items = &framebuffer.list().unwrap().items;
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert!(matches!(&item.kind, crate::draw2d::Kind::Art(art)
                if std::sync::Arc::ptr_eq(art, &replacement)));
        assert_eq!(item.rect, [12.0, 10.0, 14.0, 13.0]);
        assert_eq!(item.clip, [12, 10, 14, 13]);
        assert_eq!(item.uv, [0.5, 0.0, 1.0, 1.0]);
        assert_eq!(item.colour, [1.0; 4]);
        assert_eq!(item.map.flags, 0, "the art's own alpha says what shows");
    }

    #[test]
    fn a_replaced_draw_becomes_its_art_where_the_original_draws() {
        let replacement = std::sync::Arc::new(crate::hires::Replacement {
            image: Image {
                width: 1,
                height: 1,
                rgba: vec![9; 4],
            },
            frame: [1, 1],
        });
        let art = Image {
            width: 1,
            height: 1,
            rgba: vec![200, 100, 50, 255],
        };
        // Without a list the art itself draws.
        let mut plain = Framebuffer::new();
        plain.draw_replaced(
            replacement.clone(),
            [0.0, 0.0, 320.0, 240.0],
            [0.0, 0.0, 1.0, 1.0],
            [1.0; 3],
            |framebuffer| framebuffer.draw_background(&art, [0, 0], [255; 3]),
        );
        assert_eq!(&plain.rgba[..4], &[200, 100, 50, 255]);
        assert!(plain.list().is_none());

        // A canvas's 4:3 screen draws 53 columns in; the items land in
        // canvas pixels, cut to the screen's clip.
        let mut canvas = Framebuffer::with_size(426, 240);
        canvas.record();
        canvas.with_screen(|screen| {
            screen.draw_replaced(
                replacement.clone(),
                [0.0, 0.0, 320.0, 240.0],
                [0.0, 0.0, 1.0, 1.0],
                [1.0; 3],
                |framebuffer| framebuffer.draw_background(&art, [0, 0], [255; 3]),
            );
            screen.set_clip_rect(Some([10, 20, 30, 40]));
            screen.draw_replaced(
                replacement.clone(),
                [0.0, 0.0, 64.0, 64.0],
                [0.0, 0.0, 1.0, 1.0],
                [0.5; 3],
                |framebuffer| framebuffer.punch_rect([0, 0, 64, 64]),
            );
            // A replaced draw drawing nothing adds nothing.
            screen.draw_replaced(
                replacement.clone(),
                [0.0, 0.0, 64.0, 64.0],
                [0.0, 0.0, 1.0, 1.0],
                [1.0; 3],
                |_| {},
            );
        });
        let list = canvas.list().unwrap();
        assert_eq!(list.offset, [0, 0]);
        assert_eq!(list.replacing, None);
        assert_eq!(list.items.len(), 2);
        let [background, punched] = [&list.items[0], &list.items[1]];
        assert!(matches!(background.kind, crate::draw2d::Kind::Art(_)));
        assert_eq!(background.rect, [53.0, 0.0, 373.0, 240.0]);
        assert_eq!(background.uv, [0.0, 0.0, 1.0, 1.0]);
        // Kept to the background's texels.
        assert_eq!(
            background.map.flags,
            crate::draw2d::CENTRED | crate::draw2d::MASKED
        );
        assert_eq!(background.map.dst, [53, 0, 320, 240]);
        assert!(matches!(punched.kind, crate::draw2d::Kind::Art(_)));
        assert_eq!(punched.rect, [63.0, 20.0, 93.0, 60.0]);
        assert_eq!(punched.clip, [63, 20, 93, 60]);
        assert_eq!(
            punched.uv,
            [10.0 / 64.0, 20.0 / 64.0, 40.0 / 64.0, 60.0 / 64.0]
        );
        assert_eq!(punched.colour, [0.5, 0.5, 0.5, 1.0]);
    }

    fn identity() -> anim::Mat4x3 {
        anim::Mat4x3 {
            r: [[4096, 0, 0], [0, 4096, 0], [0, 0, 4096]],
            t: [0, 0, 0],
        }
    }

    /// A latched light with a black ambient and no sources: the lit path's
    /// zero shade.
    fn dark_entity_light() -> EntityLight {
        EntityLight {
            ambient: [0.0; 3],
            sources: std::array::from_fn(|_| EntityLightSource {
                dir: [0; 3],
                color: [0; 3],
            }),
            full: 0xFF,
        }
    }

    fn straight_camera() -> Camera {
        Camera {
            view: [[4096, 0, 0], [0, 4096, 0], [0, 0, 4096]],
            trans: [0, 0, 0],
            fov: 200,
            roll: 0,
            screen: [0, 0],
            from: [0, 0, 0],
            look_at: [0, 0, 100],
            mirrored: None,
            view_z_shift: 0,
            near_clip: false,
            centre_only: false,
            stored: None,
        }
    }

    fn solid_texture(pixel: [u8; 4]) -> Texture8 {
        // Index 0 is the colour key, so the fixture samples entry 1.
        Texture8 {
            width: 1,
            height: 1,
            indices: vec![1],
            palettes: vec![[0, 0, 0, 255], pixel],
            stp: Vec::new(),
        }
    }

    /// The standard screen-facing triangle, its plane at view-space Z `z`.
    fn mesh_at(z: i16, reversed: bool) -> Tmd {
        let mut vertices = vec![[0i16, 0, z], [0, -1000, z], [1000, 0, z]];
        if reversed {
            vertices.swap(1, 2);
        }
        Tmd {
            objects: vec![TmdObject {
                vertices,
                normals: vec![[0, 0, 4096]],
                prims: vec![TmdPrim {
                    vertices: [0, 1, 2],
                    normals: [0, 0, 0],
                    uv: [[0, 0]; 3],
                    clut: 0x7800,
                    tsb: 0x80,
                    textured: true,
                    blend: false,
                    mix: PacketMix::Weighted,
                    raw_y: false,
                    flat_color: None,
                    quad: None,
                    uv_nudge: [0; 3],
                }],
                size: DrawSize::Whole,
                screen: None,
            }],
        }
    }

    fn mesh(reversed: bool) -> Tmd {
        mesh_at(1000, reversed)
    }

    /// One textured triangle with its three corners where `corners` says.
    fn triangle_object(corners: [[i16; 3]; 3]) -> TmdObject {
        let mut object = mesh_at(0, false).objects.remove(0);
        object.vertices = corners.to_vec();
        object.prims[0].uv = [[0, 0], [0, 200], [200, 0]];
        object
    }

    /// `collect_triangles` of one object through [`straight_camera`] (`fov`
    /// 200), lit as RE2's rooms (`re2_gain`) or RE1's.
    fn collected(object: &TmdObject, re2: bool) -> Vec<Triangle> {
        let lighting = Lighting {
            ambient: [4095; 3],
            lights: [Light {
                re2_gain: re2.then_some(1),
                ..Light::default()
            }; 3],
        };
        let mut triangles = Vec::new();
        collect_triangles(
            object,
            &identity(),
            &straight_camera(),
            Some(&lighting),
            Some(dark_entity_light()),
            true,
            0,
            [255; 3],
            None,
            None,
            false,
            &mut triangles,
        );
        triangles
    }

    /// `Marni::TransObjectNgTin3_VinsNins` writes `sz = 1 - (H / 2) / z`
    /// with `H / 2` an integer halving: `Marni::Init`'s `H` of 0x104 clips at
    /// 130, and an odd `H` rounds down.
    #[test]
    fn re2s_near_plane_is_half_the_projection_distance() {
        assert_eq!(re2_near_clip(0x104), 130.0);
        assert_eq!(re2_near_clip(0x105), 130.0);
        assert_eq!(re2_near_clip(200), 100.0);
    }

    /// Between `H / 2` and the reference's `2 * H` an RE2 triangle is drawn
    /// whole, where RE1's packet is dropped.
    #[test]
    fn an_re2_triangle_nearer_than_twice_the_focus_is_drawn_whole() {
        let object = triangle_object([[0, 0, 300], [0, -100, 300], [100, 0, 300]]);
        assert!(collected(&object, false).is_empty(), "RE1 drops it");
        let drawn = collected(&object, true);
        assert_eq!(drawn.len(), 1);
        assert_eq!(drawn[0].raster.map(|corner| corner.w), [300.0; 3]);
    }

    /// A triangle across the plane is cut along it: one corner in front of
    /// `H / 2` (100) leaves a triangle, two leave a quad's two fan halves,
    /// each new corner at view Z 100 where its edge crosses, with the texture
    /// taken there. One between the eye and the plane goes.
    #[test]
    fn an_re2_triangle_across_the_near_plane_is_cut_along_it() {
        // Corner 0 at Z 50, the others at 300: the cuts are a fifth of the
        // way along edges 0-1 and 2-0.
        let object = triangle_object([[0, 0, 50], [0, -100, 300], [100, 0, 300]]);
        let cut = collected(&object, true);
        assert_eq!(cut.len(), 2, "a quad's two fan halves");
        let corners: Vec<RasterVertex> = cut.iter().flat_map(|t| t.raster).collect();
        assert!(corners.iter().all(|corner| corner.w >= 100.0));
        let on_plane: Vec<&RasterVertex> = corners.iter().filter(|c| c.w == 100.0).collect();
        assert!(!on_plane.is_empty());
        // The cut on edge 0-1 is at (0, -20, 100) in the stored vertex's
        // space, which the buffer's Y flip puts 40 pixels above the centre
        // (`fov / z` = 2), with v a fifth of the way to 200.
        let edge = on_plane
            .iter()
            .find(|c| c.u == 0.0)
            .expect("the cut on edge 0-1");
        assert_eq!(edge.position, [160.0, 120.0 - 40.0]);
        assert_eq!(edge.v, 40.0);
        let behind = triangle_object([[0, 0, 50], [0, -100, 80], [100, 0, 90]]);
        assert!(
            collected(&behind, true).is_empty(),
            "between the eye and the plane"
        );
        assert!(cut.iter().all(|triangle| triangle.view_depth));
    }

    /// The plane is inclusive (`sz = 0` is kept): a corner exactly on it
    /// leaves the triangle whole.
    #[test]
    fn an_re2_corner_on_the_near_plane_keeps_the_triangle_whole() {
        let object = triangle_object([[0, 0, 100], [0, -100, 300], [100, 0, 300]]);
        let drawn = collected(&object, true);
        assert_eq!(drawn.len(), 1);
        assert_eq!(
            drawn[0].raster.map(|corner| corner.w),
            [100.0, 300.0, 300.0]
        );
    }

    /// An RE 2 part's size narrows it on the screen about its own place, and
    /// its light is the whole part's: `Jh_sort` sets the light's matrix from
    /// the part's turn before it scales the draw's.
    #[test]
    fn a_part_at_a_size_is_drawn_smaller_and_lit_as_the_whole_one() {
        let object = triangle_object([[0, 0, 0], [0, -100, 0], [100, 0, 0]]);
        let lighting = Lighting {
            ambient: [0; 3],
            lights: [Light {
                re2_gain: Some(1),
                ..Light::default()
            }; 3],
        };
        let mut light = dark_entity_light();
        light.sources[0] = EntityLightSource {
            dir: [1200, -3000, -2400],
            color: [0x40; 3],
        };
        let drawn = |size: DrawSize, turn: i32| {
            let object = TmdObject {
                size,
                ..object.clone()
            };
            let joint = anim::Mat4x3 {
                r: anim::rotation_matrix(0, 0, turn),
                t: [0, 0, 1000],
            };
            let mut triangles = Vec::new();
            collect_triangles(
                &object,
                &joint,
                &straight_camera(),
                Some(&lighting),
                Some(light),
                false,
                0,
                [255; 3],
                None,
                None,
                false,
                &mut triangles,
            );
            let [triangle] = &triangles[..] else {
                panic!("one triangle at {size:?}");
            };
            let [at, up, across] = triangle.raster.map(|corner| corner.position);
            let long = |to: [f32; 2]| (to[0] - at[0]).hypot(to[1] - at[1]);
            let shades = triangle.raster.map(|corner| corner.shade);
            ([long(up), long(across)], shades)
        };
        let half = [0x800, 0x1000, 0x1000];
        for turn in [0, 1024] {
            let ([up, across], shades) = drawn(DrawSize::Whole, turn);
            assert!((up - 20.0).abs() < 0.1 && (across - 20.0).abs() < 0.1);
            assert!(shades[0][0] > 0.0);
            let near = |sized: [f32; 2], expected: [f32; 2]| {
                (sized[0] - expected[0]).abs() < 0.1 && (sized[1] - expected[1]).abs() < 0.1
            };
            // Along the part's own X, however it is turned.
            let (sized, lit) = drawn(DrawSize::Own(half), turn);
            assert!(near(sized, [20.0, 10.0]), "{turn}: {sized:?}");
            assert_eq!(lit, shades);
            // Along the room's X, where a quarter turn has the part's Y.
            let (sized, lit) = drawn(DrawSize::Room(half), turn);
            let expected = if turn == 0 {
                [20.0, 10.0]
            } else {
                [10.0, 20.0]
            };
            assert!(near(sized, expected), "{turn}: {sized:?}");
            assert_eq!(lit, shades);
        }
    }

    /// An RE2 door's camera clips what it draws, unlit: `Door_model_init`
    /// types the door's prims 0x158 and `Marni_door_disp0` goes through
    /// `TransObject`, as a body does. Without the flag (RE1's doors) an unlit
    /// packet inside `2 * H` is still dropped whole.
    #[test]
    fn an_re2_door_camera_clips_unlit_models_at_the_near_plane() {
        let object = triangle_object([[0, 0, 50], [0, -100, 300], [100, 0, 300]]);
        let unlit = |near_clip: bool| {
            let camera = Camera {
                near_clip,
                ..straight_camera()
            };
            let mut triangles = Vec::new();
            collect_triangles(
                &object,
                &identity(),
                &camera,
                None,
                None,
                true,
                0,
                [255; 3],
                None,
                None,
                false,
                &mut triangles,
            );
            triangles
        };
        assert!(unlit(false).is_empty(), "RE1's door drops it");
        let cut = unlit(true);
        assert_eq!(cut.len(), 2);
        assert!(
            cut.iter()
                .flat_map(|t| t.raster)
                .all(|corner| corner.w >= 100.0)
        );
        assert!(!crate::door::vm::DoorCamera::default().near_clip);
    }

    /// `Door_init` sets an RE2 door's view with `Set_view`; RE1's keeps its
    /// own.
    #[test]
    fn an_re2_doors_camera_is_set_views() {
        let object = TmdObject::default();
        let frame = |near_clip: bool| {
            let mut frame = door_frame(&object, near_clip, crate::door::vm::DoorShading::default());
            frame.camera.from = [10000, 0, 0];
            frame.camera.to = [0; 3];
            frame
        };
        let camera = door_camera(&frame(true));
        // Its coarse root of 10000 is 9980.
        let view = camera.set_view();
        assert_eq!((view.m[2][0].abs(), view.t[2]), (4104, 10019));
        assert!(camera.near_clip && camera.stored.is_some());
        assert!(door_camera(&frame(false)).stored.is_none());
    }

    /// `ko_joint_trans2` calls `Set_light` on a part with `Be_flg`'s 0x1000:
    /// the lights reach it from where it is, in the colours they have at the
    /// body (`SetColorMatrix` was called for that alone). A shot's light takes
    /// the room's place for it too, and both renderers draw it so.
    #[test]
    fn a_part_lit_from_its_own_place_keeps_the_bodys_colours() {
        let mut lighting = Lighting {
            ambient: [0x800; 3],
            lights: [crate::state::Light::default(); 3],
        };
        lighting.lights[0] = crate::state::Light {
            pos: [0, -2000, 0],
            color: [100; 3],
            radius: 6000,
            re2_gain: Some(1),
            ..Default::default()
        };
        let at = |x| anim::Mat4x3 {
            t: [x, 0, 0],
            ..identity()
        };
        let joints = [at(-1000), at(3000)];
        let texture = solid_texture([255; 4]);
        let mut tmd = mesh_at(1024, false);
        tmd.objects.push(tmd.objects[0].clone());
        let mut mesh = EntityMesh {
            mesh: &tmd,
            texture: &texture,
            joints: &joints,
            tint: [255; 3],
            blend_weight: None,
            joint_blend: false,
            hidden_joints: 0,
            light_pos: Some(joints[0].t),
            per_joint_light: false,
            own_light: None,
            complex_object: None,
            view_z_shift: 0,
            light_rotation: None,
            fixed_light: None,
            joint_colours: NO_JOINT_COLOURS,
            hd_name: None,
            marni: None,
            nearest: false,
        };
        let body = lighting.latched(joints[0].t);
        let there = lighting.latched(joints[1].t);
        assert_ne!(body.sources[0].dir, there.sources[0].dir);
        assert_ne!(body.sources[0].color, there.sources[0].color);
        assert_eq!(mesh.joint_light(1, body), body, "with the body's");

        mesh.own_light = Some(OwnLight {
            joints: 1 << 1,
            lighting,
        });
        assert_eq!(mesh.joint_light(0, body), body, "another part");
        let own = mesh.joint_light(1, body);
        assert_eq!(own.sources[0].dir, there.sources[0].dir);
        assert_eq!(own.sources[0].color, body.sources[0].color);
        assert_eq!(own.ambient, body.ambient);

        let mut shot = lighting;
        shot.lights[0].pos = [3000, -100, 900];
        mesh.light_by(&shot);
        let own = mesh.joint_light(1, body);
        let there = shot.latched(joints[1].t);
        assert_eq!(own.sources[0].dir, there.sources[0].dir);
    }

    /// A shot's light is latched where the room's would be, and not on a
    /// mesh with a light of its own.
    #[test]
    fn a_mesh_is_lit_by_another_light_where_the_rooms_would_be() {
        let mut lighting = Lighting {
            ambient: [0x800; 3],
            lights: [crate::state::Light::default(); 3],
        };
        lighting.lights[2] = crate::state::Light {
            pos: [1000, -2400, 0],
            color: [100; 3],
            radius: 6000,
            ..Default::default()
        };
        let joints = [anim::Mat4x3 {
            t: [500, 0, 0],
            ..identity()
        }];
        let texture = solid_texture([255; 4]);
        let tmd = mesh_at(1024, false);
        let mesh = |light_pos, fixed_light| EntityMesh {
            mesh: &tmd,
            texture: &texture,
            joints: &joints,
            tint: [255; 3],
            blend_weight: None,
            joint_blend: false,
            hidden_joints: 0,
            light_pos,
            per_joint_light: false,
            own_light: None,
            complex_object: None,
            view_z_shift: 0,
            light_rotation: None,
            fixed_light,
            joint_colours: NO_JOINT_COLOURS,
            hd_name: None,
            marni: None,
            nearest: false,
        };
        let mut lit = mesh(Some([2000, 0, 0]), None);
        lit.light_by(&lighting);
        assert_eq!(lit.fixed_light, Some(lighting.latched([2000, 0, 0])));
        let mut lit = mesh(None, None);
        lit.light_by(&lighting);
        assert_eq!(lit.fixed_light, Some(lighting.latched([500, 0, 0])));
        let mut own = mesh(None, Some(FULL_BRIGHT_LIGHT));
        own.light_by(&lighting);
        assert_eq!(own.fixed_light, Some(FULL_BRIGHT_LIGHT));
    }

    /// A corner behind the eye has no screen place; the packet's facing in
    /// view space decides whether it is culled, and the clip keeps what is
    /// past the plane. Taking a corner behind the eye moves the eye to the
    /// plane's other side, so the winding that faced the camera with all
    /// three in front now faces away.
    #[test]
    fn an_re2_triangle_with_a_corner_behind_the_eye_is_culled_and_cut_in_view_space() {
        let facing = [[0, 0, 300], [0, -100, 300], [100, 0, 300]];
        assert_eq!(collected(&triangle_object(facing), true).len(), 1);
        let away = triangle_object([[0, 0, -200], [0, -100, 300], [100, 0, 300]]);
        assert!(
            collected(&away, true).is_empty(),
            "the eye is behind its plane"
        );
        let toward = triangle_object([[0, 0, -200], [100, 0, 300], [0, -100, 300]]);
        let drawn = collected(&toward, true);
        assert_eq!(drawn.len(), 2);
        assert!(
            drawn
                .iter()
                .flat_map(|t| t.raster)
                .all(|corner| corner.w >= 100.0)
        );
    }

    fn render_triangle(reversed: bool) -> Framebuffer {
        let mut framebuffer = Framebuffer::new();
        let lighting = Lighting {
            ambient: [4095; 3],
            lights: [Light::default(); 3],
        };
        framebuffer.draw_model(
            &mesh(reversed),
            &solid_texture([10, 20, 30, 255]),
            &[identity()],
            &straight_camera(),
            &lighting,
        );
        framebuffer
    }

    fn fnv1a(bytes: &[u8]) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for &byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
        }
        hash
    }

    #[test]
    fn rasterizes_a_front_facing_triangle() {
        let framebuffer = render_triangle(false);
        let center = (53 * 320 + 226) * 4;
        // The default ambient 4095 maps to 254, so each channel truncates.
        assert_eq!(&framebuffer.rgba[center..center + 4], &[10, 20, 30, 255]);
        assert_eq!(&framebuffer.rgba[0..4], &[0, 0, 0, 0]);
        let corner = (239 * 320 + 319) * 4;
        assert_eq!(&framebuffer.rgba[corner..corner + 4], &[0, 0, 0, 0]);
    }

    #[test]
    fn culls_a_back_facing_triangle() {
        let framebuffer = render_triangle(true);
        assert!(framebuffer.rgba.iter().all(|&byte| byte == 0));
    }

    #[test]
    fn synthetic_triangle_render_matches_golden_hash() {
        let framebuffer = render_triangle(false);
        assert_eq!(fnv1a(&framebuffer.rgba), 9_570_522_492_068_598_149);
    }

    #[test]
    fn rot_trans_pers_truncates_past_the_centre_and_turns_what_is_behind_over() {
        let camera = straight_camera();
        let view = crate::player2::Matrix {
            m: [[0x1000, 0, 0], [0, 0x1000, 0], [0, 0, 0x1000]],
            t: [0; 3],
        };
        assert_eq!(
            camera.rot_trans_pers(&view, [0, 0, 1000]),
            ([160, 120], 1000)
        );
        // Half a pixel to either side of the centre: 160.5 and 159.5.
        let half = 1000 / (2 * camera.fov);
        let ([right, _], _) = camera.rot_trans_pers(&view, [half, 0, 1000]);
        let ([left, _], _) = camera.rot_trans_pers(&view, [-half, 0, 1000]);
        assert_eq!([left, right], [159, 160]);
        // The product comes first: -119 exactly, which a division before it
        // would make a little more than.
        let wide = Camera { fov: 700, ..camera };
        assert_eq!(wide.rot_trans_pers(&view, [-102, 0, 600]).0[0], 41);
        // Inside the near plane, and at the eye and behind it.
        let ([x, _], z) = camera.rot_trans_pers(&view, [10, 0, 10]);
        assert_eq!((x, z), (160 + camera.fov, 10));
        assert_eq!(
            camera.rot_trans_pers(&view, [1, 0, 0]).0[0],
            160 + camera.fov
        );
        let ([x, _], z) = camera.rot_trans_pers(&view, [10, 0, -10]);
        assert_eq!((x, z), (160 - camera.fov, -10));
    }

    /// A monitor's screen is a sprite packet: whole pixels at one depth, its
    /// texels nearest and unlit. Off, it is its last picture dimmed, or nothing
    /// if it has had none.
    #[test]
    fn an_re2_screen_is_drawn_as_a_flat_strip() {
        use crate::col_chg2::{Picture, Screen};
        let object = TmdObject {
            vertices: vec![
                [-300, -200, 0],
                [300, 200, 400],
                [300, -200, 400],
                [-300, 200, 0],
            ],
            ..TmdObject::default()
        };
        let joint = anim::Mat4x3 {
            r: [[4096, 0, 0], [0, 4096, 0], [0, 0, 4096]],
            t: [0; 3],
        };
        let uv = [[0, 0x1F], [0x40, 0], [0x40, 0x1F], [0, 0]];
        let mut screen = Screen {
            picture: Picture::Cut { row: 1, uv },
            corners: [0, 3, 2, 1],
            half: true,
            last: Some((1, uv)),
        };
        let mut camera = straight_camera();
        camera.from = [0, 0, -3001];
        camera.look_at = [0, 0, 0];
        let drawn = |screen| {
            let mut triangles = Vec::new();
            collect_screen(&object, screen, &joint, &camera, 2, &mut triangles);
            triangles
        };
        let triangles = drawn(screen);
        assert_eq!(triangles.len(), 2);
        let view = camera.set_view();
        let places = screen.corners.map(|vertex| {
            let point = object.vertices[usize::from(vertex)].map(i32::from);
            camera.rot_trans_pers(&view, point)
        });
        let depth = places.map(|(_, z)| z >> 2).iter().sum::<i32>() / 4 * 4;
        for (triangle, strip) in triangles.iter().zip([[0, 1, 2], [1, 3, 2]]) {
            for (vertex, corner) in triangle.raster.iter().zip(strip) {
                assert_eq!(vertex.position, places[corner].0.map(|at| at as f32));
                assert_eq!(vertex.w, depth as f32);
                let texel = uv[usize::from(screen.corners[corner])];
                assert_eq!([vertex.u, vertex.v], texel.map(f32::from));
                assert_eq!(vertex.shade, [1.0; 3]);
            }
            assert!(!triangle.filtered && triangle.blend && triangle.flat.is_none());
            assert_eq!((triangle.palette_row, triangle.texture), (1, 2));
        }
        screen.picture = Picture::Off;
        let off = drawn(screen);
        assert_eq!(off.len(), 2);
        for (triangle, lit) in off.iter().zip(&triangles) {
            assert_eq!((triangle.palette_row, triangle.flat), (1, None));
            assert_eq!(triangle.raster[1].u, lit.raster[1].u);
            assert_eq!(triangle.raster[0].shade, [16.0 / 255.0; 3]);
        }
        screen.last = None;
        assert!(drawn(screen).is_empty());
    }

    /// `Set_view` for 3000 across, 4000 along and 12000 down. The square
    /// roots are coarse: 4990 for the floor's 5000 and 12992 for 13000.
    #[test]
    fn set_view_is_the_cuts_two_turns() {
        let mut camera = straight_camera();
        camera.from = [100, 200, 300];
        camera.look_at = [3100, 12200, 4300];
        let view = camera.set_view();
        assert_eq!(
            view.m,
            [[3283, 0, -2462], [-2274, 1573, -3033], [945, 3783, 1260]]
        );
        assert_eq!(view.t, [100, 200, -301]);
        // What it looks at is in the middle, and a little too far away.
        let place = camera.rot_trans_pers(&view, camera.look_at);
        assert_eq!(place, ([160, 119], 13004));
    }

    /// An RE 2 cut's models go through `Set_view`'s matrix, as its effects
    /// do, and `CompMatrix` floors each sum with the Y down.
    #[test]
    fn an_re2_cuts_models_go_through_set_views_matrix() {
        let cut = Cut {
            pos: [100, 200, 300],
            look_at: [3100, 12200, 4300],
            fov: 208,
            ..Cut::default()
        };
        let camera = Camera::from_re2_cut(&cut);
        assert!(camera.centre_only);
        let view = camera.set_view();
        let part = crate::player2::Matrix {
            m: crate::player2::rot_matrix([0x123, 0x456, -0x321]),
            t: [1234, 5678, 910],
        };
        let y_up = |m: [[i16; 3]; 3]| crate::player2::flip_y(m.map(|row| row.map(i32::from)));
        let joint = anim::Mat4x3 {
            r: y_up(part.m),
            t: part.t,
        };
        let expected = view.comp(&part);
        let (rotation, translation) = ref_composed(&camera, &joint);
        assert_eq!(rotation.map(|row| row.map(i32::from)), y_up(expected.m));
        assert_eq!(translation, expected.t);
        // Its reflection is `Set_view`'s of the reflected points, the X row
        // turned over (`Mirror_matrix_set`).
        let mirrored = camera.mirrored(0, 50);
        let mut turned = Camera::from_set_view([0, 200, 300], [-3000, 12200, 4300], 208).set_view();
        turned.m[0] = turned.m[0].map(i16::wrapping_neg);
        turned.t[0] = -turned.t[0];
        assert_eq!(ref_composed(&mirrored, &joint).1, turned.comp(&part).t);
        assert!(mirrored.centre_only);
        // A part's size scales the columns of that, each product rounded
        // toward zero, or the rows of the part's own, each floored.
        let size = [0xC01, 0x234, 0x1801];
        let (own, place) = sized_composed(&camera, &joint, DrawSize::Own(size));
        assert_eq!(place, expected.t);
        let [x, y, z] = size.map(i32::from);
        for (own, row) in own.into_iter().zip(rotation.map(|row| row.map(i32::from))) {
            let scaled = [
                row[0] * x / 0x1000,
                row[1] * y / 0x1000,
                row[2] * z / 0x1000,
            ];
            assert_eq!(own.map(i32::from), scaled);
        }
        let mut flat = part;
        for (row, size) in flat.m.iter_mut().zip([x, y, z]) {
            *row = row.map(|entry| ((i32::from(entry) * size) >> 12) as i16);
        }
        let (room, place) = sized_composed(&camera, &joint, DrawSize::Room(size));
        assert_eq!(room.map(|row| row.map(i32::from)), y_up(view.comp(&flat).m));
        assert_eq!(place, expected.t);
    }

    #[test]
    fn project_rejects_points_behind_the_near_plane() {
        let camera = straight_camera();
        assert_eq!(camera.project([0, 0, 399]), None);
        assert_eq!(camera.project([0, 0, 400]), Some([160, 120]));
        assert_eq!(camera.project([0, 0, -10]), None);
    }

    #[test]
    fn project_truncates_toward_zero_for_both_signs() {
        // With fov 200 and vz 1000 the focal term is `vx / 5`, so the quotient
        // is hand-computable. `8 / 5 = 1.6` truncates to 1 (round-to-nearest
        // would give 2) and `-8 / 5 = -1.6` truncates to -1 (flooring would
        // give -2).
        let camera = straight_camera();
        assert_eq!(camera.project([8, -8, 1000]), Some([161, 121]));
        assert_eq!(camera.project([-8, 8, 1000]), Some([159, 119]));
        assert_eq!(camera.project([7, -7, 1000]), Some([161, 121]));
        // `-14 / 5 = -2.8` truncates to -2 (flooring would give -3).
        assert_eq!(camera.project([-14, 14, 1000]), Some([158, 118]));

        // A non-zero screen-shake offset is added after the truncation.
        let mut shaken = straight_camera();
        shaken.screen = [1, -1];
        assert_eq!(shaken.project([8, -8, 1000]), Some([162, 120]));
    }

    /// Each corner of a flat quad is on the whole pixel its own is chopped to,
    /// all at one depth, and both triangles show whichever way they turn.
    #[test]
    fn a_flat_quads_corners_are_whole_pixels_at_one_depth() {
        let cut = Cut {
            pos: [4068, -4680, -26694],
            look_at: [5076, -2160, -20106],
            fov: 208,
            ..Cut::default()
        };
        let camera = Camera::from_re2_cut(&cut);
        // Room 40A's water and its cell 4.
        let joint = anim::Mat4x3 {
            r: [[4096, 0, 0], [0, 4096, 0], [0, 0, 4096]],
            t: [-3600, -1620, -21600],
        };
        let corners = [
            [10800, 0, 0],
            [12600, 0, 0],
            [10800, 0, 1800],
            [12600, 0, 1800],
        ];
        let projection = RefProjection::new(&camera, &joint, DrawSize::Whole);
        let seen = |[x, y, z]: [i16; 3]| {
            let view = projection.view([f64::from(x), -f64::from(y), f64::from(z)]);
            (projection.screen(view), view[2])
        };
        let own = corners.map(seen);
        let mean = own.iter().map(|(_, z)| z).sum::<f64>() / 4.0;
        for narrow in [false, true] {
            let quad = flat_quad(&camera, &joint, corners, narrow).unwrap();
            for (corner, (&at, (place, _))) in quad.corners.iter().zip(own).enumerate() {
                let (screen, depth) = seen(at);
                assert!((depth - mean).abs() < 2.0, "{depth} {mean}");
                let mut want = place.map(f32::trunc);
                if narrow && corner == 3 {
                    want[0] = own[2].0[0].trunc();
                }
                let off = [screen[0] - want[0], screen[1] - want[1]];
                assert!(off.iter().all(|off| off.abs() < 0.1), "{corner} {off:?}");
            }
            for fan in quad.fans {
                let [[x0, y0], [x1, y1], [x2, y2]] = fan.map(|corner| seen(quad.corners[corner]).0);
                let area = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0);
                assert!(faces_camera(f64::from(area)), "{narrow} {fan:?}");
            }
        }
    }

    #[test]
    fn from_cut_centres_the_look_at_point() {
        let cut = Cut {
            pos: [0, 0, 0],
            look_at: [0, 0, 1000],
            fov: 200,
            ..Cut::default()
        };
        let camera = Camera::from_cut(&cut);
        assert_eq!(camera.project([0, 0, 1000]), Some([160, 120]));

        let cut = Cut {
            pos: [0, 0, -1000],
            look_at: [0, 0, 0],
            fov: 200,
            ..Cut::default()
        };
        let camera = Camera::from_cut(&cut);
        assert_eq!(camera.project([0, 0, 0]), Some([160, 120]));

        // A diagonal cut: the fixed-point basis still maps the look-at to the
        // exact centre.
        let cut = Cut {
            pos: [0, 0, 0],
            look_at: [1000, 0, 1000],
            fov: 200,
            ..Cut::default()
        };
        let camera = Camera::from_cut(&cut);
        assert_eq!(camera.project([1000, 0, 1000]), Some([160, 120]));
    }

    #[test]
    fn a_nineteen_degree_roll_maps_the_screen_axes() {
        // 19 degrees in the game's 12-bit angle units.
        let camera = Camera::from_points_rolled([0, 0, 0], [0, 0, 1000], 200, 216);
        assert_eq!(camera.roll, 216);
        // The unrolled camera puts the world +X axis on the screen's positive
        // X axis (0 degrees from the centre) and the world -Y axis straight
        // up (-90 degrees). The roll swings both by +19 degrees.
        let angle = |point: [i32; 2]| {
            f64::from(point[1] - CENTER_Y)
                .atan2(f64::from(point[0] - CENTER_X))
                .to_degrees()
        };
        let right = camera.project([10_000, 0, 4000]).unwrap();
        let up = camera.project([0, -10_000, 4000]).unwrap();
        assert!(
            (angle(right) - 19.0).abs() < 1.0,
            "+X axis at {right:?} ({} deg)",
            angle(right)
        );
        assert!(
            (angle(up) + 71.0).abs() < 1.0,
            "-Y axis at {up:?} ({} deg)",
            angle(up)
        );

        // No roll: the same points keep their axes.
        let plain = Camera::from_points([0, 0, 0], [0, 0, 1000], 200);
        assert!(angle(plain.project([10_000, 0, 4000]).unwrap()).abs() < 1e-9);
        assert!((angle(plain.project([0, -10_000, 4000]).unwrap()) + 90.0).abs() < 1e-9);
    }

    #[test]
    fn from_cut_survives_degenerate_look_at() {
        let cut = Cut {
            pos: [5, 5, 5],
            look_at: [5, 5, 5],
            fov: 200,
            ..Cut::default()
        };
        let camera = Camera::from_cut(&cut);
        assert_eq!(camera.project([5, 5, 500]), Some([160, 120]));
    }

    #[test]
    fn blit_clips_out_of_bounds_images() {
        let mut image = Image {
            width: 400,
            height: 300,
            rgba: Vec::with_capacity(400 * 300 * 4),
        };
        for y in 0..300u32 {
            for x in 0..400u32 {
                image
                    .rgba
                    .extend_from_slice(&[(x % 256) as u8, (y % 256) as u8, 7, 255]);
            }
        }

        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&image);

        assert_eq!((framebuffer.width, framebuffer.height), (320, 240));
        assert_eq!(&framebuffer.rgba[0..4], &[0, 0, 7, 255]);
        let corner = (239 * 320 + 319) * 4;
        assert_eq!(&framebuffer.rgba[corner..corner + 4], &[63, 239, 7, 255]);
        let source = (239 * 400 + 319) * 4;
        assert_eq!(
            &image.rgba[source..source + 4],
            &framebuffer.rgba[corner..corner + 4]
        );
    }

    #[test]
    fn blit_handles_truncated_images() {
        let image = Image {
            width: 320,
            height: 240,
            rgba: vec![9; 320 * 4 + 8],
        };
        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&image);
        assert_eq!(&framebuffer.rgba[0..4], &[9, 9, 9, 9]);
        let second_row = 320 * 4;
        assert_eq!(&framebuffer.rgba[second_row..second_row + 4], &[0, 0, 0, 0]);
    }

    #[test]
    fn apply_matrix_sv_rounds_the_summed_products_once() {
        // Each half-unit product truncates to zero on its own; their sum is a
        // whole unit. Y is negated on the way in and out.
        let m = [[1, 1, 0], [0, 1, 1], [-1, 0, -1]];
        assert_eq!(apply_matrix_sv(&m, [2048, -2048, 2048]), [1, -1, -1]);
    }

    #[test]
    fn set_views_camera_is_the_originals_matrix_with_its_coarse_lengths() {
        // The gallery's two views as the original's `Sp_matrix` and its
        // translation held them, with the Y row negated as a camera stores
        // it. The level one looks along X, 4900 away by a length read 4884.
        let level = Camera::from_set_view([5000, -1500, -700], [100, -1500, -700], 300);
        assert_eq!(level.view, [[0, 0, 4109], [0, -4096, 0], [-4109, 0, 0]]);
        assert_eq!(level.trans, [702, -1500, 5015]);
        assert_eq!(level.fov, 300);
        // A model is projected through the matrix itself, in the Y-up form
        // of a part's, and the translation as the original has it.
        assert_eq!(
            ref_camera(&level),
            (
                [[0, 0, 4109], [0, 4096, 0], [-4109, 0, 0]],
                [702, 1500, 5015]
            )
        );
        let raised = Camera::from_set_view([5000, -1800, -1000], [1000, -1000, -400], 300);
        assert_eq!(
            raised.view,
            [[608, 0, 4056], [-792, -4039, 119], [-4000, 800, 599]]
        );
        assert_eq!(raised.trans, [248, -779, 5380]);
        assert_eq!(
            ref_camera(&raised),
            (
                [[608, 0, 4056], [-792, 4039, 119], [-4000, -800, 599]],
                [248, 779, 5380]
            )
        );
        // It is the room camera's view but for those lengths.
        let room = Camera::from_points([5000, -1800, -1000], [1000, -1000, -400], 300);
        for (row, other) in raised.view.iter().zip(&room.view) {
            for (value, other) in row.iter().zip(other) {
                assert!((value - other).abs() <= 32, "{raised:?} {room:?}");
            }
        }
        // Straight down there is no yaw, and nowhere at all no view.
        let down = Camera::from_set_view([0, -1024, 0], [0, 0, 0], 300);
        assert_eq!(down.view, [[4096, 0, 0], [0, 0, 4096], [0, 4096, 0]]);
        assert_eq!(down.trans, [0, 0, 1024]);
        let nowhere = Camera::from_set_view([7, 8, 9], [7, 8, 9], 300);
        assert_eq!(nowhere.view, [[4096, 0, 0], [0, 0, 0], [0, 0, 0]]);
        // Lengths past a short's wrap, and the matrix keeps the low 16 bits
        // of each sum: the translation is made from those.
        let wrapped = Camera::from_set_view([4096, 0, 0], [69633, 65538, 0], 300);
        let (matrix, trans) = ref_camera(&wrapped);
        assert_eq!(matrix[1][0], -23256);
        assert_eq!(trans[1], -23256);
        assert_eq!(wrapped.view[1][0], -23256);
        assert_eq!(wrapped.trans[1], 23256);
        // The translation's own sums wrap at 32 bits before they are
        // floored: 4096 * -524289 is 2147479552 there.
        let far = Camera::from_set_view([524289, 0, 0], [524289, 0, 4096], 300);
        assert_eq!(far.view, [[4096, 0, 0], [0, -4096, 0], [0, 0, 4096]]);
        assert_eq!(far.trans, [524287, 0, 0]);
        // A sine of -0x8000 is its own negation in a short. Here the pitch's
        // is, over a length the table reads as 10932, and the yaw's sine is
        // 3673: the product is -0x8000 * 3673 and not its opposite.
        let steep = Camera::from_set_view([0, 0, 0], [1000, -262370, 500], 300);
        assert_eq!(ref_camera(&steep).0[1][0], 29384);
        assert_eq!(steep.view[1][0], 29384);
        for row in wrapped.view {
            for value in row {
                assert_eq!(value, i32::from(value as i16));
            }
        }
        // Nothing a script can ask for is more than the arithmetic holds.
        for far in [i32::MIN, i32::MAX] {
            let _ = Camera::from_set_view([far; 3], [far.wrapping_add(7), 0, far], far);
            let _ = Camera::from_set_view([0; 3], [far; 3], far);
            let camera = Camera::from_view(anim::IDENTITY_MATRIX, [far; 3], far);
            let _ = ref_camera(&camera);
        }
    }

    #[test]
    fn lighting_copies_the_room_state() {
        let room = RoomState {
            ambient: [1, 2, 3],
            lights: [Light {
                pos: [4, 5, 6],
                color: [7, 8, 9],
                kind: 1,
                radius: 10,
                re2_gain: None,
            }; 3],
            ..RoomState::default()
        };
        let lighting = Lighting::from_room(&room);
        assert_eq!(lighting.ambient, [1, 2, 3]);
        assert_eq!(lighting.lights[0].pos, [4, 5, 6]);
    }

    #[test]
    #[ignore = "requires a real RE1 installation via ARKLAY_RE1_ROOT"]
    fn renders_real_player_model() {
        let Ok(root) = std::env::var("ARKLAY_RE1_ROOT") else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        let path = ["JPN", ""]
            .iter()
            .map(|prefix| root.join(prefix).join("ENEMY").join("CHAR11.EMD"))
            .find(|candidate| candidate.is_file());
        let Some(path) = path else {
            panic!("CHAR11.EMD not found under {}", root.display());
        };

        let data = std::fs::read(&path).unwrap();
        let emd = crate::emd::parse(&data).unwrap();
        let joints = vec![identity(); 15];
        let camera = Camera::from_cut(&Cut {
            pos: [0, 0, -4000],
            look_at: [0, 0, 0],
            fov: 221,
            ..Cut::default()
        });
        let lighting = Lighting {
            ambient: [4095; 3],
            lights: [Light::default(); 3],
        };

        let mut first = Framebuffer::new();
        first.draw_model(&emd.mesh, &emd.texture, &joints, &camera, &lighting);
        let mut second = Framebuffer::new();
        second.draw_model(&emd.mesh, &emd.texture, &joints, &camera, &lighting);

        assert_eq!(first.rgba, second.rgba, "two renders differ");
        let visible = first
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[0] != 0 || pixel[1] != 0 || pixel[2] != 0)
            .count();
        println!("CHAR11 non-black pixels: {visible}");
        assert!(visible > 1000, "model is not visible: {visible} pixels");
    }

    #[test]
    fn fixed_mul_uses_the_ps1_y_sign_conjugation() {
        // RotMatrix(0x400, 0, 0) is [[4095, 0, 0], [0, 0, 4095], [0, -4095, 0]].
        let joint = anim::Mat4x3 {
            r: [[4095, 0, 0], [0, 0, 4095], [0, -4095, 0]],
            t: [10, 20, 30],
        };

        // The vertex's Y is negated before the rotation and the rotation's Y
        // negated again before the translation is added, so the pitched joint
        // maps +Z to -Y (a plain product would map it to +Y).
        assert_eq!(fixed_mul(&joint, [0, 0, 100]), [10, -79, 30]);
    }

    #[test]
    #[ignore = "requires a real RE1 installation via ARKLAY_RE1_ROOT"]
    fn real_walk_pose_matches_the_original_projection() {
        let Ok(root) = std::env::var("ARKLAY_RE1_ROOT") else {
            return;
        };
        let data = std::fs::read(format!("{root}/JPN/ENEMY/CHAR11.EMD")).unwrap();
        let emd = crate::emd::parse(&data).unwrap();

        // CHAR11 keyframe 55 (a walk pose), entity at (5000, 0, 5000) facing
        // yaw 0, projected through ROOM1001 cut 0 (pos 3960,-3132,11538,
        // look-at 5274,-2430,5652, fov 221). The expected screen pixels are
        // the original's own pipeline output.
        let entity = anim::entity_matrix([5000, 0, 5000], 0);
        let joints = anim::joint_matrices(&emd.skeleton, &emd.keyframes[55], &entity);
        let camera = Camera::from_cut(&Cut {
            pos: [3960, -3132, 11538],
            look_at: [5274, -2430, 5652],
            fov: 221,
            ..Cut::default()
        });

        let expected = [
            (0usize, 0usize, 169i32, 137i32),
            (0, 1, 168, 138),
            (0, 2, 177, 138),
            (0, 3, 173, 127),
            (9, 0, 172, 137),
            (14, 3, 173, 143),
        ];
        for (object, vertex, expected_x, expected_y) in expected {
            let world = fixed_mul(&joints[object], emd.mesh.objects[object].vertices[vertex]);
            let screen = camera.project(world).unwrap();
            assert!(
                (screen[0] - expected_x).abs() <= 1 && (screen[1] - expected_y).abs() <= 1,
                "object {object} vertex {vertex}: got {screen:?}, expected ({expected_x}, {expected_y})"
            );
        }
    }

    fn room() -> RoomId {
        RoomId {
            stage: 1,
            room: 0,
            player_flag: 0,
            mansion2: false,
        }
    }

    fn solid_image(width: u32, height: u32, color: [u8; 4]) -> Image {
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for _ in 0..width * height {
            rgba.extend_from_slice(&color);
        }
        Image {
            width,
            height,
            rgba,
        }
    }

    fn mask_sprite(pos: (i32, i32), pos_data: u16, group: u8) -> crate::mask::MaskSprite {
        crate::mask::MaskSprite {
            uv: (0, 0),
            pos,
            size: (1, 1),
            pos_data,
            flags: 0,
            group,
        }
    }

    fn scene_triangle(key: u32) -> SceneItem<'static> {
        SceneItem::Triangle(Triangle {
            raster: std::array::from_fn(|_| RasterVertex {
                position: [0.0; 2],
                w: 1.0,
                u: 0.0,
                v: 0.0,
                shade: [0.0; 3],
            }),
            depth: f64::from(key),
            key,
            texture: 0,
            palette_row: 0,
            flat: None,
            blend: false,
            blend_weight: None,
            mix: PacketMix::Weighted,
            uv_nudge: [0; 3],
            view_depth: false,
            filtered: false,
            page_x: 0,
            marni: None,
            queue_key: 0.0,
            marni_half: 0.0,
        })
    }

    /// Draw one triangle against a freshly cleared depth buffer.
    fn rasterize_alone(framebuffer: &mut Framebuffer, texture: &Texture8, triangle: &Triangle) {
        let mut depth = framebuffer.depth_buffer();
        let page = KnockoutTwins::default().get(texture, triangle);
        framebuffer.rasterize(texture, triangle, page, &mut depth);
    }

    fn framebuffer_pixel(framebuffer: &Framebuffer, x: usize, y: usize) -> [u8; 4] {
        let offset = (y * framebuffer.width as usize + x) * 4;
        framebuffer.rgba[offset..offset + 4].try_into().unwrap()
    }

    /// The Plant 42 flower body's `MulMatrix0(g_lightMatrix, identity)` reads
    /// both operands before it writes, so the body draws under all three
    /// latched lights as they are; a light rotation turns each row.
    #[test]
    fn a_mesh_without_a_light_rotation_keeps_every_latched_light() {
        let texture = solid_texture([255; 4]);
        let mesh = mesh_at(1024, false);
        let joints = [identity()];
        let mut body = EntityMesh {
            mesh: &mesh,
            texture: &texture,
            joints: &joints,
            tint: [255; 3],
            blend_weight: None,
            joint_blend: false,
            hidden_joints: 0,
            light_pos: None,
            per_joint_light: false,
            own_light: None,
            complex_object: None,
            view_z_shift: 0,
            light_rotation: None,
            fixed_light: None,
            joint_colours: NO_JOINT_COLOURS,
            hd_name: None,
            marni: None,
            nearest: false,
        };
        let dirs = [[1000, -2000, 3000], [-3000, 500, 1500], [200, 4000, -800]];
        let mut latched = dark_entity_light();
        for (source, dir) in latched.sources.iter_mut().zip(dirs) {
            source.dir = dir;
            source.color = [0x80; 3];
        }
        assert_eq!(body.primary_light(latched), latched);

        // A quarter turn about Y: each row's (x, y, z) becomes (-z, y, x).
        body.light_rotation = Some([[0, 0, 4096], [0, 4096, 0], [-4096, 0, 0]]);
        let turned = body.primary_light(latched);
        for (source, [x, y, z]) in turned.sources.iter().zip(dirs) {
            assert_eq!(source.dir, [-z, y, x]);
        }
    }

    #[test]
    fn triangle_keys_use_the_mask_ordering_table_scale() {
        assert_eq!(triangle_depth_key(-5.0), 0);
        assert_eq!(triangle_depth_key(0.0), 0);
        assert_eq!(triangle_depth_key(6080.0), 6080);
        assert_eq!(triangle_depth_key(6080.4), 6080);
        assert_eq!(triangle_depth_key(6080.5), 6080);
        assert_eq!(triangle_depth_key(6080.99), 6080);
        assert_eq!(triangle_depth_key(f64::INFINITY), u32::MAX);
    }

    #[test]
    fn a_sprite_paints_before_a_triangle_only_when_strictly_farther() {
        // The original flushes a queued scene sprite ahead of a triangle only
        // while the sprite's key is greater than the triangle's float mean
        // view Z: a blood cell at 1000 goes under a triangle at 999.6, but
        // over one at exactly 1000 or anywhere in 1000..1001.
        let triangle = |depth: f64| {
            let SceneItem::Triangle(mut triangle) = scene_triangle(0) else {
                unreachable!()
            };
            triangle.depth = depth;
            triangle.key = triangle_depth_key(depth);
            triangle
        };
        let effect = |key: u32| {
            SceneItem::Effect(EffectQuad {
                key,
                ..effect_quad(0, [0, 0], [1, 1], [255; 3], 0)
            })
        };
        let effect_first = |depth: f64, key: u32| {
            matches!(
                scene_order(vec![triangle(depth)], vec![effect(key)])[0],
                SceneItem::Effect(_)
            )
        };
        assert!(effect_first(999.6, 1000));
        assert!(effect_first(998.99, 999));
        assert!(!effect_first(1000.0, 1000));
        assert!(!effect_first(1000.5, 1000));
        assert!(!effect_first(999.9, 999));

        // A ground shadow and a mask are queued sprites too: a tie paints
        // them after the triangle, and equal-key sprites keep the queue order
        // (shadows, then effects, then masks).
        let page = solid_image(1, 1, [0; 4]);
        let shadow = SceneItem::Shadow(ShadowPoly {
            key: 1000,
            queue_key: 0.0,
            triangles: Vec::new(),
            texture: &page,
        });
        let mask = SceneItem::Mask(MaskQuad {
            z: None,
            key: 1000,
            uv: (0, 0),
            pos: (0, 0),
            size: (1, 1),
        });
        let order = scene_order(vec![triangle(1000.25)], vec![shadow, effect(1000), mask]);
        assert!(matches!(order[0], SceneItem::Triangle(_)));
        assert!(matches!(order[1], SceneItem::Shadow(_)));
        assert!(matches!(order[2], SceneItem::Effect(_)));
        assert!(matches!(order[3], SceneItem::Mask(_)));
    }

    #[test]
    fn two_mesh_ties_keep_submission_order_and_masks_paint_last() {
        // Both meshes carry the same triangle at the same depth. The stable
        // far-to-near sort must keep the slice order, so the second mesh's
        // green texture paints over the first's red. `engine::render_frame`
        // relies on this: it submits the NPC meshes first and the player last,
        // so at an exact tie the player wins, exactly like the original's
        // entity-then-player render loop.
        let red = solid_texture([255, 0, 0, 255]);
        let green = solid_texture([0, 255, 0, 255]);
        let mesh0 = mesh_at(1024, false);
        let mesh1 = mesh_at(1024, false);
        let joints = [identity()];
        let meshes = [
            EntityMesh {
                mesh: &mesh0,
                texture: &red,
                joints: &joints,
                tint: [255; 3],
                blend_weight: None,
                joint_blend: false,
                hidden_joints: 0,
                light_pos: None,
                per_joint_light: false,
                own_light: None,
                complex_object: None,
                view_z_shift: 0,
                light_rotation: None,
                fixed_light: None,
                joint_colours: NO_JOINT_COLOURS,
                hd_name: None,
                marni: None,
                nearest: false,
            },
            EntityMesh {
                mesh: &mesh1,
                texture: &green,
                joints: &joints,
                tint: [255; 3],
                blend_weight: None,
                joint_blend: false,
                hidden_joints: 0,
                light_pos: None,
                per_joint_light: false,
                own_light: None,
                complex_object: None,
                view_z_shift: 0,
                light_rotation: None,
                fixed_light: None,
                joint_colours: NO_JOINT_COLOURS,
                hd_name: None,
                marni: None,
                nearest: false,
            },
        ];
        let lighting = Lighting {
            ambient: [4095; 3],
            lights: [Light::default(); 3],
        };

        let mut tied = Framebuffer::new();
        draw_gameplay_scene(
            &mut tied,
            None,
            &meshes,
            &[],
            &straight_camera(),
            &lighting,
            None,
        );
        assert_eq!(framebuffer_pixel(&tied, 180, 100), [0, 254, 0, 255]);

        // A mask whose key also ties both triangles paints after them, so it
        // wins the tie and samples its own page.
        let cut = Cut {
            masks: vec![crate::mask::MaskSprite {
                uv: (0, 0),
                pos: (170, 90),
                size: (20, 20),
                pos_data: 64,
                flags: 0,
                group: 1,
            }],
            mask_active: 1,
            ..Cut::default()
        };
        let page = solid_image(20, 20, [9, 8, 7, 255]);
        let layer = MaskLayer::new(room(), 0, &cut, &page);
        let mut masked = Framebuffer::new();
        draw_gameplay_scene(
            &mut masked,
            None,
            &meshes,
            &[],
            &straight_camera(),
            &lighting,
            Some(&layer),
        );
        assert_eq!(framebuffer_pixel(&masked, 180, 100), [9, 8, 7, 255]);
    }

    #[test]
    fn equal_depth_object_item_character_meshes_keep_the_submission_order() {
        // `engine::render_frame` submits the room objects, then the room items,
        // then the NPC/player meshes; the stable far-to-near sort keeps an
        // exact tie in that order, so a character paints over an item and an
        // item over an object.
        let red = solid_texture([255, 0, 0, 255]);
        let green = solid_texture([0, 255, 0, 255]);
        let blue = solid_texture([0, 0, 255, 255]);
        let mesh0 = mesh_at(1024, false);
        let joints = [identity()];
        fn entity<'a>(
            mesh: &'a Tmd,
            texture: &'a Texture8,
            joints: &'a [anim::Mat4x3],
        ) -> EntityMesh<'a> {
            EntityMesh {
                mesh,
                texture,
                joints,
                tint: [255; 3],
                blend_weight: None,
                joint_blend: false,
                hidden_joints: 0,
                light_pos: None,
                per_joint_light: false,
                own_light: None,
                complex_object: None,
                view_z_shift: 0,
                light_rotation: None,
                fixed_light: None,
                joint_colours: NO_JOINT_COLOURS,
                hd_name: None,
                marni: None,
                nearest: false,
            }
        }
        let lighting = Lighting {
            ambient: [4095; 3],
            lights: [Light::default(); 3],
        };

        // Object then item: the item (later) paints over the object.
        let mut object_item = Framebuffer::new();
        let meshes = [
            entity(&mesh0, &red, &joints),
            entity(&mesh0, &green, &joints),
        ];
        draw_gameplay_scene(
            &mut object_item,
            None,
            &meshes,
            &[],
            &straight_camera(),
            &lighting,
            None,
        );
        assert_eq!(framebuffer_pixel(&object_item, 180, 100), [0, 254, 0, 255]);

        // Object, item then character: the character wins the tie.
        let mut all = Framebuffer::new();
        let meshes = [
            entity(&mesh0, &red, &joints),
            entity(&mesh0, &green, &joints),
            entity(&mesh0, &blue, &joints),
        ];
        draw_gameplay_scene(
            &mut all,
            None,
            &meshes,
            &[],
            &straight_camera(),
            &lighting,
            None,
        );
        assert_eq!(framebuffer_pixel(&all, 180, 100), [0, 0, 254, 255]);
    }

    #[test]
    fn screen_shake_tilts_the_object_matrix() {
        let mut camera = straight_camera();
        camera.fov = 207;
        assert_eq!(shake_tilt(&camera), None);
        // Offset (161, 121) with f = 207, as `FUN_0048cc50` builds it.
        camera.screen = [1, 1];
        let tilt = shake_tilt(&camera).expect("a shaken screen tilts");
        let expected = [
            [0.999_988, 0.0, 0.004_830_86],
            [0.000_023_337, 0.999_988, -0.004_830_75],
            [-0.004_830_81, 0.004_830_81, 0.999_977],
        ];
        for (row, expected) in tilt.iter().zip(&expected) {
            for (&value, &expected) in row.iter().zip(expected) {
                assert!((value - expected).abs() < 1e-6, "{tilt:?}");
            }
        }
    }

    /// RE2's offset moves every point of a model by just itself.
    #[test]
    fn re2_screen_shake_only_moves_the_projection_centre() {
        let joint = anim::Mat4x3 {
            r: anim::IDENTITY_MATRIX,
            t: [300, -200, 2000],
        };
        let mut camera = straight_camera();
        let still = RefProjection::new(&camera, &joint, DrawSize::Whole);
        camera.centre_only = true;
        camera.screen = [2, -3];
        let shaken = RefProjection::new(&camera, &joint, DrawSize::Whole);
        assert_eq!(shaken.rotation, still.rotation);
        assert_eq!(shaken.translation, still.translation);
        assert_eq!(
            shaken.center,
            [still.center[0] + 2.0, still.center[1] - 3.0]
        );
    }

    #[test]
    fn screen_shake_shifts_masks_but_not_shadows() {
        let texture = solid_image(1, 1, [255, 255, 255, 128]);
        let shadow = shadow_at([0, 0, 1000], 500, 300, &texture);
        let mut plain = Vec::new();
        collect_shadow(&shadow, 0, &straight_camera(), &mut plain);
        let mut camera = straight_camera();
        camera.screen = [4, -3];
        let mut shaken = Vec::new();
        collect_shadow(&shadow, 0, &camera, &mut shaken);
        let [SceneItem::Shadow(plain)] = &plain[..] else {
            panic!("expected one plain shadow");
        };
        let [SceneItem::Shadow(shifted)] = &shaken[..] else {
            panic!("expected one shaken shadow");
        };
        for (plain, shifted) in shadow_corners(plain).iter().zip(&shadow_corners(shifted)) {
            assert_eq!((shifted.x, shifted.y), (plain.x, plain.y));
        }
        // RE2's go with the models.
        let re2 = |screen| {
            camera.centre_only = true;
            camera.screen = screen;
            re2_shadow_vertices(&shadow, &camera)
        };
        let [plain, shifted] = [[0, 0], [4, -3]].map(re2);
        for (plain, shifted) in plain.iter().zip(&shifted) {
            let moved = [shifted.x - plain.x, shifted.y - plain.y];
            assert!((moved[0] - 4.0).abs() < 1e-3 && (moved[1] + 3.0).abs() < 1e-3);
        }

        let cut = Cut {
            masks: vec![mask_sprite((10, 20), 100, 1)],
            mask_active: 1,
            ..Cut::default()
        };
        let page = solid_image(1, 1, [1, 2, 3, 255]);
        let layer = MaskLayer::new(room(), 0, &cut, &page);
        let mut items = Vec::new();
        collect_masks(&layer, [4, -3], &mut items);
        assert!(matches!(&items[..], [SceneItem::Mask(quad)] if quad.pos == (14, 17)));
    }

    #[test]
    fn scene_list_is_stable_and_puts_equal_depth_masks_after_triangles() {
        // Room 100 walks its entries backwards, so the sprites are submitted
        // 2, 1, 0. Sprite 0 carries the far key; sprites 1 and 2 tie with the
        // triangle at 64. The triangle is submitted first, as the gameplay
        // path does, so on a tie the masks paint over the player.
        let cut = Cut {
            masks: vec![
                mask_sprite((0, 0), 100, 1),
                mask_sprite((1, 0), 4, 1),
                mask_sprite((2, 0), 7, 1),
            ],
            mask_active: 0b111,
            ..Cut::default()
        };
        let page = solid_image(1, 1, [1, 2, 3, 255]);
        let layer = MaskLayer::new(room(), 0, &cut, &page);

        let mut items = vec![scene_triangle(64)];
        collect_masks(&layer, [0, 0], &mut items);
        mask::order_far_to_near(&mut items, SceneItem::key);

        let order: Vec<(u32, Option<(i32, i32)>)> = items
            .iter()
            .map(|item| match item {
                SceneItem::Mask(quad) => (quad.key, Some(quad.pos)),
                SceneItem::Triangle(triangle) => (triangle.key, None),
                SceneItem::Shadow(poly) => (poly.key, None),
                SceneItem::Effect(quad) => (quad.key, Some((quad.pos[0], quad.pos[1]))),
            })
            .collect();
        assert_eq!(
            order,
            vec![
                (1600, Some((0, 0))),
                (64, None),
                (64, Some((2, 0))),
                (64, Some((1, 0))),
            ]
        );
    }

    #[test]
    fn mask_layer_skips_inactive_groups() {
        let cut = Cut {
            masks: vec![mask_sprite((0, 0), 100, 1), mask_sprite((1, 0), 200, 2)],
            mask_active: 0b01,
            ..Cut::default()
        };
        let page = solid_image(1, 1, [1, 2, 3, 255]);
        let mut items = Vec::new();
        collect_masks(&MaskLayer::new(room(), 0, &cut, &page), [0, 0], &mut items);
        assert!(matches!(&items[..], [SceneItem::Mask(quad)] if quad.pos == (0, 0)));

        // Activating group 2 adds its sprite; deactivating group 1 hides the
        // first one again.
        let mut active = cut.mask_active;
        mask::set_group_active(&mut active, 2, true);
        let mut items = Vec::new();
        collect_masks(
            &MaskLayer {
                active,
                ..MaskLayer::new(room(), 0, &cut, &page)
            },
            [0, 0],
            &mut items,
        );
        assert_eq!(items.len(), 2);

        mask::set_group_active(&mut active, 1, false);
        let mut items = Vec::new();
        collect_masks(
            &MaskLayer {
                active,
                ..MaskLayer::new(room(), 0, &cut, &page)
            },
            [0, 0],
            &mut items,
        );
        assert!(matches!(&items[..], [SceneItem::Mask(quad)] if quad.pos == (1, 0)));
    }

    /// Render the synthetic frame: a background, a 20x20 mask at (170, 90)
    /// and the standard triangle (mean depth 1000, covering pixel 180,100).
    /// The mask's page texel (10, 10) is distinct from the rest of the page.
    fn interleaved_frame(mask_pos_data: u16) -> Framebuffer {
        interleaved_frame_with(mask_pos_data, &mesh(false))
    }

    fn interleaved_frame_with(mask_pos_data: u16, mesh: &Tmd) -> Framebuffer {
        let cut = Cut {
            masks: vec![crate::mask::MaskSprite {
                uv: (0, 0),
                pos: (170, 90),
                size: (20, 20),
                pos_data: mask_pos_data,
                flags: 0,
                group: 1,
            }],
            mask_active: 1,
            ..Cut::default()
        };
        let mut page = solid_image(20, 20, [1, 2, 3, 255]);
        let texel = (10 * 20 + 10) * 4;
        page.rgba[texel..texel + 4].copy_from_slice(&[9, 8, 7, 255]);
        let layer = MaskLayer::new(room(), 0, &cut, &page);

        let background = solid_image(320, 240, [7, 8, 9, 255]);
        let joints = [identity()];
        let texture = solid_texture([10, 20, 30, 255]);
        let entities = [EntityMesh {
            mesh,
            texture: &texture,
            joints: &joints,
            tint: [255; 3],
            blend_weight: None,
            joint_blend: false,
            hidden_joints: 0,
            light_pos: None,
            per_joint_light: false,
            own_light: None,
            complex_object: None,
            view_z_shift: 0,
            light_rotation: None,
            fixed_light: None,
            joint_colours: NO_JOINT_COLOURS,
            hd_name: None,
            marni: None,
            nearest: false,
        }];
        let lighting = Lighting {
            ambient: [4095; 3],
            lights: [Light::default(); 3],
        };

        let mut framebuffer = Framebuffer::new();
        draw_gameplay_scene(
            &mut framebuffer,
            Some(&background),
            &entities,
            &[],
            &straight_camera(),
            &lighting,
            Some(&layer),
        );
        framebuffer
    }

    #[test]
    fn near_player_paints_over_a_far_mask() {
        // Mask key 6080 is behind the triangle's key of 1000.
        let framebuffer = interleaved_frame(380);
        assert_eq!(framebuffer_pixel(&framebuffer, 180, 100), [10, 20, 30, 255]);
        // Neither item covers this background pixel.
        assert_eq!(framebuffer_pixel(&framebuffer, 0, 0), [7, 8, 9, 255]);
    }

    #[test]
    fn equal_depth_mask_paints_over_the_player() {
        // Mask pos_data 64 gives brightness 16, depth 16 and fade 64, so its
        // key is 1024. A player triangle with mean view-space Z 1024 produces
        // the same integer key; the original flushes only strictly-farther
        // masks before a triangle, so the mask is drawn after it and wins.
        let framebuffer = interleaved_frame_with(64, &mesh_at(1024, false));
        assert_eq!(framebuffer_pixel(&framebuffer, 180, 100), [9, 8, 7, 255]);
    }

    #[test]
    fn near_mask_occludes_the_player_and_samples_the_page_texel() {
        // Mask key 64 is in front of the triangle's key of 1000; the pixel
        // must sample page texel (10, 10), not the page's common colour.
        let framebuffer = interleaved_frame(4);
        assert_eq!(framebuffer_pixel(&framebuffer, 180, 100), [9, 8, 7, 255]);
        // A triangle pixel outside the 20x20 mask keeps the player colour.
        assert_eq!(framebuffer_pixel(&framebuffer, 220, 110), [10, 20, 30, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 0, 0), [7, 8, 9, 255]);
    }

    #[test]
    fn zero_key_masks_sort_at_the_550_quirk() {
        // pos_data 0 computes a zero key, which the original draws at the
        // fixed 550 slot: still in front of the triangle's 1000.
        let framebuffer = interleaved_frame(0);
        assert_eq!(framebuffer_pixel(&framebuffer, 180, 100), [9, 8, 7, 255]);

        let cut = Cut {
            masks: vec![mask_sprite((0, 0), 0, 1)],
            mask_active: 1,
            ..Cut::default()
        };
        let page = solid_image(1, 1, [1, 2, 3, 255]);
        let mut items = Vec::new();
        collect_masks(&MaskLayer::new(room(), 0, &cut, &page), [0, 0], &mut items);
        assert!(matches!(&items[0], SceneItem::Mask(quad) if quad.key == 550));
    }

    /// Two groups' sprites over each other at one depth: RE 2 shows the first
    /// in the file.
    #[test]
    fn an_re2_mask_covers_the_files_later_ones_at_its_depth() {
        // A keyed page's masks go through Marni's queue, an opaque one's
        // straight to the frame, both against the depth.
        let page = |last: [u8; 4]| Image {
            width: 4,
            height: 1,
            rgba: [[1, 2, 3, 255], [4, 5, 6, 255], [7, 8, 9, 255], last].concat(),
        };
        let pages = [page([0, 0, 0, 255]), page([0; 4])];
        let sprite = |texel: u8, pos_data, group| crate::mask::MaskSprite {
            uv: (texel, 0),
            ..mask_sprite((10, 10), pos_data, group)
        };
        let shown = |masks: &[crate::mask::MaskSprite], active| {
            let masks = masks.to_vec();
            let cut = Cut {
                masks,
                mask_active: active,
                mask_dialect: crate::format::Dialect::Re2,
                fov: 200,
                ..Cut::default()
            };
            let mut lighting = Lighting {
                ambient: [0; 3],
                lights: [Light::default(); 3],
            };
            lighting.lights[0].re2_gain = Some(1);
            pages.each_ref().map(|page| {
                let mut framebuffer = Framebuffer::new();
                draw_gameplay_scene(
                    &mut framebuffer,
                    None,
                    &[],
                    &[],
                    &straight_camera(),
                    &lighting,
                    Some(&MaskLayer::new(room(), 0, &cut, page)),
                );
                framebuffer_pixel(&framebuffer, 10, 10)
            })
        };
        let tied = [sprite(0, 100, 2), sprite(1, 100, 1)];
        assert_eq!(shown(&tied, 0b11), [[1, 2, 3, 255]; 2]);
        assert_eq!(shown(&tied, 0b01), [[4, 5, 6, 255]; 2]);
        // A nearer one covers both, wherever it is, and though `AddMask` puts
        // all three on the nearest key.
        for depth in [100, 2] {
            let masks = [(0, depth, 2), (1, depth, 1), (2, depth - 1, 1)];
            let masks = masks.map(|(texel, depth, group)| sprite(texel, depth, group));
            assert_eq!(shown(&masks, 0b11), [[7, 8, 9, 255]; 2], "{depth}");
        }
    }

    #[test]
    fn mask_sprites_clip_to_the_framebuffer() {
        let cut = Cut {
            masks: vec![crate::mask::MaskSprite {
                uv: (0, 0),
                pos: (-5, -5),
                size: (10, 10),
                pos_data: 4,
                flags: 0,
                group: 1,
            }],
            mask_active: 1,
            ..Cut::default()
        };
        let mut page = solid_image(10, 10, [1, 2, 3, 255]);
        let texel = (5 * 10 + 5) * 4;
        page.rgba[texel..texel + 4].copy_from_slice(&[9, 9, 9, 255]);
        let layer = MaskLayer::new(room(), 0, &cut, &page);
        let lighting = Lighting {
            ambient: [0; 3],
            lights: [Light::default(); 3],
        };

        let mut framebuffer = Framebuffer::new();
        draw_gameplay_scene(
            &mut framebuffer,
            None,
            &[],
            &[],
            &straight_camera(),
            &lighting,
            Some(&layer),
        );

        // Screen (0, 0) is the sprite's top-left pixel and maps to page
        // texel (5, 5); the sprite ends at screen (4, 4).
        assert_eq!(framebuffer_pixel(&framebuffer, 0, 0), [9, 9, 9, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 4, 4), [1, 2, 3, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 5, 4), [0, 0, 0, 0]);
        assert_eq!(framebuffer_pixel(&framebuffer, 319, 239), [0, 0, 0, 0]);
    }

    #[test]
    fn transparent_mask_texels_leave_the_framebuffer_untouched() {
        let cut = Cut {
            masks: vec![crate::mask::MaskSprite {
                uv: (0, 0),
                pos: (10, 10),
                size: (2, 1),
                pos_data: 4,
                flags: 0,
                group: 1,
            }],
            mask_active: 1,
            ..Cut::default()
        };
        // One opaque page texel and one transparent (keyed) texel.
        let mut page = solid_image(2, 1, [0, 0, 0, 0]);
        page.rgba[0..4].copy_from_slice(&[9, 8, 7, 255]);
        let layer = MaskLayer::new(room(), 0, &cut, &page);

        let background = solid_image(320, 240, [7, 8, 9, 255]);
        let lighting = Lighting {
            ambient: [0; 3],
            lights: [Light::default(); 3],
        };

        let mut framebuffer = Framebuffer::new();
        draw_gameplay_scene(
            &mut framebuffer,
            Some(&background),
            &[],
            &[],
            &straight_camera(),
            &lighting,
            Some(&layer),
        );

        // The opaque texel paints over the background; the transparent one is
        // a hole and keeps it.
        assert_eq!(framebuffer_pixel(&framebuffer, 10, 10), [9, 8, 7, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 11, 10), [7, 8, 9, 255]);
    }

    fn indexed_texture(indices: Vec<u8>, entries: &[[u8; 4]]) -> Texture8 {
        let mut palettes = vec![[0u8; 4]; crate::model::PALETTE_ROW_LEN];
        for (index, entry) in entries.iter().enumerate() {
            palettes[index] = *entry;
        }
        Texture8 {
            width: 2,
            height: 2,
            indices,
            palettes,
            stp: Vec::new(),
        }
    }

    fn checkered_texture() -> Texture8 {
        indexed_texture(
            vec![0, 1, 2, 3],
            &[
                [0, 0, 0, 0],
                [255, 0, 0, 255],
                [0, 255, 0, 255],
                [0, 0, 255, 255],
            ],
        )
    }

    #[test]
    fn a_page_draw_dispatches_to_the_replacement_format() {
        // The same sprite drawn as an indexed page and as a true-colour RGBA
        // replacement lands on the same pixels, and an RGBA page honours its
        // own alpha and the shared tint.
        let indexed = checkered_texture();
        let rgba = Artwork::Rgba(Image {
            width: 2,
            height: 2,
            rgba: vec![
                0, 0, 0, 0, //
                255, 0, 0, 255, //
                0, 255, 0, 255, //
                0, 0, 255, 255,
            ],
        });

        let mut from_indexed = Framebuffer::new();
        from_indexed.draw_page_sprite(
            &Artwork::Indexed(indexed),
            [0, 0, 2, 2],
            [0, 0, 4, 4],
            0,
            2,
            Tint::White,
        );
        let mut from_rgba = Framebuffer::new();
        from_rgba.draw_page_sprite(&rgba, [0, 0, 2, 2], [0, 0, 4, 4], 0, 2, Tint::White);
        assert_eq!(from_indexed.rgba, from_rgba.rgba);

        // Brightness and tint apply to an RGBA page exactly like an indexed
        // one: brightness 15 dims, and a green tint keeps only green.
        let mut framebuffer = Framebuffer::new();
        framebuffer.draw_page_sprite(&rgba, [0, 0, 2, 2], [0, 0, 2, 2], 0, 15, Tint::Green);
        assert_eq!(framebuffer_pixel(&framebuffer, 0, 0), [0, 0, 0, 0]);
        assert_eq!(framebuffer_pixel(&framebuffer, 1, 0), [0, 0, 0, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 0, 1), [0, 127, 0, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 1, 1), [0, 0, 0, 255]);
    }

    #[test]
    fn a_page_ramp_draw_modulates_an_rgba_replacement() {
        // The FILE reader's `2 * ramp` modulation and half-alpha blend.
        let page = Artwork::Rgba(Image {
            width: 1,
            height: 1,
            rgba: vec![148, 148, 148, 255],
        });
        let mut framebuffer = Framebuffer::new();
        framebuffer.draw_page_sprite_ramp(&page, [0, 0, 1, 1], [0, 0, 1, 1], 0, 0x80);
        // `2 * 0x80` is deliberately not clamped: 148 rounds to 149, then the
        // variant-2 half blend lands on 74, the value the reference shows.
        assert_eq!(framebuffer_pixel(&framebuffer, 0, 0), [74, 74, 74, 255]);
    }

    #[test]
    fn indexed_sprite_scales_with_nearest_sampling() {
        let texture = checkered_texture();
        let mut framebuffer = Framebuffer::new();

        framebuffer.draw_indexed_sprite(&texture, [0, 0, 2, 2], [0, 0, 4, 4], 0, 2, Tint::White);

        assert_eq!(framebuffer_pixel(&framebuffer, 0, 0), [0, 0, 0, 0]);
        assert_eq!(framebuffer_pixel(&framebuffer, 1, 0), [0, 0, 0, 0]);
        assert_eq!(framebuffer_pixel(&framebuffer, 2, 0), [255, 0, 0, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 3, 1), [255, 0, 0, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 0, 2), [0, 255, 0, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 2, 2), [0, 0, 255, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 4, 0), [0, 0, 0, 0]);
    }

    #[test]
    fn indexed_sprite_clips_to_the_framebuffer() {
        let texture = checkered_texture();
        let mut framebuffer = Framebuffer::new();

        framebuffer.draw_indexed_sprite(&texture, [0, 0, 2, 2], [-1, -1, 4, 4], 0, 2, Tint::White);

        // The top-left texel is transparent, so the clipped screen corner
        // stays untouched; the sprite ends at screen (3, 3) exclusive.
        assert_eq!(framebuffer_pixel(&framebuffer, 0, 0), [0, 0, 0, 0]);
        assert_eq!(framebuffer_pixel(&framebuffer, 3, 3), [0, 0, 0, 0]);
        // Everything outside the sprite is untouched too.
        assert_eq!(framebuffer_pixel(&framebuffer, 4, 4), [0, 0, 0, 0]);
    }

    #[test]
    fn indexed_sprite_applies_tint_and_brightness() {
        let texture = indexed_texture(vec![1], &[[0, 0, 0, 0], [255, 255, 255, 255]]);

        let mut framebuffer = Framebuffer::new();
        framebuffer.draw_indexed_sprite(&texture, [0, 0, 1, 1], [0, 0, 1, 1], 0, 2, Tint::Green);
        assert_eq!(framebuffer_pixel(&framebuffer, 0, 0), [0, 255, 0, 255]);

        framebuffer.draw_indexed_sprite(&texture, [0, 0, 1, 1], [1, 0, 1, 1], 0, 2, Tint::Grey);
        assert_eq!(framebuffer_pixel(&framebuffer, 1, 0), [204, 204, 204, 255]);

        // Brightness 0 is the same full-brightness render as 2; 15 is dimmed.
        framebuffer.draw_indexed_sprite(&texture, [0, 0, 1, 1], [2, 0, 1, 1], 0, 0, Tint::White);
        assert_eq!(framebuffer_pixel(&framebuffer, 2, 0), [255, 255, 255, 255]);
        framebuffer.draw_indexed_sprite(&texture, [0, 0, 1, 1], [3, 0, 1, 1], 0, 15, Tint::White);
        assert_eq!(framebuffer_pixel(&framebuffer, 3, 0), [127, 127, 127, 255]);
    }

    #[test]
    fn rgba_sprite_skips_zero_alpha_and_clips() {
        let mut image = solid_image(2, 2, [10, 20, 30, 255]);
        image.rgba[0..4].copy_from_slice(&[0, 0, 0, 0]);
        let mut framebuffer = Framebuffer::new();

        framebuffer.draw_rgba_sprite(&image, [0, 0, 2, 2], [5, 5, 2, 2], 2);

        assert_eq!(framebuffer_pixel(&framebuffer, 5, 5), [0, 0, 0, 0]);
        assert_eq!(framebuffer_pixel(&framebuffer, 6, 5), [10, 20, 30, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 7, 7), [0, 0, 0, 0]);

        // A negative destination clips instead of panicking; the second pass
        // paints over the transparent corner from the first.
        framebuffer.draw_rgba_sprite(&image, [0, 0, 2, 2], [-10, -10, 20, 20], 2);
        assert_eq!(framebuffer_pixel(&framebuffer, 0, 0), [10, 20, 30, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 5, 5), [10, 20, 30, 255]);
    }

    #[test]
    fn pending_sprites_keep_submission_order_for_equal_depths() {
        let red = indexed_texture(vec![1], &[[0, 0, 0, 0], [255, 0, 0, 255]]);
        let green = indexed_texture(vec![1], &[[0, 0, 0, 0], [0, 255, 0, 255]]);
        let mut framebuffer = Framebuffer::new();
        let mut sprites = vec![
            SpriteDraw::indexed(&red, [0, 0, 1, 1], [0, 0, 1, 1], 0, 2, Tint::White),
            SpriteDraw::indexed(&green, [0, 0, 1, 1], [0, 0, 1, 1], 0, 2, Tint::White),
        ];
        assert_eq!(pending_sprite_depth(2), 482);

        framebuffer.draw_sprites(&mut sprites);

        // Equal depths keep submission order; the later sprite paints over.
        assert_eq!(framebuffer_pixel(&framebuffer, 0, 0), [0, 255, 0, 255]);
    }

    #[test]
    fn pending_sprites_paint_farther_depths_first() {
        let red = indexed_texture(vec![1], &[[0, 0, 0, 0], [255, 0, 0, 255]]);
        let green = indexed_texture(vec![1], &[[0, 0, 0, 0], [0, 255, 0, 255]]);
        let mut framebuffer = Framebuffer::new();
        // The far (brighter depth) sprite is submitted last but paints first.
        let mut sprites = vec![
            SpriteDraw::indexed(&red, [0, 0, 1, 1], [0, 0, 1, 1], 0, 2, Tint::White),
            SpriteDraw::indexed(&green, [0, 0, 1, 1], [0, 0, 1, 1], 0, 4, Tint::White),
        ];

        framebuffer.draw_sprites(&mut sprites);

        assert_eq!(framebuffer_pixel(&framebuffer, 0, 0), [255, 0, 0, 255]);
        assert_eq!(pending_sprite_depth(30), 930);
    }

    #[test]
    fn tint_table_matches_the_original() {
        assert_eq!(Tint::from_clut_row(0), Tint::White);
        assert_eq!(Tint::from_clut_row(1), Tint::Green);
        assert_eq!(Tint::from_clut_row(2), Tint::Red);
        assert_eq!(Tint::from_clut_row(3), Tint::Grey);
        assert_eq!(Tint::from_clut_row(8), Tint::Green);
        assert_eq!(Tint::from_clut_row(4), Tint::Yellow);
        assert_eq!(Tint::from_clut_row(-1), Tint::Yellow);
        assert_eq!(Tint::Rgb(1, 2, 3).rgb(), [1, 2, 3]);
        assert_eq!(Tint::Grey.rgb(), [204, 204, 204]);
        assert_eq!(Tint::Yellow.rgb(), [255, 255, 0]);
    }

    fn shadow_at<'a>(pos: [i32; 3], half_x: i32, half_z: i32, texture: &'a Image) -> Shadow<'a> {
        Shadow {
            texture,
            pos,
            angle: 0,
            half_x,
            half_z,
            shift: [0, 0],
            lift: 0,
            tint: [0, 0, 1],
        }
    }

    #[test]
    fn tied_shadow_keys_keep_the_queue_order() {
        // `DrawFadeSpr`'s selection pass only swaps a strictly nearer quad
        // forward, so two tied quads with nothing nearer to swap past them
        // keep their queue order: the first takes layer 0 and paints first.
        // That is why the queue order matters, and why `engine::render_frame`
        // queues RE1's player quad after the enemies'.
        let texture = solid_image(1, 1, [255, 255, 255, 128]);
        let enemy = Shadow {
            tint: [0, 0, 1],
            ..shadow_at([0, 0, 1000], 400, 400, &texture)
        };
        let player = Shadow {
            tint: [0, 0, 2],
            ..shadow_at([0, 0, 1000], 400, 400, &texture)
        };
        let camera = straight_camera();
        let blue = |shadows: &[Shadow<'_>]| -> Vec<f32> {
            shadow_polys(shadows, &camera)
                .iter()
                .map(|poly| poly.triangles[0][0].color[2])
                .collect()
        };
        let [first, second] = [1.0f32, 2.0].map(|byte| byte * (1.0 / 255.0));
        assert_eq!(blue(&[enemy, player]), [first, second]);
        assert_eq!(blue(&[player, enemy]), [second, first]);
    }

    /// RE1 lifts each queued shadow 2 above the last; RE2 draws each where its
    /// body's `Ground` is, however many there are.
    #[test]
    fn re2_shadows_share_a_plane() {
        let texture = solid_image(1, 1, [255, 255, 255, 128]);
        let shadow = shadow_at([0, 100, 1000], 400, 400, &texture);
        let mut camera = straight_camera();
        let rows = |camera: &Camera| {
            let polys = shadow_polys(&[shadow; 9], camera);
            let each = polys.len() / 9;
            [&polys[..each], &polys[8 * each..]].map(|polys| {
                let corners = polys.iter().flat_map(|poly| &poly.triangles).flatten();
                corners.map(|corner| corner.y).collect::<Vec<_>>()
            })
        };
        let [first, last] = rows(&camera);
        assert_ne!(first, last);
        camera.centre_only = true;
        let [first, last] = rows(&camera);
        assert_eq!(first, last);
    }

    /// `Marni_kage_disp`'s grid goes through the models' float projection:
    /// each of its nine cells' corners is where a model's vertex there would
    /// be, between pixels, with the cell's own part of the page.
    #[test]
    fn an_re2_shadows_cells_are_projected_as_a_models_vertices_are() {
        let texture = solid_image(64, 64, [255, 255, 255, 128]);
        // An angle whose rounded `rsin` and `rcos` aren't RE 1's.
        let shadow = Shadow {
            angle: 10,
            ..shadow_at([30, 100, 1000], 450, 300, &texture)
        };
        assert_eq!(
            crate::player2::rot_matrix_y(10),
            [[4096, 0, 63], [0, 4096, 0], [-63, 0, 4096]]
        );
        assert_ne!(
            crate::player::rot_matrix_y(10),
            crate::player2::rot_matrix_y(10)
        );
        let camera = Camera::from_re2_view([0; 3], [0, 0, 1000], 200);
        let polys = shadow_polys(&[shadow], &camera);
        assert_eq!(polys.len(), 18);
        let local = anim::Mat4x3 {
            r: crate::player2::rot_matrix_y(10),
            t: shadow.pos,
        };
        let projection = RefProjection::new(&camera, &local, DrawSize::Whole);
        for (cell, pair) in polys.chunks(2).enumerate() {
            let (column, row) = ((cell % 3) as f64, (cell / 3) as f64);
            // The first triangle's low corner and the second's high one.
            let (low, high) = (pair[0].triangles[0][0], pair[1].triangles[0][1]);
            for (corner, end) in [(low, 0.0), (high, 1.0)] {
                let x = -450.0 + 300.0 * (column + end);
                let z = 300.0 - 200.0 * (row + end);
                let (at, depth) = projection.project([x, 0.0, z]).unwrap();
                assert!((corner.x - at[0]).abs() < 1e-3 && (corner.y - at[1]).abs() < 1e-3);
                assert!((corner.w - depth).abs() < 1e-3);
                let byte = |cell: f64| ((16.0 + 10.0 * cell + 9.0 * end) / 63.0) as f32;
                assert_eq!((corner.u, corner.v), (byte(column), byte(row)));
            }
            // Each is queued under its own corners' mean `sz`.
            for poly in pair {
                let sz = poly.triangles[0].map(|corner| marni_sz(100.0, corner.w));
                assert!((poly.queue_key - marni_mean_sz(sz)).abs() < 1e-6);
            }
        }
        let mut corners = polys.iter().flat_map(|poly| &poly.triangles).flatten();
        assert!(corners.any(|corner| corner.y.fract() != 0.0));
    }

    /// The stairs' top in room 304 is over its camera's eye: no shadow shows
    /// from under the floor, however the body is turned.
    #[test]
    fn an_re2_shadow_is_not_drawn_from_below() {
        let texture = solid_image(1, 1, [255, 255, 255, 128]);
        let camera = Camera::from_re2_view([0, -1000, 0], [0, -1200, 1000], 200);
        for angle in [0, 1000, 2048, 3000] {
            let polys = |y| {
                let shadow = Shadow {
                    angle,
                    ..shadow_at([200, y, 3000], 450, 300, &texture)
                };
                shadow_polys(&[shadow], &camera).len()
            };
            assert_eq!([polys(0), polys(-900)], [18, 18], "{angle}");
            assert_eq!([polys(-1100), polys(-2000)], [0, 0], "{angle}");
        }
    }

    #[test]
    fn a_far_re2_shadow_keeps_its_depth() {
        let texture = solid_image(1, 1, [255, 255, 255, 128]);
        let camera = Camera::from_re2_view([0; 3], [0, 0, 1000], 200);
        let shadow = shadow_at([0, 100, 31000], 300, 300, &texture);
        let corners = re2_shadow_vertices(&shadow, &camera);
        assert!(corners.iter().all(|corner| corner.w > 30500.0));
    }

    /// The GPU draws a shadow's 18 triangles in one run, and the next
    /// shadow's in another.
    #[test]
    fn each_re2_shadow_is_one_run() {
        let texture = solid_image(1, 1, [255, 255, 255, 128]);
        let camera = Camera::from_re2_view([0; 3], [0, 0, 1000], 200);
        let shadows = [2000, 1000].map(|z| shadow_at([0, 100, z], 300, 300, &texture));
        let polys = shadow_polys(&shadows, &camera);
        let polys: Vec<_> = polys.iter().collect();
        let runs: Vec<_> = shadow_runs(&polys).map(<[_]>::len).collect();
        assert_eq!(runs, [18, 18]);
    }

    /// Every vertex of an RE2 shadow's triangles.
    fn re2_shadow_vertices(shadow: &Shadow<'_>, camera: &Camera) -> Vec<crate::raster::GlVertex> {
        let polys = shadow_polys(std::slice::from_ref(shadow), camera);
        polys
            .iter()
            .flat_map(|poly| poly.triangles.concat())
            .collect()
    }

    /// The ring corners of a single-command shadow: the fan (0,1,2) + (0,2,3).
    fn ribbon_camera() -> Camera {
        Camera::from_cut(&Cut {
            look_at: [0, 0, 1000],
            fov: 200,
            ..Cut::default()
        })
    }

    #[test]
    fn the_ribbon_is_half_alpha_red_keyed_at_the_mean_view_depth() {
        let quad = [
            [-100, 0, 5000],
            [100, 0, 5100],
            [100, 0, 5200],
            [-100, 0, 5300],
        ];
        let polys = ribbon_polys(&[quad], 0x70, &ribbon_camera());
        assert_eq!(polys.len(), 1);
        let poly = &polys[0];
        assert_eq!(poly.triangles.len(), 2);
        let colour = poly.triangles[0][0].color;
        assert!((colour[0] - 223.0 / 255.0).abs() < 1e-6);
        assert_eq!(colour[1..], [0.0, 0.0, 1.0]);
        assert!(
            poly.texture
                .rgba
                .chunks(4)
                .all(|t| t == [255, 255, 255, 128])
        );
        assert!((5140..=5160).contains(&poly.key), "key {}", poly.key);
    }

    #[test]
    fn a_ribbon_quad_behind_the_camera_is_dropped_and_a_clipped_one_held_at_the_near_plane() {
        let camera = ribbon_camera();
        let behind = [
            [0, 0, -5000],
            [100, 0, -5100],
            [100, 0, -5200],
            [0, 0, -5300],
        ];
        assert!(ribbon_polys(&[behind], 0x70, &camera).is_empty());
        let clipped = [[0, 0, -3000], [100, 0, -3000], [100, 0, 200], [0, 0, 200]];
        let polys = ribbon_polys(&[clipped], 0x70, &camera);
        assert_eq!(polys.len(), 1);
        assert_eq!(polys[0].key, 128);
    }

    fn shadow_corners(poly: &ShadowPoly) -> Vec<crate::raster::GlVertex> {
        assert_eq!(poly.triangles.len(), 2);
        let [first, second] = [poly.triangles[0], poly.triangles[1]];
        assert_eq!(first[0], second[0]);
        assert_eq!(first[2], second[1]);
        vec![first[0], first[1], first[2], second[2]]
    }

    #[test]
    fn shadow_projection_keeps_the_quad_edge_order_and_uvs() {
        let texture = solid_image(1, 1, [255, 255, 255, 128]);
        let shadow = shadow_at([0, 0, 1000], 500, 300, &texture);
        let mut items = Vec::new();
        collect_shadow(&shadow, 0, &straight_camera(), &mut items);

        let [SceneItem::Shadow(poly)] = &items[..] else {
            panic!("expected one shadow item, got {}", items.len());
        };
        assert_eq!(poly.key, 1000);
        // Edge order 0->1->3->2, so the corners come out
        // (-x,+z) (+x,+z) (+x,-z) (-x,-z) with v running towards local -Z.
        // The near edge is wider than the far edge and every corner sits on
        // the horizon line of the unpitched camera, at truncated integer
        // screen positions.
        let corners = shadow_corners(poly);
        let expected = [
            (84.0, 0.0, 0.0),
            (236.0, 1.0, 0.0),
            (302.0, 1.0, 1.0),
            (18.0, 0.0, 1.0),
        ];
        for (corner, (x, u, v)) in corners.iter().zip(expected) {
            assert_eq!((corner.x, corner.y, corner.u, corner.v), (x, 120.0, u, v));
            assert_eq!(corner.color, [0.0, 0.0, 1.0 / 255.0, 1.0]);
        }
    }

    #[test]
    fn shadow_projection_applies_the_placement_lift() {
        let texture = solid_image(1, 1, [255, 255, 255, 128]);
        let shadow = shadow_at([0, 0, 1000], 500, 700, &texture);
        let mut unlifted = Vec::new();
        collect_shadow(&shadow, 0, &straight_camera(), &mut unlifted);
        let mut lifted = Vec::new();
        collect_shadow(
            &Shadow {
                lift: 100,
                ..shadow
            },
            0,
            &straight_camera(),
            &mut lifted,
        );
        let (Some(SceneItem::Shadow(base)), Some(SceneItem::Shadow(raised))) =
            (unlifted.first(), lifted.first())
        else {
            panic!("expected shadow items");
        };
        // A positive placement lift drops the quad down the screen by
        // lift * f / z: 100 * 200 / 1699 at the far corner (the yaw matrix's
        // 4095 diagonal truncates 700 to 699).
        let (base, raised) = (shadow_corners(base)[0], shadow_corners(raised)[0]);
        assert_eq!(base.w, 1699.0);
        assert_eq!(raised.y - base.y, 11.0);
    }

    #[test]
    fn shadow_clips_against_the_near_plane() {
        let texture = solid_image(1, 1, [255, 255, 255, 128]);
        let shadow = shadow_at([0, 0, 0], 500, 700, &texture);
        let mut items = Vec::new();
        collect_shadow(&shadow, 0, &straight_camera(), &mut items);

        let [SceneItem::Shadow(poly)] = &items[..] else {
            panic!("expected one shadow item, got {}", items.len());
        };
        // Corners 2 and 3 are behind the near plane (view z 128); each
        // clipped edge contributes one vertex on the plane, at screen
        // x = 160 +/- 499 * 200 / 128 and v = (699 - 128) / 1398, all
        // truncated.
        let corners = shadow_corners(poly);
        assert_eq!([corners[2].x, corners[2].w], [939.0, 128.0]);
        assert_eq!([corners[3].x, corners[3].w], [-619.0, 128.0]);
        assert_eq!(corners[2].v, 1672.0 / 4096.0);
    }

    /// A lift below 0, the RE2 player's, is up the screen.
    #[test]
    fn an_re2_shadow_is_lifted_up() {
        let texture = solid_image(1, 1, [255, 255, 255, 128]);
        let shadow = shadow_at([0, 100, 1000], 100, 100, &texture);
        let camera = Camera::from_re2_view([0; 3], [0, 0, 1000], 200);
        let at = |lift| re2_shadow_vertices(&Shadow { lift, ..shadow }, &camera)[0];
        let (flat, lifted) = (at(0), at(-2));
        let moved = 2.0 * 200.0 / flat.w;
        assert!((flat.y - lifted.y - moved).abs() < 1e-3);
    }

    /// RE2's goes through the models' transform, whose near plane is `H / 2`.
    #[test]
    fn an_re2_shadow_is_clipped_where_a_model_is() {
        let texture = solid_image(1, 1, [255, 255, 255, 128]);
        let shadow = shadow_at([0, 100, 0], 500, 700, &texture);
        let camera = Camera {
            centre_only: true,
            ..straight_camera()
        };
        let corners = re2_shadow_vertices(&shadow, &camera);
        assert!(corners.iter().any(|corner| corner.w == 100.0));
        assert!(corners.iter().all(|corner| corner.w >= 100.0));
    }

    #[test]
    fn shadow_wholly_behind_the_camera_is_skipped() {
        let texture = solid_image(1, 1, [255, 255, 255, 128]);
        let mut items = Vec::new();
        collect_shadow(
            &shadow_at([0, 0, -5000], 500, 700, &texture),
            0,
            &straight_camera(),
            &mut items,
        );
        assert!(items.is_empty());

        let empty = Image {
            width: 0,
            height: 0,
            rgba: Vec::new(),
        };
        collect_shadow(
            &shadow_at([0, 0, 1000], 500, 700, &empty),
            0,
            &straight_camera(),
            &mut items,
        );
        assert!(items.is_empty());
    }

    /// A shadow polygon covering screen (10,10)..(20,20), sampling `texture`.
    fn shadow_poly(texture: &Image) -> ShadowPoly<'_> {
        let corner = |x: f32, y: f32, u: f32, v: f32| crate::raster::GlVertex {
            x,
            y,
            depth: depth_ndc(1000.0),
            w: 1000.0,
            u,
            v,
            color: [0.0, 0.0, 1.0 / 255.0, 1.0],
        };
        let quad = [
            corner(10.0, 10.0, 0.0, 0.0),
            corner(20.0, 10.0, 1.0, 0.0),
            corner(20.0, 20.0, 1.0, 1.0),
            corner(10.0, 20.0, 0.0, 1.0),
        ];
        ShadowPoly {
            key: 1000,
            queue_key: 0.0,
            triangles: vec![[quad[0], quad[1], quad[2]], [quad[0], quad[2], quad[3]]],
            texture,
        }
    }

    /// A strip from x 0 to 100 whose left edge is at view Z `near` and
    /// right edge at `far`.
    fn receding_shadow(texture: &Image, near: f32, far: f32) -> ShadowPoly<'_> {
        let corner = |x: f32, y: f32, w: f32| crate::raster::GlVertex {
            x,
            y,
            depth: depth_ndc(w),
            w,
            u: 0.5,
            v: 0.5,
            color: [0.0, 0.0, 0.0, 1.0],
        };
        let quad = [
            corner(0.0, 10.0, near),
            corner(100.0, 10.0, far),
            corner(100.0, 20.0, far),
            corner(0.0, 20.0, near),
        ];
        ShadowPoly {
            key: 1000,
            queue_key: 0.0,
            triangles: vec![[quad[0], quad[1], quad[2]], [quad[0], quad[2], quad[3]]],
            texture,
        }
    }

    /// KEYCONFIG's shadow is depth tested at each fragment's own
    /// perspective-correct view Z, as the models and Marni are: halfway
    /// between Z 5200 and 6400 that's about 5738, in front of a model at
    /// 5770, where the vertex depths' plane gives 5800, behind it.
    #[test]
    fn the_pages_shadow_tests_its_own_view_depth() {
        let texture = solid_image(1, 1, [0, 0, 0, 255]);
        let poly = receding_shadow(&texture, 5200.0, 6400.0);
        let model =
            (depth_ndc(5770.0) * crate::raster::DEPTH_CLEAR as f32).round_ties_even() as u32;
        let drawn = |view_depth: bool| {
            let mut framebuffer = Framebuffer::new();
            framebuffer.blit(&solid_image(320, 240, [200, 200, 200, 255]));
            let depth = vec![model; 320 * 240];
            framebuffer.rasterize_shadow_depth(&poly, &depth, view_depth, None);
            framebuffer_pixel(&framebuffer, 50, 15) != [200, 200, 200, 255]
        };
        assert!(drawn(true), "in front of the model");
        assert!(!drawn(false), "the plane's depth is behind it");
    }

    /// Under Marni's `sz`, which is linear across the screen, the vertex
    /// depths' plane is each fragment's own: the shadow is in front of the
    /// model at 5770 too.
    #[test]
    fn the_pages_shadow_tests_its_own_sz() {
        let texture = solid_image(1, 1, [0, 0, 0, 255]);
        let poly = receding_shadow(&texture, 5200.0, 6400.0);
        let half = re2_near_clip(0xD0) as f32;
        let depth_of = |z: f32| {
            (marni_sz(half, z) * crate::raster::DEPTH_CLEAR as f32).round_ties_even() as u32
        };
        let drawn = |model: f32| {
            let mut framebuffer = Framebuffer::new();
            framebuffer.blit(&solid_image(320, 240, [200, 200, 200, 255]));
            let depth = vec![depth_of(model); 320 * 240];
            framebuffer.rasterize_shadow_depth(&poly, &depth, true, Some(half));
            framebuffer_pixel(&framebuffer, 50, 15) != [200, 200, 200, 255]
        };
        assert!(drawn(5770.0), "in front of the model");
        assert!(!drawn(5700.0), "behind a model at 5700");
    }

    fn draw_shadow(framebuffer: &mut Framebuffer, poly: &ShadowPoly) {
        let depth = framebuffer.depth_buffer();
        framebuffer.rasterize_shadow(poly, &depth, None);
    }

    #[test]
    fn shadow_darkens_towards_the_tint_by_the_texel_alpha() {
        let texture = solid_image(1, 1, [255, 255, 255, 128]);
        let poly = shadow_poly(&texture);
        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&solid_image(320, 240, [200, 200, 200, 255]));
        draw_shadow(&mut framebuffer, &poly);
        // 200 * 127 / 255 rounds to 100; the tint's 1/255 blue adds one.
        assert_eq!(
            framebuffer_pixel(&framebuffer, 15, 15),
            [100, 100, 101, 255]
        );
        assert_eq!(framebuffer_pixel(&framebuffer, 5, 5), [200, 200, 200, 255]);

        // A zero-alpha texel is a hole and leaves the destination untouched.
        let texture = solid_image(1, 1, [255, 255, 255, 0]);
        let poly = shadow_poly(&texture);
        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&solid_image(320, 240, [200, 200, 200, 255]));
        draw_shadow(&mut framebuffer, &poly);
        assert_eq!(
            framebuffer_pixel(&framebuffer, 15, 15),
            [200, 200, 200, 255]
        );
    }

    #[test]
    fn shadow_seam_blends_once_for_both_windings() {
        // The fan's shared diagonal passes through (15, 15); the reversed
        // winding must not double-blend the seam either.
        let texture = solid_image(1, 1, [255, 255, 255, 128]);
        for reversed in [false, true] {
            let mut poly = shadow_poly(&texture);
            if reversed {
                for triangle in &mut poly.triangles {
                    triangle.reverse();
                }
            }
            let mut framebuffer = Framebuffer::new();
            framebuffer.blit(&solid_image(320, 240, [200, 200, 200, 255]));
            draw_shadow(&mut framebuffer, &poly);
            assert_eq!(
                framebuffer_pixel(&framebuffer, 15, 15),
                [100, 100, 101, 255],
                "reversed {reversed}"
            );
        }
    }

    #[test]
    fn shadow_samples_the_page_bilinearly_with_clamped_edges() {
        // A 2x1 page: the left texel is transparent, the right one darkens.
        // Near either edge both bilinear taps clamp onto the same texel; the
        // middle column weights the two halves.
        let mut texture = solid_image(2, 1, [255, 255, 255, 128]);
        texture.rgba[3] = 0;
        let poly = shadow_poly(&texture);
        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&solid_image(320, 240, [200, 200, 200, 255]));
        draw_shadow(&mut framebuffer, &poly);
        assert_eq!(
            framebuffer_pixel(&framebuffer, 11, 15),
            [200, 200, 200, 255]
        );
        assert_eq!(
            framebuffer_pixel(&framebuffer, 18, 15),
            [100, 100, 101, 255]
        );
        let middle = framebuffer_pixel(&framebuffer, 15, 15);
        assert!(middle[0] > 100 && middle[0] < 200, "{middle:?}");
    }

    #[test]
    fn bilinear_lerp_matches_llvmpipe_rounding() {
        assert_eq!(lerp_unorm8(0, 10, 200), 10);
        assert_eq!(lerp_unorm8(128, 0, 255), 128);
        assert_eq!(lerp_unorm8(128, 255, 0), 127);
        assert_eq!(lerp_unorm8(255, 0, 255), 254);
    }

    #[test]
    fn equal_key_masks_are_drawn_after_the_shadow() {
        // A mask pos_data 64 carries key 1024; the shadow's mean view-space Z
        // is 1024, so both land on the same slot. The shadow is submitted
        // first, so the stable sort leaves it under the mask.
        let cut = Cut {
            masks: vec![mask_sprite((100, 100), 64, 1)],
            mask_active: 1,
            ..Cut::default()
        };
        let page = solid_image(1, 1, [1, 2, 3, 255]);
        let layer = MaskLayer::new(room(), 0, &cut, &page);
        let texture = solid_image(1, 1, [255, 255, 255, 128]);
        let shadow = shadow_at([0, 0, 1024], 500, 300, &texture);

        let mut items = Vec::new();
        collect_shadow(&shadow, 0, &straight_camera(), &mut items);
        collect_masks(&layer, [0, 0], &mut items);
        mask::order_far_to_near(&mut items, SceneItem::key);
        assert!(matches!(items[0], SceneItem::Shadow(_)));
        assert!(matches!(items[1], SceneItem::Mask(_)));
    }

    #[test]
    fn shadow_lies_on_the_floor_under_a_pitched_camera() {
        let camera = Camera::from_cut(&Cut {
            pos: [0, -1500, -1500],
            look_at: [0, 0, 1000],
            fov: 200,
            ..Cut::default()
        });
        let texture = solid_image(1, 1, [255, 255, 255, 128]);
        let shadow = shadow_at([0, 0, 1000], 500, 700, &texture);
        let background = solid_image(320, 240, [200, 200, 200, 255]);
        let lighting = Lighting {
            ambient: [0; 3],
            lights: [Light::default(); 3],
        };

        let mut with = Framebuffer::new();
        draw_gameplay_scene(
            &mut with,
            Some(&background),
            &[],
            &[shadow],
            &camera,
            &lighting,
            None,
        );
        let mut without = Framebuffer::new();
        draw_gameplay_scene(
            &mut without,
            Some(&background),
            &[],
            &[],
            &camera,
            &lighting,
            None,
        );

        let changed = with
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(without.rgba.as_chunks::<4>().0)
            .filter(|(a, b)| a != b)
            .count();
        assert!(changed > 1000, "the shadow only repainted {changed} pixels");
        let center = camera.project([0, 0, 1000]).unwrap();
        let pixel = framebuffer_pixel(&with, center[0] as usize, center[1] as usize);
        assert_eq!(pixel, [100, 100, 101, 255]);
    }
    fn effect_image(pixels: &[[u8; 4]]) -> Image {
        Image {
            width: 2,
            height: 2,
            rgba: pixels.concat(),
        }
    }

    fn effect_quad(
        page: usize,
        pos: [i32; 2],
        size: [i32; 2],
        tint: [u8; 3],
        blend: u8,
    ) -> EffectQuad {
        EffectQuad {
            z: None,
            op: EffectBlend::Normal,
            key: 500,
            page,
            uv: [0, 0, 0, 0],
            source: [2, 2],
            pos,
            size,
            tint,
            blend,
            sheet: [0, 256],
            corners: None,
            mirror: [false; 2],
        }
    }

    fn draw_effects(
        framebuffer: &mut Framebuffer,
        background: &Image,
        page: &Image,
        quads: &[EffectQuad],
    ) {
        let camera = straight_camera();
        let lighting = Lighting {
            ambient: [0; 3],
            lights: [Light::default(); 3],
        };
        let pages = [Some(page)];
        let layer = EffectLayer {
            pages: &pages,
            hd: &[],
            quads,
        };
        draw_gameplay_scene_with_effects(
            framebuffer,
            Some(background),
            [0, 0],
            [255; 3],
            &[],
            &[],
            &camera,
            &lighting,
            None,
            Some(&layer),
            0,
            None,
        );
    }

    /// A two-texel row, red then green, drawn over three pixels, on the
    /// frame itself or on RE2's display: there the middle pixel's halves fall
    /// either side of the texel edge.
    fn two_texel_sprite(display: bool, page: &Image, background: [u8; 4]) -> Framebuffer {
        let quad = effect_quad(0, [10, 10], [3, 3], [255, 255, 255], 0);
        let mut framebuffer = Framebuffer::new();
        draw_effects(
            &mut framebuffer,
            &solid_image(320, 240, background),
            page,
            &[],
        );
        if display {
            framebuffer.with_display(|display| display.rasterize_effect(page, &quad, None));
        } else {
            framebuffer.rasterize_effect(page, &quad, None);
        }
        framebuffer
    }

    #[test]
    fn a_sprite_on_the_display_is_the_mean_of_its_four_texels() {
        let page = effect_image(&[
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [255, 0, 0, 255],
            [0, 255, 0, 255],
        ]);
        // On the frame, pixel 11's centre is on the texel edge, which the
        // plane's rounding gives to texel 0.
        let frame = two_texel_sprite(false, &page, [0, 0, 0, 255]);
        assert_eq!(framebuffer_pixel(&frame, 11, 10), [255, 0, 0, 255]);
        let display = two_texel_sprite(true, &page, [0, 0, 0, 255]);
        assert_eq!(framebuffer_pixel(&display, 10, 10), [255, 0, 0, 255]);
        assert_eq!(framebuffer_pixel(&display, 11, 10), [128, 128, 0, 255]);
        assert_eq!(framebuffer_pixel(&display, 12, 10), [0, 255, 0, 255]);
    }

    #[test]
    fn a_sprites_transparent_texels_on_the_display_keep_the_frame() {
        let page = effect_image(&[
            [255, 0, 0, 255],
            [0, 0, 0, 0],
            [255, 0, 0, 255],
            [0, 0, 0, 0],
        ]);
        let display = two_texel_sprite(true, &page, [0, 0, 100, 255]);
        assert_eq!(framebuffer_pixel(&display, 11, 10), [128, 0, 50, 255]);
        assert_eq!(framebuffer_pixel(&display, 12, 10), [0, 0, 100, 255]);
    }

    #[test]
    fn the_display_doubles_the_frame_and_halves_it_back() {
        let mut framebuffer = Framebuffer::new();
        for (index, byte) in framebuffer.rgba.iter_mut().enumerate() {
            *byte = (index * 7 % 251) as u8;
        }
        framebuffer.clip = Some([4, 6, 100, 50]);
        let before = framebuffer.rgba.clone();
        framebuffer.with_display(|display| {
            assert_eq!(
                (display.width, display.height, display.scale),
                (640, 480, 2)
            );
            assert_eq!(display.clip, Some([8, 12, 200, 100]));
            assert_eq!(framebuffer_pixel(display, 3, 5), {
                let offset = (2 * 320 + 1) * 4;
                <[u8; 4]>::try_from(&before[offset..offset + 4]).unwrap()
            });
        });
        assert_eq!(framebuffer.rgba, before);
    }

    #[test]
    fn a_mask_on_the_display_steps_its_page_once_a_frame_pixel() {
        let mut page = solid_image(16, 16, [0, 0, 0, 255]);
        for y in 0..16 {
            for x in 0..16 {
                let at = (y * 16 + x) * 4;
                page.rgba[at..at + 3].copy_from_slice(&[x as u8 * 10, y as u8 * 10, 7]);
            }
        }
        let quad = MaskQuad {
            z: None,
            key: 0,
            uv: (2, 3),
            pos: (5, 5),
            size: (4, 4),
        };
        let mut framebuffer = Framebuffer::new();
        framebuffer.with_display(|display| display.rasterize_mask(&page, &quad, None));
        assert_eq!(framebuffer_pixel(&framebuffer, 5, 5), [20, 30, 7, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 8, 7), [50, 50, 7, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 9, 8), [0, 0, 0, 0]);
    }

    #[test]
    fn an_effect_levels_product_is_the_float_one_rounded() {
        for a in 0..=255u32 {
            for b in 0..=255u32 {
                let float = a as f32 / 255.0 * (b as f32 / 255.0);
                let rounded = (float * 255.0).round().clamp(0.0, 255.0) as u32;
                assert_eq!(unorm8_product(a, b), rounded, "{a} {b}");
            }
        }
    }

    #[test]
    fn a_texel_clamp_is_the_floor_held_to_the_texture() {
        for coordinate in [
            -1.5f32,
            -0.001,
            0.0,
            0.124,
            0.125,
            0.5,
            0.999,
            1.0,
            7.0,
            f32::NAN,
        ] {
            let floor = ((coordinate * 8.0).floor().max(0.0) as usize).min(7);
            assert_eq!(clamp_texel(coordinate, 8), floor, "{coordinate}");
        }
    }

    #[test]
    fn halving_rounds_each_row_then_the_rows_as_pillow_does() {
        assert_eq!(halve_block([[0, 0], [0, 1]]), 1);
        assert_eq!(halve_block([[0, 1], [0, 0]]), 1);
        assert_eq!(halve_block([[10, 11], [12, 13]]), 12);
        assert_eq!(halve_block([[255, 255], [255, 254]]), 255);
        assert_eq!(halve_block([[0, 0], [1, 1]]), 1);
        assert_eq!(halve_block([[1, 0], [0, 0]]), 1);
    }

    /// A 2x2 page of `indices` under row 0: entry 0 the colour key (black),
    /// 1 red, 2 blue, 3 green and 4 white.
    fn marni_texture(indices: Vec<u8>) -> Texture8 {
        indexed_texture(
            indices,
            &[
                [0, 0, 0, 255],
                [255, 0, 0, 255],
                [0, 0, 255, 255],
                [0, 255, 0, 255],
                [255, 255, 255, 255],
            ],
        )
    }

    const WHOLE: MarniSurface = MarniSurface {
        base: 0,
        width: 2,
        origin: 0,
    };
    const ROW0: MarniPalette = MarniPalette::Row(0);

    #[test]
    fn a_marni_texel_is_transparent_only_where_its_colour_is_0() {
        let mut texture = marni_texture(vec![0, 1, 5, 5]);
        texture.stp = vec![false; crate::model::PALETTE_ROW_LEN];
        assert_eq!(WHOLE.texel(&texture, ROW0, 0, 0), ([0, 0, 0, 0], false));
        assert_eq!(WHOLE.texel(&texture, ROW0, 1, 0).0, [255, 0, 0, 255]);
        // Entry 5 is black: transparent as it is, 0x8001 when it is a
        // character's and STP.
        let character = MarniPalette::Strips([0; 4]);
        assert_eq!(WHOLE.texel(&texture, character, 0, 1).0, [0, 0, 0, 0]);
        texture.stp[5] = true;
        assert_eq!(
            WHOLE.texel(&texture, character, 0, 1),
            ([8, 0, 0, 255], true)
        );
        // Entry 0's STP black isn't turned, nor is any of an object's or a
        // door's.
        texture.stp[0] = true;
        assert_eq!(WHOLE.texel(&texture, character, 0, 0).0, [0, 0, 0, 0]);
        assert_eq!(WHOLE.texel(&texture, ROW0, 0, 1), ([0, 0, 0, 0], true));
        assert!(WHOLE.keyed(&texture, ROW0));
        assert!(!WHOLE.keyed(&marni_texture(vec![1, 2, 3, 4]), ROW0));
    }

    #[test]
    fn marni_sampling_is_exact_on_a_texel_centre() {
        let texture = marni_texture(vec![1, 2, 3, 4]);
        let at = |u, v| sample_marni(&texture, WHOLE, ROW0, u, v).0;
        assert_eq!(at(0.25, 0.25), [255, 0, 0, 255]);
        assert_eq!(at(0.75, 0.25), [0, 0, 255, 255]);
        assert_eq!(at(0.25, 0.75), [0, 255, 0, 255]);
        assert_eq!(at(0.75, 0.75), [255, 255, 255, 255]);
    }

    #[test]
    fn marni_sampling_lerps_rows_then_columns_with_llvmpipes_rounding() {
        let texture = marni_texture(vec![1, 2, 3, 4]);
        let at = |u, v| sample_marni(&texture, WHOLE, ROW0, u, v).0;
        // Halfway across: weight 128 of 256, `lp_build_lerp`'s rounding.
        assert_eq!(at(0.5, 0.25), [127, 0, 128, 255]);
        assert_eq!(lerp_unorm8(128, 255, 0), 127);
        assert_eq!(lerp_unorm8(128, 0, 255), 128);
        // Halfway down the left column, and in the middle of all four.
        assert_eq!(at(0.25, 0.5), [127, 128, 0, 255]);
        let top = [127u8, 0, 128];
        let bottom = [lerp_unorm8(128, 0, 255), 255, lerp_unorm8(128, 0, 255)];
        let mid: [u8; 3] = std::array::from_fn(|c| lerp_unorm8(128, top[c], bottom[c]));
        assert_eq!(at(0.5, 0.5)[..3], mid);
    }

    #[test]
    fn marni_sampling_wraps_at_the_surface_edge() {
        let texture = marni_texture(vec![1, 2, 1, 2]);
        // u 0 is halfway between the last column and the first.
        assert_eq!(
            sample_marni(&texture, WHOLE, ROW0, 0.0, 0.25).0,
            [128, 0, 127, 255]
        );
        assert_eq!(wrapped_axis(0.0, 2), (1, 0, 128));
        assert_eq!(wrapped_axis(0.25, 2), (0, 1, 0));
        assert_eq!(wrapped_axis(0.999, 2), (1, 0, 127));
    }

    /// The texels of a coordinate on the texture, off either end of it and
    /// far off it are the plain modulo's.
    #[test]
    fn a_wrapped_texel_is_the_modulo_of_its_place() {
        for size in [1u32, 2, 3, 128, 256] {
            for step in -5000..5000 {
                let coordinate = step as f32 / 1000.0;
                let fixed = (coordinate * (size as f32 * 256.0)).round_ties_even() as i32 - 128;
                let texel = |place: i32| place.rem_euclid(size as i32) as usize;
                assert_eq!(
                    wrapped_axis(coordinate, size),
                    (
                        texel(fixed >> 8),
                        texel((fixed >> 8) + 1),
                        (fixed & 0xFF) as u16
                    ),
                    "{coordinate} of {size}"
                );
            }
        }
        // What isn't a place, and what the clamp holds.
        for coordinate in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(wrapped_axis(coordinate, 4), (3, 0, 128), "{coordinate}");
        }
    }

    #[test]
    fn marni_sampling_filters_the_keys_alpha_with_its_colour() {
        let texture = marni_texture(vec![0, 1, 0, 1]);
        assert_eq!(sample_marni(&texture, WHOLE, ROW0, 0.25, 0.25).0[3], 0);
        // Next to the key, its black and its alpha take half the weight.
        assert_eq!(
            sample_marni(&texture, WHOLE, ROW0, 0.5, 0.25).0,
            [128, 0, 0, 128]
        );
    }

    /// A 512 x 1 texture whose 128-column strips are entries 1 to 4 of
    /// [`marni_texture`]'s CLUT: red, blue, green and white.
    fn wide_texture() -> Texture8 {
        Texture8 {
            width: 512,
            height: 1,
            indices: (0..512).map(|column| (column / 128 + 1) as u8).collect(),
            ..marni_texture(Vec::new())
        }
    }

    #[test]
    fn a_wide_tim_is_two_surfaces_split_at_column_256() {
        let texture = wide_texture();
        let triangle = |page_x: u16| Triangle {
            page_x,
            ..match scene_triangle(1) {
                SceneItem::Triangle(triangle) => triangle,
                _ => unreachable!(),
            }
        };
        assert_eq!(
            marni_surface(&triangle(128), &texture),
            MarniSurface {
                base: 0,
                width: 256,
                origin: 0,
            }
        );
        let second = marni_surface(&triangle(256), &texture);
        assert_eq!(
            second,
            MarniSurface {
                base: 256,
                width: 256,
                origin: 256,
            }
        );
        // Its UVs are over its own width less one, and it wraps at its own
        // edges: column 511's right neighbour is 256, green to white.
        let vertex = RasterVertex {
            position: [0.0; 2],
            w: 1.0,
            u: 511.0,
            v: 0.0,
            shade: [1.0; 3],
        };
        assert_eq!(second.uv(&vertex, &texture), [1.0, 0.0]);
        assert_eq!(
            sample_marni(&texture, second, ROW0, 1.0, 0.5).0,
            [lerp_unorm8(128, 255, 0), 255, lerp_unorm8(128, 255, 0), 255]
        );
    }

    /// A 512 x 1 character texture, every texel entry 1, which palette rows
    /// 0 to 3 make red, blue, green and white.
    fn character_texture() -> Texture8 {
        let mut palettes = vec![[0u8; 4]; 4 * crate::model::PALETTE_ROW_LEN];
        for (row, colour) in [
            [255, 0, 0, 255],
            [0, 0, 255, 255],
            [0, 255, 0, 255],
            [255; 4],
        ]
        .into_iter()
        .enumerate()
        {
            palettes[row * crate::model::PALETTE_ROW_LEN + 1] = colour;
        }
        Texture8 {
            width: 512,
            height: 1,
            indices: vec![1; 512],
            palettes,
            stp: Vec::new(),
        }
    }

    /// A triangle of a character's part laid out as `strips`, on `page_x`.
    fn character_triangle(strips: [u8; 4], surface: MarniTexture, page_x: u16) -> Triangle {
        Triangle {
            page_x,
            palette_row: 3,
            marni: Some(MarniPart { strips, surface }),
            queue_key: 0.0,
            marni_half: 0.0,
            ..match scene_triangle(1) {
                SceneItem::Triangle(triangle) => triangle,
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn a_characters_strips_take_their_own_palettes_whatever_the_packets_clut() {
        let texture = character_texture();
        let colour = |triangle: &Triangle, column: usize| {
            let surface = marni_surface(triangle, &texture);
            let x = column - surface.base as usize;
            surface.texel(&texture, MarniPalette::of(triangle), x, 0).0
        };
        // Strip k through palette k, the packet's CLUT row (3) unused.
        let triangle = character_triangle([0, 1, 2, 3], MarniTexture::First, 0);
        assert_eq!(colour(&triangle, 127), [255, 0, 0, 255]);
        assert_eq!(colour(&triangle, 128), [0, 0, 255, 255]);
        // Id 0x36's strips: 0, 0, 1 and 2.
        let g6 = character_triangle(
            crate::model::MarniLayout::enemy(0x36).strips,
            MarniTexture::First,
            0,
        );
        assert_eq!(colour(&g6, 128), [255, 0, 0, 255]);
        assert_eq!(colour(&g6, 255), [255, 0, 0, 255]);
        // Filtering across the seam mixes the two strips' colours.
        let surface = marni_surface(&triangle, &texture);
        let at_seam = sample_marni(
            &texture,
            surface,
            MarniPalette::of(&triangle),
            128.0 / 256.0,
            0.5,
        );
        assert_eq!(
            at_seam.0,
            [lerp_unorm8(128, 255, 0), 0, lerp_unorm8(128, 0, 255), 255]
        );
    }

    #[test]
    fn the_baked_texels_are_the_surfaces_texels() {
        let mut texture = character_texture();
        texture.stp = vec![false; texture.palettes.len()];
        texture.stp[5] = true;
        texture.indices[3] = 5;
        for palette in [
            MarniPalette::Row(1),
            MarniPalette::Strips([0, 1, 2, 3]),
            MarniPalette::Strips([0, 0, 1, 2]),
        ] {
            let texels = MarniTexels::new(&texture, palette);
            // The last runs past the TIM's columns.
            for base in [0, 128, 256, 384] {
                let surface = MarniSurface {
                    base,
                    width: 256,
                    origin: base,
                };
                for y in 0..texture.height as usize {
                    for x in 0..surface.width as usize {
                        assert_eq!(
                            texels.texel(&texture, surface, x, y),
                            surface.texel(&texture, palette, x, y),
                            "{palette:?} {base} ({x}, {y})"
                        );
                    }
                }
                assert_eq!(
                    texels.keyed(&texture, surface),
                    surface.keyed(&texture, palette)
                );
            }
        }
    }

    #[test]
    fn a_part_on_pages_1_and_2_samples_the_256_columns_from_128() {
        let texture = character_texture();
        let triangle = character_triangle([0, 1, 2, 3], MarniTexture::From128, 128);
        let surface = marni_surface(&triangle, &texture);
        assert_eq!(
            surface,
            MarniSurface {
                base: 128,
                width: 256,
                origin: 128,
            }
        );
        let palette = MarniPalette::of(&triangle);
        // Columns 255 and 256 are neighbours in it, blue to green, ...
        assert_eq!(
            sample_marni(&texture, surface, palette, 128.0 / 256.0, 0.5).0,
            [0, lerp_unorm8(128, 0, 255), lerp_unorm8(128, 255, 0), 255]
        );
        // ... and it wraps at its own edge: column 383's neighbour is 128.
        assert_eq!(
            sample_marni(&texture, surface, palette, 1.0, 0.5).0,
            [0, lerp_unorm8(128, 255, 0), lerp_unorm8(128, 0, 255), 255]
        );
    }

    /// Classic Rebirth's loader gives every character texture 256 columns, so
    /// a TIM of 128 (enemy 0x37's) or the last 128 of one of 384 (a scene
    /// character's) leaves half of it unwritten. A coordinate is over 255 all
    /// the same, and what the unwritten half holds isn't opaque throughout,
    /// so the part is queued: 0x37's tentacles cover the blood sprites behind
    /// them and not those in front (`g5_death_704`). A room object's texture
    /// is as wide as its TIM.
    #[test]
    fn a_characters_texture_is_256_wide_and_keyed_past_its_tims_columns() {
        let filtered = |surface, page_x| Triangle {
            filtered: true,
            ..character_triangle([0, 1, 2, 3], surface, page_x)
        };
        for (tim, page_x, which, base) in [
            (128, 0, MarniTexture::First, 0),
            (384, 256, MarniTexture::Second, 256),
        ] {
            let texture = Texture8 {
                width: tim,
                indices: vec![1; tim as usize],
                ..character_texture()
            };
            let triangle = filtered(which, page_x);
            let surface = marni_surface(&triangle, &texture);
            assert_eq!((surface.base, surface.width), (base, 256));
            let vertex = RasterVertex {
                position: [0.0; 2],
                w: 1.0,
                u: (base + 127) as f32,
                v: 0.0,
                shade: [1.0; 3],
            };
            let [u, _] = surface.uv(&vertex, &texture);
            assert_eq!(u, 127.0 / 255.0);
            let palette = MarniPalette::of(&triangle);
            assert_eq!(sample_marni(&texture, surface, palette, u, 0.5).0[3], 255);
            // The left edge is filtered half with column 255.
            let edge = sample_marni(&texture, surface, palette, 0.0, 0.5).0[3];
            assert_eq!(edge, lerp_unorm8(128, 0, 255));
            let page = KnockoutTwins::default().get(&texture, &triangle);
            assert!(page.keyed, "{tim}");
            let object = Triangle {
                marni: None,
                palette_row: 0,
                ..triangle
            };
            assert_eq!(marni_surface(&object, &texture).width, 128);
            assert!(!KnockoutTwins::default().get(&texture, &object).keyed);
        }
        // One that fills it has no such texel.
        let triangle = filtered(MarniTexture::Second, 256);
        let page = KnockoutTwins::default().get(&character_texture(), &triangle);
        assert!(!page.keyed);
    }

    #[test]
    fn a_packet_past_column_256_of_a_part_with_low_pages_wraps_into_the_first_texture() {
        let texture = character_texture();
        let triangle = character_triangle([0, 1, 2, 3], MarniTexture::First, 256);
        let surface = marni_surface(&triangle, &texture);
        assert_eq!(
            surface,
            MarniSurface {
                base: 0,
                width: 256,
                origin: 256,
            }
        );
        // Column 300's coordinate is 44 in the first texture: red, strip 0.
        let vertex = RasterVertex {
            position: [0.0; 2],
            w: 1.0,
            u: 300.0,
            v: 0.0,
            shade: [1.0; 3],
        };
        let [u, _] = surface.uv(&vertex, &texture);
        assert_eq!(u, 44.0 / 255.0);
        let colour = sample_marni(&texture, surface, MarniPalette::of(&triangle), u, 0.5).0;
        assert_eq!(colour[..3], [255, 0, 0]);
    }

    /// The textures `MarniPart::mark` gives the packets on `pages` of part
    /// `part` of a model laid out as `layout`, a packet's `None` where it
    /// isn't drawn.
    fn marked(
        layout: Option<crate::model::MarniLayout>,
        part: usize,
        pages: &[u16],
    ) -> Vec<Option<MarniTexture>> {
        let prim = |tsb: u16| TmdPrim {
            vertices: [0, 1, 2],
            normals: [0, 0, 0],
            uv: [[0, 0]; 3],
            clut: 0,
            tsb,
            textured: true,
            blend: false,
            mix: PacketMix::Weighted,
            raw_y: false,
            flat_color: None,
            quad: None,
            uv_nudge: [0; 3],
        };
        let object = TmdObject {
            vertices: vec![[0; 3]; 3],
            normals: vec![[0, 0, 4096]],
            prims: pages.iter().map(|&page| prim(page)).collect(),
            size: DrawSize::Whole,
            screen: None,
        };
        let mut triangles: Vec<Triangle> = pages
            .iter()
            .map(|&page| Triangle {
                marni: None,
                queue_key: 0.0,
                marni_half: 0.0,
                // The page in `uv_nudge` too, to find it after a drop.
                uv_nudge: [page as u8; 3],
                ..character_triangle([0; 4], MarniTexture::First, page * 128)
            })
            .collect();
        MarniPart::mark(layout, part, &object, &mut triangles, 0);
        pages
            .iter()
            .map(|&page| {
                let triangle = triangles.iter().find(|t| t.uv_nudge[0] == page as u8)?;
                Some(triangle.marni?.surface)
            })
            .collect()
    }

    #[test]
    fn a_parts_pages_choose_its_texture() {
        use MarniTexture::{First, From128, Second};
        let player = Some(crate::model::MarniLayout::CHARACTER);
        // Pages 1 and 2 exactly: the column-128 texture.
        assert_eq!(marked(player, 0, &[1, 2]), [Some(From128); 2]);
        // From page 2 alone: the second.
        assert_eq!(marked(player, 0, &[2, 3]), [Some(Second); 2]);
        // Anything else: the first, page 2 wrapping into it.
        assert_eq!(marked(player, 0, &[0, 2]), [Some(First); 2]);
        assert_eq!(marked(player, 0, &[1]), [Some(First)]);
        // A model of another kind is left alone.
        assert_eq!(marked(None, 0, &[1, 2]), [None, None]);
    }

    #[test]
    fn the_gpu_takes_the_packets_a_split_part_drops() {
        // 0x36's part 2 draws pages 0, 1 and 3: a packet a replacement puts
        // on page 2 is in neither of its objects.
        let mut parts = vec![triangle_object([[0, 0, 600], [0, -100, 600], [100, 0, 600]]); 3];
        parts[2].prims[0].tsb = 2;
        let model = std::sync::Arc::new(crate::model::Emd {
            skeleton: crate::model::Skeleton {
                relative: vec![[0; 3]; 3],
                children: vec![Vec::new(); 3],
            },
            keyframes: Vec::new(),
            clips: Vec::new(),
            damage_clips: Vec::new(),
            damage_keyframes: Vec::new(),
            banks: Vec::new(),
            mesh: Tmd { objects: parts },
            texture: character_texture(),
            morphs: Vec::new(),
            triangles: Vec::new(),
            marni: Some(crate::model::MarniLayout::enemy(0x36)),
        });
        let joints = [identity(); 3];
        let camera = straight_camera();
        let drawn = |gpu: bool| {
            let mut framebuffer = Framebuffer::new();
            if gpu {
                framebuffer.record();
            }
            framebuffer.draw_character_unlit(&model, &joints, &camera, [0, 0]);
            framebuffer
        };
        // Both draw through Marni's surfaces, so both drop it.
        let software = drawn(false);
        let mut alone = Framebuffer::new();
        let mut first_two = (*model).clone();
        first_two.mesh.objects.truncate(2);
        alone.draw_character_unlit(&std::sync::Arc::new(first_two), &joints, &camera, [0, 0]);
        assert!(software.rgba == alone.rgba);
        assert!(
            alone
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[..3] != [0; 3])
        );
        let gpu = drawn(true);
        let models: Vec<usize> = gpu
            .list()
            .expect("recording")
            .items
            .iter()
            .filter_map(|item| match &item.kind {
                crate::draw2d::Kind::Model(model) => Some(model.corners().len()),
                _ => None,
            })
            .collect();
        assert_eq!(models, [6]);
    }

    #[test]
    fn a_split_parts_second_object_draws_through_the_second_texture() {
        use MarniTexture::{First, Second};
        let enemy = |id| Some(crate::model::MarniLayout::enemy(id));
        // 0x34's part 10: pages 0 and 1 first, page 2 second, page 3 nowhere.
        assert_eq!(
            marked(enemy(0x34), 10, &[0, 1, 2, 3]),
            [Some(First), Some(First), Some(Second), None]
        );
        // 0x36's part 2: page 3 second, page 2 nowhere.
        assert_eq!(
            marked(enemy(0x36), 2, &[0, 2, 3]),
            [Some(First), None, Some(Second)]
        );
        // Its other parts are whole: page 2 wraps into the first.
        assert_eq!(marked(enemy(0x36), 1, &[0, 2]), [Some(First); 2]);
    }

    /// A model triangle over the 2x2 page `indices`, its texels four times
    /// magnified (u from 0 to 8 over 0 to 8 pixels, the page's size less one
    /// being 1) and its hypotenuse at `x + y = edge`, drawn over blue.
    fn magnified_triangle(filtered: bool, indices: Vec<u8>, edge: f32) -> Framebuffer {
        let texture = marni_texture(indices);
        let corner = |x: f32, y: f32| RasterVertex {
            position: [x, y],
            w: 1.0,
            u: x / 8.0,
            v: y / 8.0,
            shade: [1.0; 3],
        };
        let triangle = Triangle {
            raster: [corner(0.0, 0.0), corner(edge, 0.0), corner(0.0, edge)],
            filtered,
            ..match scene_triangle(1) {
                SceneItem::Triangle(triangle) => triangle,
                _ => unreachable!(),
            }
        };
        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&solid_image(320, 240, [0, 0, 255, 255]));
        framebuffer.rasterize_triangles(&texture, vec![triangle]);
        framebuffer
    }

    /// The colour [`magnified_triangle`] gives the display pixel whose centre
    /// is at game position `(x, y)`: the triangle is drawn half a display
    /// pixel on, so the pixel samples a quarter of a game pixel back.
    fn display_texel(indices: &[u8], x: f32, y: f32) -> [u8; 4] {
        let texture = marni_texture(indices.to_vec());
        sample_marni(&texture, WHOLE, ROW0, (x - 0.25) / 8.0, (y - 0.25) / 8.0).0
    }

    #[test]
    fn a_filtered_triangle_is_bilinear_on_the_display_and_halved() {
        let indices = [1, 2, 3, 4];
        // Unfiltered: u over the size, the nearest texel, on the frame.
        let nearest = magnified_triangle(false, indices.to_vec(), 8.0);
        assert_eq!(framebuffer_pixel(&nearest, 2, 1), [255, 0, 0, 255]);
        // Filtered: each of pixel (2, 1)'s four display pixels samples at its
        // own centre, a quarter pixel each way.
        let filtered = magnified_triangle(true, indices.to_vec(), 8.0);
        let quarters = [
            [
                display_texel(&indices, 2.25, 1.25),
                display_texel(&indices, 2.75, 1.25),
            ],
            [
                display_texel(&indices, 2.25, 1.75),
                display_texel(&indices, 2.75, 1.75),
            ],
        ];
        let expected: [u8; 3] = std::array::from_fn(|c| {
            halve_block([
                [quarters[0][0][c], quarters[0][1][c]],
                [quarters[1][0][c], quarters[1][1][c]],
            ])
        });
        assert_eq!(framebuffer_pixel(&filtered, 2, 1)[..3], expected);
        // Red, blue and green all reach it.
        assert!(expected.iter().all(|&channel| channel > 0), "{expected:?}");
    }

    /// RE 2's own projected polygons lie on the display too: `Sort_GT_neo`
    /// (`0x436A90`) queues `status_file`'s binders as packets, whose corners
    /// Marni doubles, so a sloping edge covers part of a pixel.
    #[test]
    fn a_screen_polygons_edge_is_drawn_on_the_display() {
        let model = std::sync::Arc::new(crate::ivm::Ivm {
            texture: Texture8 {
                width: 2,
                height: 2,
                indices: vec![1; 4],
                palettes: vec![[0; 4], [200, 200, 200, 255]],
                stp: Vec::new(),
            },
            objects: Vec::new(),
        });
        let polygon = ScreenPolygon {
            corners: [[10, 10], [30, 10], [10, 50], [0, 0]],
            uv: [[0; 2]; 4],
            count: 3,
            palette_row: 0,
        };
        let mut framebuffer = Framebuffer::new();
        framebuffer.fill_rect([0, 0, 320, 240], [0, 0, 0, 255]);
        framebuffer.draw_screen_polygons(&model, &[polygon], None);
        let levels: std::collections::BTreeSet<u8> =
            framebuffer.rgba.chunks(4).map(|pixel| pixel[0]).collect();
        assert!(levels.contains(&0) && levels.contains(&200));
        assert!(levels.iter().any(|level| (1..200).contains(level)));
    }

    #[test]
    fn a_display_pixel_of_a_silhouette_weighs_a_quarter() {
        // The hypotenuse at x + y = 7.25, drawn half a display pixel on, so at
        // 7.75: of pixel (3, 4)'s display pixels only the top left's centre,
        // (3.25, 4.25), is inside.
        let indices = [1, 2, 3, 4];
        let filtered = magnified_triangle(true, indices.to_vec(), 7.25);
        let inside = display_texel(&indices, 3.25, 4.25);
        let expected: [u8; 3] = std::array::from_fn(|c| {
            halve_block([[inside[c], [0, 0, 255][c]], [[0, 0, 255][c]; 2]])
        });
        assert_eq!(framebuffer_pixel(&filtered, 3, 4)[..3], expected);
    }

    #[test]
    fn a_keyed_texture_blends_its_fringe_over_the_frame_and_writes_no_depth() {
        // Key on the left, red on the right, over blue.
        let filtered = magnified_triangle(true, vec![0, 1, 0, 1], 8.0);
        // Left of the texels' midline the key's half-alpha fringe shows the
        // blue behind it, not black.
        let fringe = framebuffer_pixel(&filtered, 3, 0);
        assert!(fringe[0] > 0 && fringe[2] > 0, "{fringe:?}");
        assert_eq!(fringe[1], 0);
        // Its texture has a transparent texel, so Marni queues it.
        let texture = marni_texture(vec![0, 1, 0, 1]);
        assert!(WHOLE.keyed(&texture, ROW0));
        // No depth: an opaque triangle drawn after, behind it, still shows.
        let mut framebuffer = Framebuffer::new();
        let near = Triangle {
            raster: std::array::from_fn(|corner| RasterVertex {
                position: [[0.0, 0.0], [8.0, 0.0], [0.0, 8.0]][corner],
                w: 1.0,
                u: [0.0, 1.0, 0.0][corner],
                v: [0.0, 0.0, 1.0][corner],
                shade: [1.0; 3],
            }),
            filtered: true,
            ..match scene_triangle(1) {
                SceneItem::Triangle(triangle) => triangle,
                _ => unreachable!(),
            }
        };
        let far = Triangle {
            raster: near.raster.map(|vertex| RasterVertex { w: 4.0, ..vertex }),
            filtered: false,
            ..near
        };
        framebuffer.with_display(|display| {
            let mut depth = display.depth_buffer();
            let page = KnockoutTwins::default().get(&texture, &near);
            display.rasterize(&texture, &near, page, &mut depth);
            let opaque = marni_texture(vec![2, 2, 2, 2]);
            display.rasterize(&opaque, &far, PageFlags::default(), &mut depth);
        });
        assert_eq!(framebuffer_pixel(&framebuffer, 1, 1), [0, 0, 255, 255]);
    }

    /// RE2's `H / 2` in the scene tests.
    const HALF: f32 = 100.0;

    /// A body over game pixels 0 to 32 at view Z `z` under `H / 2` `half`,
    /// sampling texture `texture` between its texels 0 and 1.
    fn re2_body(z: f32, half: f32, texture: usize) -> SceneItem<'static> {
        let corner = |x: f32, y: f32| RasterVertex {
            position: [x, y],
            w: z,
            u: 1.0,
            v: 1.0,
            shade: [1.0; 3],
        };
        let raster = [corner(0.0, 0.0), corner(32.0, 0.0), corner(0.0, 32.0)];
        SceneItem::Triangle(Triangle {
            raster,
            filtered: true,
            queue_key: marni_queue_key(&raster, half),
            marni_half: half,
            texture,
            ..match scene_triangle(1) {
                SceneItem::Triangle(triangle) => triangle,
                _ => unreachable!(),
            }
        })
    }

    /// `items` drawn as an RE2 scene on the display over black, through
    /// textures 0 (red, keyed by its far corner), 1 (red) and 2 (blue), and
    /// `page` for the masks and effect page 0; the frame and the display's
    /// depth after.
    fn re2_frame(items: &[SceneItem<'_>], page: &Image, half: f32) -> (Framebuffer, Vec<u32>) {
        let mut keyed = vec![1; 16];
        keyed[15] = 0;
        let textures = [
            marni_texture(keyed),
            marni_texture(vec![1; 16]),
            marni_texture(vec![2; 16]),
        ];
        let textures: Vec<&Texture8> = textures.iter().collect();
        let mut framebuffer = Framebuffer::new();
        framebuffer.with_display(|display| {
            display.clear();
            let mut depth = display.depth_buffer();
            let pages = [Some(page)];
            display.draw_scene(&textures, Some(page), &pages, items, Some(half), &mut depth);
            recycle_depth(depth);
        });
        let depth = DEPTH_POOL.with(|pool| pool.take());
        (framebuffer, depth)
    }

    /// An RE2 scene on the display: a keyed red body at view Z `body` under
    /// `sprite`, which samples a green page; the colour at game pixel (6, 6).
    fn re2_scene(body: f32, sprite: SceneItem<'_>) -> [u8; 4] {
        let green = effect_image(&[[0, 255, 0, 255]; 4]);
        let (frame, _) = re2_frame(&[sprite, re2_body(body, HALF, 0)], &green, HALF);
        framebuffer_pixel(&frame, 6, 6)
    }

    fn fire(z: i32) -> SceneItem<'static> {
        SceneItem::Effect(EffectQuad {
            op: EffectBlend::Add,
            z: Some(z),
            ..effect_quad(0, [4, 4], [4, 4], [255; 3], 0)
        })
    }

    fn re2_mask(z: i32) -> SceneItem<'static> {
        SceneItem::Mask(MaskQuad {
            key: 200,
            uv: (0, 0),
            pos: (5, 5),
            size: (2, 2),
            z: Some(z),
        })
    }

    /// The display's depth value of `sz`.
    fn sz_depth(sz: f32) -> u32 {
        (sz * crate::raster::DEPTH_CLEAR as f32).round_ties_even() as u32
    }

    #[test]
    fn a_fire_shares_the_alpha_queue_with_the_keyed_bodies() {
        // A farther keyed body draws first, and the fire adds over it ...
        assert_eq!(re2_scene(400.0, fire(200)), [255, 255, 0, 255]);
        // ... and a nearer one after, over the fire.
        assert_eq!(re2_scene(150.0, fire(200)), [255, 0, 0, 255]);
        // A fire behind the opaque depth is hidden: an opaque effect at 100
        // writes its depth, and the fire at 200 queued after fails it.
        let page = effect_image(&[[0, 0, 255, 255]; 4]);
        let items = [
            SceneItem::Effect(EffectQuad {
                z: Some(150),
                ..effect_quad(0, [4, 4], [4, 4], [255; 3], 0)
            }),
            fire(200),
        ];
        let (frame, _) = re2_frame(&items, &page, HALF);
        assert_eq!(framebuffer_pixel(&frame, 6, 6), [0, 0, 255, 255]);
    }

    #[test]
    fn an_re2_mask_writes_its_depth_over_a_farther_keyed_body() {
        // The body is queued, so it draws after the mask, but behind it.
        assert_eq!(re2_scene(400.0, re2_mask(200)), [0, 255, 0, 255]);
        // In front of it, it covers it.
        assert_eq!(re2_scene(150.0, re2_mask(200)), [255, 0, 0, 255]);
    }

    #[test]
    fn a_keyed_mask_is_queued_over_an_opaque_body_and_writes_no_depth() {
        // Texel (1, 1) of the mask's page is transparent.
        let keyed = effect_image(&[[0, 255, 0, 255], [0, 255, 0, 255], [0, 255, 0, 255], [0; 4]]);
        let opaque = effect_image(&[[0, 255, 0, 255]; 4]);
        let items = [re2_mask(200), re2_body(400.0, HALF, 1)];
        // Display pixel (11, 11), under texel (0, 0): the mask's colour.
        let at = |depth: &[u32]| depth[11 * 640 + 11];
        let (frame, depth) = re2_frame(&items, &keyed, HALF);
        assert_eq!(framebuffer_pixel(&frame, 5, 5), [0, 255, 0, 255]);
        // Queued after the body, it leaves the body's depth ...
        assert_eq!(at(&depth), sz_depth(marni_sz(HALF, 400.0)));
        // ... where an opaque one writes its own in its place, which the body
        // then fails.
        let (frame, depth) = re2_frame(&items, &opaque, HALF);
        assert_eq!(framebuffer_pixel(&frame, 5, 5), [0, 255, 0, 255]);
        assert_eq!(at(&depth), sz_depth(marni_sz(HALF, 200.0)));
    }

    /// Marni queues a shadow, so it goes over an opaque body collected after
    /// it, wherever the body lies behind the shadow's plane.
    #[test]
    fn an_re2_shadow_is_queued_over_what_is_below_its_plane() {
        let page = effect_image(&[[0; 4]; 4]);
        let cover = solid_image(1, 1, [255, 255, 255, 255]);
        let shadow = |z: f32| {
            let corner = |x: f32, y: f32| crate::raster::GlVertex {
                x,
                y,
                depth: depth_ndc(z),
                w: z,
                u: 0.0,
                v: 0.0,
                color: [0.0, 0.0, 0.0, 1.0],
            };
            SceneItem::Shadow(ShadowPoly {
                key: z as u32,
                queue_key: marni_mean_sz([marni_sz(HALF, z); 3]),
                triangles: vec![[corner(0.0, 0.0), corner(40.0, 0.0), corner(0.0, 40.0)]],
                texture: &cover,
            })
        };
        let at = |depth: &[u32]| depth[11 * 640 + 11];
        // The body is at 400: a nearer shadow blackens it and leaves its
        // depth, and a farther one is behind it.
        let bare = framebuffer_pixel(&re2_frame(&[re2_body(400.0, HALF, 1)], &page, HALF).0, 5, 5);
        for (z, shown) in [(200.0, [0, 0, 0, 255]), (600.0, bare)] {
            let items = [shadow(z), re2_body(400.0, HALF, 1)];
            let (frame, depth) = re2_frame(&items, &page, HALF);
            assert_eq!(framebuffer_pixel(&frame, 5, 5), shown, "{z}");
            assert_eq!(at(&depth), sz_depth(marni_sz(HALF, 400.0)));
        }
        assert_ne!(bare, [0, 0, 0, 255]);
    }

    /// Marni draws a shadow as it draws a model: at the same corners both
    /// cover the same display pixels.
    #[test]
    fn an_re2_shadow_covers_the_pixels_a_model_does() {
        let body = || re2_body(400.0, HALF, 1);
        let (_, depth) = re2_frame(&[body()], &effect_image(&[[0; 4]; 4]), HALF);
        let SceneItem::Triangle(triangle) = body() else {
            unreachable!()
        };
        let texture = solid_image(1, 1, [255; 4]);
        let poly = ShadowPoly {
            key: 0,
            queue_key: 0.0,
            triangles: vec![triangle.raster.map(|vertex| crate::raster::GlVertex {
                x: vertex.position[0],
                y: vertex.position[1],
                depth: 0.0,
                w: vertex.w,
                u: 0.0,
                v: 0.0,
                color: [1.0; 4],
            })],
            texture: &texture,
        };
        let mut covered = vec![false; depth.len()];
        let kind = ShadowDepth::Marni(HALF);
        shadow_fragments(&poly, 640, 480, 2.0, None, kind, |pixel, _, _| {
            covered[pixel] = true;
        });
        let model: Vec<_> = depth
            .iter()
            .map(|&depth| depth != crate::raster::DEPTH_CLEAR)
            .collect();
        assert!(covered.contains(&true));
        assert_eq!(covered, model);
    }

    #[test]
    fn a_sprite_past_the_far_plane_or_before_the_near_one_is_not_drawn() {
        let green = effect_image(&[[0, 255, 0, 255]; 4]);
        let opaque = |z| {
            SceneItem::Effect(EffectQuad {
                z: Some(z),
                ..effect_quad(0, [4, 4], [4, 4], [255; 3], 0)
            })
        };
        let shown = |z| framebuffer_pixel(&re2_frame(&[opaque(z)], &green, HALF).0, 6, 6);
        assert_eq!(shown(200), [0, 255, 0, 255]);
        // A wrapped short's depth: its `sz` is past 1.
        assert_eq!(shown(-32536), [0; 4]);
        // Nearer than `H / 2`: `sz` below 0.
        assert_eq!(shown(99), [0; 4]);
    }

    #[test]
    fn a_water_object_is_queued_by_its_sz_and_scales_what_is_behind_it() {
        let green = effect_image(&[[0, 255, 0, 255]; 4]);
        // A blue `SRCCOLOR` object nearer than a red body, listed first.
        let water = match re2_body(150.0, HALF, 2) {
            SceneItem::Triangle(triangle) => SceneItem::Triangle(Triangle {
                blend: true,
                mix: PacketMix::SourceColour,
                ..triangle
            }),
            _ => unreachable!(),
        };
        let (frame, depth) = re2_frame(&[water, re2_body(400.0, HALF, 1)], &green, HALF);
        // Queued, it draws after the body and scales it by its own colour:
        // red times blue is black, and blue times itself is blue ...
        assert_eq!(framebuffer_pixel(&frame, 5, 5), [0, 0, 255, 255]);
        // ... and writes no depth over it.
        assert_eq!(depth[11 * 640 + 11], sz_depth(marni_sz(HALF, 400.0)));
    }

    #[test]
    fn marnis_sz_ties_keep_the_queue_order_and_pass_the_depth_test() {
        let green = effect_image(&[[0, 255, 0, 255]; 4]);
        // A keyed body and a fire at the same view Z: the same mean `sz`, so
        // the fire, queued after it, draws after it.
        let (frame, _) = re2_frame(&[re2_body(548.0, HALF, 0), fire(548)], &green, HALF);
        assert_eq!(framebuffer_pixel(&frame, 6, 6), [255, 255, 0, 255]);
        // Two opaque bodies whose view Z differ by less than `sz` shows
        // under `H` 260: the second passes `LESS_EQUAL` over the first.
        assert_eq!(marni_sz(130.0, 16644.0), marni_sz(130.0, 16644.125));
        let items = [re2_body(16644.0, 130.0, 1), re2_body(16644.125, 130.0, 2)];
        let (frame, _) = re2_frame(&items, &green, 130.0);
        assert_eq!(framebuffer_pixel(&frame, 6, 6), [0, 0, 255, 255]);
    }

    /// The draws of an RE2 scene list in order, named, each with whether it
    /// writes depth: what both renderers draw from.
    fn draw_order(items: &[SceneItem<'_>], page: &Image, half: Option<f32>) -> Vec<String> {
        // Texture 0 has a transparent texel, texture 1 none.
        let textures = [marni_texture(vec![1, 1, 1, 0]), marni_texture(vec![1; 4])];
        let textures: Vec<&Texture8> = textures.iter().collect();
        let mut order = Vec::new();
        scene_draws(&textures, Some(page), &[Some(page)], items, half, |draw| {
            order.push(match draw {
                SceneDraw::Shadow(_) => "shadow".to_string(),
                SceneDraw::Triangle { triangle, page, .. } => format!(
                    "body {} {}",
                    triangle.raster[0].w,
                    !writes_no_depth(triangle, &page)
                ),
                SceneDraw::Mask { depth, .. } => {
                    format!("mask {:?}", depth.map(|(_, write)| write))
                }
                SceneDraw::Effect { quad, depth, .. } => {
                    format!("effect {:?} {:?}", quad.z, depth.map(|(_, write)| write))
                }
            });
        });
        order
    }

    #[test]
    fn an_re2_scene_list_draws_the_opaque_in_place_and_the_queue_after_by_sz() {
        let opaque = effect_image(&[[0, 255, 0, 255]; 4]);
        let shadow = ShadowPoly {
            queue_key: marni_mean_sz([marni_sz(HALF, 320.0); 3]),
            ..receding_shadow(&opaque, 320.0, 320.0)
        };
        let plain = |z| {
            SceneItem::Effect(EffectQuad {
                z,
                ..effect_quad(0, [4, 4], [4, 4], [255; 3], 0)
            })
        };
        let items = [
            // Queued: a fire, a keyed body nearer than it and one farther,
            // and a shadow between them.
            fire(300),
            re2_body(150.0, HALF, 0),
            re2_body(500.0, HALF, 0),
            // In place: an opaque body, the mask on its opaque
            // page, an opaque effect and one with no depth of its own.
            SceneItem::Shadow(shadow),
            re2_body(400.0, HALF, 1),
            re2_mask(200),
            plain(Some(250)),
            plain(None),
            // A fire at the keyed body's `sz`, queued after it, stays after.
            fire(150),
        ];
        assert_eq!(
            draw_order(&items, &opaque, Some(HALF)),
            [
                "body 400 true",
                "mask Some(true)",
                "effect Some(250) Some(true)",
                "effect None None",
                "body 500 false",
                "shadow",
                "effect Some(300) Some(false)",
                "body 150 false",
                "effect Some(150) Some(false)",
            ]
        );
        // On a page with a transparent texel the mask and the plain effects
        // are queued too, each at its own `sz`.
        let keyed = effect_image(&[[0, 255, 0, 255], [0, 255, 0, 255], [0, 255, 0, 255], [0; 4]]);
        assert_eq!(
            draw_order(&items[4..8], &keyed, Some(HALF)),
            [
                "body 400 true",
                "effect None None",
                "effect Some(250) Some(false)",
                "mask Some(false)",
            ]
        );
        // Without RE2's `H / 2` the list is painted as it stands, no depth.
        assert_eq!(
            draw_order(&items[5..8], &opaque, None),
            ["mask None", "effect Some(250) None", "effect None None"]
        );
    }

    /// Room 612's see-through pane is unfiltered, and queued all the same: the
    /// shadow behind it is under it.
    #[test]
    fn a_half_blended_screen_is_drawn_after_the_shadow_behind_it() {
        let page = effect_image(&[[0; 4]; 4]);
        let shadow = ShadowPoly {
            queue_key: marni_mean_sz([marni_sz(HALF, 320.0); 3]),
            ..receding_shadow(&page, 320.0, 320.0)
        };
        let SceneItem::Triangle(body) = re2_body(200.0, HALF, 1) else {
            unreachable!()
        };
        let pane = |blend| {
            SceneItem::Triangle(Triangle {
                filtered: false,
                blend,
                ..body
            })
        };
        let items = [pane(true), pane(false), SceneItem::Shadow(shadow)];
        assert_eq!(
            draw_order(&items, &page, Some(HALF)),
            ["body 200 true", "shadow", "body 200 false"]
        );
    }

    /// The GPU renderer's list of an RE2 scene is the software renderer's:
    /// its triangles lit, clipped and queued alike, with what the texture
    /// stage needs of each.
    #[test]
    fn an_re2_scenes_gpu_list_holds_the_software_scenes_triangles() {
        // A triangle 600 in front of a straight camera and a nearer one,
        // the first on texel 1 (red), the second on texel 2 (blue).
        let object = TmdObject {
            vertices: vec![
                [0, 0, 600],
                [0, -100, 600],
                [100, 0, 600],
                [0, 0, 300],
                [0, -100, 300],
                [100, 0, 300],
            ],
            normals: vec![[0, 0, -4096]],
            prims: [0u16, 3]
                .map(|first| TmdPrim {
                    vertices: [first, first + 1, first + 2],
                    normals: [0; 3],
                    uv: [[u8::from(first != 0), 0]; 3],
                    clut: 480 << 6,
                    tsb: 0,
                    textured: true,
                    blend: false,
                    mix: PacketMix::Weighted,
                    raw_y: false,
                    uv_nudge: [0; 3],
                    flat_color: None,
                    quad: None,
                })
                .to_vec(),
            size: DrawSize::Whole,
            screen: None,
        };
        let mesh = Tmd {
            objects: vec![object],
        };
        let joints = [identity()];
        let camera = straight_camera();
        let lighting = Lighting {
            ambient: [4095; 3],
            lights: [Light {
                re2_gain: Some(1),
                ..Light::default()
            }; 3],
        };
        let draws = |texture: &Texture8, lighting: &Lighting, own_light: Option<OwnLight>| {
            let meshes = [EntityMesh {
                mesh: &mesh,
                texture,
                joints: &joints,
                tint: [255; 3],
                blend_weight: None,
                joint_blend: false,
                hidden_joints: 0,
                light_pos: Some([4000, 0, 0]),
                per_joint_light: false,
                own_light,
                light_rotation: None,
                fixed_light: None,
                joint_colours: NO_JOINT_COLOURS,
                hd_name: None,
                marni: None,
                nearest: false,
                complex_object: None,
                view_z_shift: 0,
            }];
            let scene = GameplayScene {
                background: None,
                origin: [0, 0],
                torn_line: 0,
                colour: [0x80; 3],
                meshes: &meshes,
                shadows: &[],
                ribbon: (&[], 0),
                camera: &camera,
                lighting,
                mask_layer: None,
                effect_layer: None,
                mirror_from: 1,
                mirror: None,
                debug: &[],
            };
            scene.marni().map(|marni| {
                assert_eq!(marni.half, re2_near_clip(camera.fov) as f32);
                marni
                    .draws
                    .into_iter()
                    .map(|draw| match draw {
                        MarniDraw::Triangle(triangle) => triangle,
                        other => panic!("{other:?}"),
                    })
                    .collect::<Vec<_>>()
            })
        };
        // Another game's scene has no such list.
        let opaque = marni_texture(vec![1, 2, 1, 2]);
        let unlit = Lighting {
            ambient: [4095; 3],
            lights: [Light::default(); 3],
        };
        assert!(draws(&opaque, &unlit, None).is_none());
        // Opaque, the triangles come in the painter's order, farthest
        // first, and write depth.
        let triangles = draws(&opaque, &lighting, None).unwrap();
        let depths = |triangles: &[MarniTriangle]| -> Vec<f32> {
            triangles
                .iter()
                .map(|triangle| triangle.corners[0].w)
                .collect()
        };
        assert_eq!(depths(&triangles), [600.0, 300.0]);
        for triangle in &triangles {
            assert!(!triangle.blended && !triangle.blend && triangle.half_pixel);
            assert_eq!(
                triangle.sampling,
                MarniSampling::Filtered {
                    base: 0,
                    width: 2,
                    rows: [0; 4],
                    character: false,
                }
            );
            let half = re2_near_clip(camera.fov) as f32;
            assert_eq!(
                triangle.corners[0].sz,
                marni_sz(half, triangle.corners[0].w)
            );
        }
        // With a transparent texel on the texture, every triangle of it is
        // queued, farthest mean `sz` first, and writes none.
        let keyed = marni_texture(vec![1, 2, 0, 2]);
        let triangles = draws(&keyed, &lighting, None).unwrap();
        assert_eq!(depths(&triangles), [600.0, 300.0]);
        assert!(triangles.iter().all(|triangle| triangle.blended));
        // A part lit from its own place is so in the list.
        let mut lamp = Lighting {
            ambient: [0; 3],
            ..lighting
        };
        lamp.lights[0] = Light {
            pos: [1000, -2000, -3000],
            color: [100; 3],
            radius: 9000,
            re2_gain: Some(1),
            ..Light::default()
        };
        let shade = |joints| {
            let own = OwnLight {
                joints,
                lighting: lamp,
            };
            draws(&opaque, &lamp, Some(own)).unwrap()[0].corners[0].shade
        };
        assert!(shade(0b10)[0] > 0.0);
        assert!(shade(0b1)[0] > shade(0b10)[0]);
    }

    /// A one-order door frame: `object` in front of an RE2 or RE1
    /// door camera, in `shading`.
    fn door_frame(
        object: &TmdObject,
        near_clip: bool,
        shading: crate::door::vm::DoorShading,
    ) -> crate::door::vm::Frame<'_> {
        crate::door::vm::Frame {
            camera: crate::door::vm::DoorCamera {
                from: [0, 0, 0],
                to: [0, 0, 100],
                focal: 200,
                near_clip,
            },
            fade: crate::door::vm::Fade {
                fade_type: 2,
                counter: 0,
                state: 0,
            },
            orders: vec![crate::door::vm::OrderFrame {
                flags: 0x8001,
                model: 0,
                parent: None,
                tpage: 0,
                local: identity(),
                matrix: identity(),
                rotation: [0; 3],
                velocity: [0; 3],
                rot_velocity: [0; 3],
                mesh: Some(object),
                vertex_writes: Vec::new(),
                shading,
                light_turn: identity().r,
            }],
            sfx: Vec::new(),
            messages: Vec::new(),
            done: false,
            phase: 0,
            frame: 0,
            hold: 0,
            black: false,
            ambient: [0; 3],
        }
    }

    /// The distinct colours other than black of a door frame whose triangle,
    /// 600 in front of the camera, has edges falling between pixels.
    fn door_colours(near_clip: bool, shading: crate::door::vm::DoorShading) -> usize {
        let object = triangle_object([[0, 0, 600], [0, -100, 600], [100, 0, 600]]);
        let frame = door_frame(&object, near_clip, shading);
        let mut framebuffer = Framebuffer::new();
        draw_door_scene(
            &mut framebuffer,
            &solid_texture([200, 150, 100, 255]),
            &frame,
        );
        let colours: std::collections::BTreeSet<[u8; 4]> = framebuffer
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .filter(|pixel| pixel[..3] != [0, 0, 0])
            .collect();
        colours.len()
    }

    #[test]
    fn an_re2_doors_lit_parts_are_drawn_on_the_display() {
        use crate::door::vm::DoorShading;
        // RE1's door draws one colour, edge pixels included; RE2's halves its
        // display, so the pixels its edges cross are blends.
        assert_eq!(door_colours(false, DoorShading::FullBright), 1);
        assert!(door_colours(true, DoorShading::FullBright) > 1);
        assert!(door_colours(true, DoorShading::Lit) > 1);
    }

    /// The distinct colours other than black of `object` drawn full-bright
    /// through an RE2 door's camera on the display, its texels nearest or not,
    /// over an 8 x 8 checkerboard of red and blue.
    fn checkered_door_colours(object: &TmdObject, nearest: bool) -> usize {
        let mut palettes = vec![[0u8; 4]; crate::model::PALETTE_ROW_LEN];
        palettes[1] = [255, 0, 0, 255];
        palettes[2] = [0, 0, 255, 255];
        let texture = Texture8 {
            width: 8,
            height: 8,
            indices: (0..64).map(|i| 1 + ((i % 8 + i / 8) % 2) as u8).collect(),
            palettes,
            stp: Vec::new(),
        };
        let frame = door_frame(object, true, crate::door::vm::DoorShading::FullBright);
        let camera = door_camera(&frame);
        let mut framebuffer = Framebuffer::new();
        framebuffer.with_display(|display| {
            display.clear();
            let objects = door_draws(&frame).map(|(order, mesh)| (mesh, &order.matrix));
            display.draw_objects_unlit(objects, &texture, &camera, nearest);
        });
        let colours: std::collections::BTreeSet<[u8; 4]> = framebuffer
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .filter(|pixel| pixel[..3] != [0, 0, 0])
            .collect();
        colours.len()
    }

    #[test]
    fn a_flat_doors_sprites_are_nearest_on_the_display() {
        use crate::door::vm::DoorShading;
        // Four texels magnified over the triangle: filtered, the red and blue
        // squares shade into each other; nearest, the only colours are the
        // two, their halved meeting and the edges' blends over black.
        let mut object = triangle_object([[0, 0, 600], [0, -100, 600], [100, 0, 600]]);
        object.prims[0].uv = [[0, 0], [0, 4], [4, 0]];
        let nearest = checkered_door_colours(&object, true);
        let filtered = checkered_door_colours(&object, false);
        assert!(nearest <= 12, "{nearest}");
        assert!(filtered > 3 * nearest, "{filtered} against {nearest}");
        // `draw_door_scene` takes the nearest path for a door all of whose
        // parts are flat, and a mixed door draws its flat parts nearest.
        let frame = door_frame(&object, true, DoorShading::FullBright);
        let door = DoorScene::new(&frame);
        let texture = solid_texture([200, 150, 100, 255]);
        assert!(door.meshes(&texture)[0].nearest);
        let door = DoorScene::new(&door_frame(&object, true, DoorShading::Lit));
        let [flat, lit] = &door.meshes(&texture)[..] else {
            panic!("a mesh for the flat parts and one for the lit part");
        };
        assert!(!flat.joint_visible(0) && lit.joint_visible(0) && !lit.nearest);
    }

    #[test]
    fn effect_quads_are_opaque_and_entry_zero_is_transparent() {
        let page = effect_image(&[[255, 0, 0, 255], [0, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 0]]);
        let background = solid_image(320, 240, [10, 20, 30, 255]);
        let quad = effect_quad(0, [10, 10], [4, 4], [255, 255, 255], 0);
        let mut framebuffer = Framebuffer::new();
        draw_effects(&mut framebuffer, &background, &page, &[quad]);

        assert_eq!(framebuffer_pixel(&framebuffer, 10, 10), [255, 0, 0, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 12, 10), [10, 20, 30, 255]);
    }

    #[test]
    fn effect_quads_half_blend_and_multiply_the_tint() {
        let page = effect_image(&[[255, 255, 255, 255]; 4]);
        let background = solid_image(320, 240, [100, 100, 100, 255]);
        let quad = effect_quad(0, [0, 0], [4, 4], [255, 255, 255], 0x80);
        let mut framebuffer = Framebuffer::new();
        draw_effects(&mut framebuffer, &background, &page, &[quad]);
        assert_eq!(framebuffer_pixel(&framebuffer, 0, 0), [177, 177, 177, 255]);

        let quad = effect_quad(0, [0, 0], [4, 4], [128, 255, 0], 0);
        let mut framebuffer = Framebuffer::new();
        draw_effects(&mut framebuffer, &background, &page, &[quad]);
        assert_eq!(framebuffer_pixel(&framebuffer, 0, 0), [128, 255, 0, 255]);
    }

    #[test]
    fn effect_quad_pivot_offsets_the_scaled_rectangle() {
        let page = effect_image(&[[9, 9, 9, 255]; 4]);
        let background = solid_image(320, 240, [0, 0, 0, 255]);
        // Pivot the 2x2 source at its bottom-right, scaled to 8x8: the quad
        // runs from (-8, -8) to (0, 0) of the pivot point.
        let mut quad = effect_quad(0, [0, 0], [8, 8], [255, 255, 255], 0);
        quad.uv = [0, 0, 2, 2];
        quad.pos = [100 - 8, 100 - 8];
        let mut framebuffer = Framebuffer::new();
        draw_effects(&mut framebuffer, &background, &page, &[quad]);
        assert_eq!(framebuffer_pixel(&framebuffer, 99, 99), [9, 9, 9, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 92, 92), [9, 9, 9, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 100, 100), [0, 0, 0, 255]);
    }

    #[test]
    fn effect_ties_paint_under_masks_and_over_entities() {
        // The original queues the effects (`update_2d_effects`) before the
        // room masks (`DrawRoomSpr`), so a mask with the same key paints over
        // the effect.
        let mask_page = solid_image(1, 1, [0, 0, 255, 255]);
        let effect_page = effect_image(&[[255, 0, 0, 255]; 4]);
        let mask = SceneItem::Mask(MaskQuad {
            z: None,
            key: 500,
            uv: (0, 0),
            pos: (10, 10),
            size: (1, 1),
        });
        let effect = SceneItem::Effect(effect_quad(0, [10, 10], [4, 4], [255, 255, 255], 0));
        let items = scene_order(Vec::new(), vec![effect, mask]);
        assert!(matches!(items[0], SceneItem::Effect(_)));
        assert!(matches!(items[1], SceneItem::Mask(_)));

        // The scene queues them in that order: a mask at pos_data 64 (key
        // 1024) over an effect at the same key.
        let cut = Cut {
            masks: vec![mask_sprite((10, 10), 64, 1)],
            mask_active: 1,
            ..Cut::default()
        };
        let layer = MaskLayer::new(room(), 0, &cut, &mask_page);
        let effect_pages = [Some(&effect_page)];
        let quads = [EffectQuad {
            key: 1024,
            ..effect_quad(0, [10, 10], [4, 4], [255, 255, 255], 0)
        }];
        let effects = EffectLayer {
            pages: &effect_pages,
            hd: &[],
            quads: &quads,
        };
        let lighting = Lighting {
            ambient: [0; 3],
            lights: [Light::default(); 3],
        };
        let mut framebuffer = Framebuffer::new();
        draw_gameplay_scene_with_effects(
            &mut framebuffer,
            None,
            [0, 0],
            [255; 3],
            &[],
            &[],
            &straight_camera(),
            &lighting,
            Some(&layer),
            Some(&effects),
            0,
            None,
        );
        assert_eq!(framebuffer_pixel(&framebuffer, 10, 10), [0, 0, 255, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 11, 11), [255, 0, 0, 255]);

        // The same effect against a real entity triangle whose mean view Z is
        // exactly its key: the triangle draws first and the effect over it.
        // One unit farther, the effect draws first and the triangle covers it.
        let texture = solid_texture([0, 0, 255, 255]);
        let mesh = mesh_at(1000, false);
        let joints = [identity()];
        let meshes = [EntityMesh {
            mesh: &mesh,
            texture: &texture,
            joints: &joints,
            tint: [255; 3],
            blend_weight: None,
            joint_blend: false,
            hidden_joints: 0,
            light_pos: None,
            per_joint_light: false,
            own_light: None,
            complex_object: None,
            view_z_shift: 0,
            light_rotation: None,
            fixed_light: None,
            joint_colours: NO_JOINT_COLOURS,
            hd_name: None,
            marni: None,
            nearest: false,
        }];
        let camera = straight_camera();
        let lighting = Lighting {
            ambient: [4095; 3],
            lights: [Light::default(); 3],
        };
        let pages = [Some(&effect_page)];
        let draw = |key: u32| {
            let quads = [EffectQuad {
                key,
                ..effect_quad(0, [160, 0], [200, 200], [255, 255, 255], 0)
            }];
            let layer = EffectLayer {
                pages: &pages,
                hd: &[],
                quads: &quads,
            };
            let mut framebuffer = Framebuffer::new();
            draw_gameplay_scene_with_effects(
                &mut framebuffer,
                None,
                [0, 0],
                [255; 3],
                &meshes,
                &[],
                &camera,
                &lighting,
                None,
                Some(&layer),
                0,
                None,
            );
            framebuffer_pixel(&framebuffer, 180, 100)
        };
        assert_eq!(draw(1000), [255, 0, 0, 255]);
        assert_eq!(draw(1001), [0, 0, 254, 255]);
    }

    #[test]
    fn mirror_point_visible_checks_the_sides_and_the_extent() {
        // Plane Z = 100, camera at z = 200. A point on the camera's side
        // (z > 100) reflects; one behind the plane does not.
        let camera = [0, 0, 200];
        // crossing x = x_point * (camera_plane - plane) / ((point-camera planes))
        // = 15000 * 100 / 300 = 5000.
        assert_eq!(
            mirror_point_visible(false, 100, 4000, 6300, camera, [15000, 0, 300]),
            Some(5000)
        );
        assert!(mirror_point_visible(false, 100, 4000, 6300, camera, [15000, 0, 50]).is_none());
        // Crossings outside the span are culled, and the bounds are exclusive.
        assert!(mirror_point_visible(false, 100, 4000, 6300, camera, [3000, 0, 300]).is_none());
        assert!(mirror_point_visible(false, 100, 4000, 6300, camera, [18900, 0, 300]).is_none());
        assert_eq!(
            mirror_point_visible(false, 100, 4000, 6300, camera, [12000, 0, 300]),
            Some(4000)
        );

        // Plane X = 12500 (axis 1): the plane coordinate is x, the cross
        // coordinate z. The camera at x = 13000; crossings scale by 500/2000.
        let camera = [13000, 0, 0];
        assert_eq!(
            mirror_point_visible(true, 12500, 4000, 6300, camera, [14000, 0, 24000]),
            Some(6000)
        );
        assert!(mirror_point_visible(true, 12500, 4000, 6300, camera, [12000, 0, 24000]).is_none());
        assert!(mirror_point_visible(true, 12500, 4000, 6300, camera, [14000, 0, 4000]).is_none());
    }

    #[test]
    fn keyconfigs_reflection_negates_m00_alone() {
        // `FUN_0044db30`'s second view, with `m[0][0]` negated in place.
        let camera = Camera::from_set_view([-100, 80, 0x2134], [-100, 80, 0x1D4C], 0xD0);
        let negated = camera.with_x_scale_negated();
        assert_eq!(negated.view[0][0], -camera.view[0][0]);
        assert_eq!(negated.view[0][1..], camera.view[0][1..]);
        assert_eq!(negated.view[1..], camera.view[1..]);
        assert_eq!(negated.trans, camera.trans);
        let (stored, kept) = (camera.stored.unwrap(), negated.stored.unwrap());
        assert_eq!(kept.0[0][0], -stored.0[0][0]);
        assert_eq!((&kept.0[1..], kept.1), (&stored.0[1..], stored.1));
        // It reflects the world about x = 0, not the eye's plane: the
        // translation stays, so a point and its x's negation swap.
        for point in [[-1530, 2020, 2700], [0, 80, 7500], [700, 0, 3000]] {
            let mirrored = [-point[0], point[1], point[2]];
            assert_eq!(negated.view_position(point), camera.view_position(mirrored));
        }
        // Its winding turns, so the cull takes the faces that seem to face
        // away.
        assert!(!view_reflects(&camera));
        assert!(view_reflects(&negated));
    }

    /// Off the axes, `m[0][0]` alone turns: a whole row's flip (or a model
    /// projection that rebuilt the matrix from the points) would show in
    /// the row's other entries, which aren't zero here.
    #[test]
    fn keyconfigs_reflection_negates_m00_alone_off_the_axes() {
        for camera in [
            Camera::from_points([300, -500, 900], [-200, 100, -400], 0xD0),
            Camera::from_set_view([300, -500, 900], [-200, 100, -400], 0xD0),
        ] {
            let negated = camera.with_x_scale_negated();
            let (view, trans) = ref_camera(&camera);
            let (turned, kept) = ref_camera(&negated);
            // A view's right row has no Y without a roll.
            assert_ne!(view[0][2], 0);
            assert_eq!(turned[0][0], -view[0][0]);
            assert_eq!(turned[0][1..], view[0][1..]);
            assert_eq!(turned[1..], view[1..]);
            assert_eq!(kept, trans);
            assert_eq!(negated.view[0][0], -camera.view[0][0]);
            assert_eq!(negated.view[0][1..], camera.view[0][1..]);
            assert!(view_reflects(&negated));
            // The model's projection and the points' agree on it.
            let point = [120, -40, 60];
            let joint = anim::Mat4x3 {
                r: identity().r,
                t: point,
            };
            let (_, moved) = ref_composed(&negated, &joint);
            let (_, plain) = ref_composed(&camera, &joint);
            let placed = crate::player2::Matrix {
                m: [[0x1000, 0, 0], [0, 0x1000, 0], [0, 0, 0x1000]],
                t: point,
            };
            // A camera with no matrix of its own rounds each product.
            let through = negated.set_view().comp(&placed).t;
            let slack = if camera.stored.is_some() { 0 } else { 2 };
            for axis in 0..3 {
                assert!(moved[axis].abs_diff(through[axis]) <= slack);
            }
            assert_ne!(moved[0], plain[0]);
            for axis in 1..3 {
                assert!(moved[axis].abs_diff(plain[axis]) <= slack);
            }
        }
    }

    /// A model of two triangles, one wound to face the eye and one away,
    /// either side of the view's axis, in a `pixel` texture.
    fn two_faced_model(pixel: [u8; 4]) -> std::sync::Arc<crate::model::Emd> {
        let facing = triangle_object([[200, 0, 1000], [200, -1000, 1000], [1200, 0, 1000]]);
        let away = triangle_object([[-200, 0, 1000], [-200, -1000, 1000], [-1200, 0, 1000]]);
        std::sync::Arc::new(crate::model::Emd {
            marni: None,
            skeleton: crate::model::Skeleton {
                relative: vec![[0; 3]; 2],
                children: vec![Vec::new(); 2],
            },
            keyframes: Vec::new(),
            clips: Vec::new(),
            damage_clips: Vec::new(),
            damage_keyframes: Vec::new(),
            banks: Vec::new(),
            mesh: Tmd {
                objects: vec![facing, away],
            },
            texture: solid_texture(pixel),
            morphs: Vec::new(),
            triangles: Vec::new(),
        })
    }

    /// The painted pixels' colours on each side of the screen's centre.
    fn painted_halves(framebuffer: &Framebuffer) -> [Vec<[u8; 4]>; 2] {
        let mut halves = [Vec::new(), Vec::new()];
        let painted = |x: usize, y: usize| framebuffer_pixel(framebuffer, x, y)[..3] != [0; 3];
        for y in 1..framebuffer.height as usize - 1 {
            for x in 1..framebuffer.width as usize - 1 {
                let pixel = framebuffer_pixel(framebuffer, x, y);
                // A face's inside: on RE2's display its edges are halved
                // with what's beside them.
                let inside = [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]
                    .iter()
                    .all(|&(x, y)| painted(x, y));
                if painted(x, y) && inside {
                    halves[usize::from(x >= framebuffer.width as usize / 2)].push(pixel);
                }
            }
        }
        halves
    }

    /// Through the negated view the faces' winding turns, so the cull keeps
    /// the face the plain view keeps, now on the other side, and drops the
    /// one wound away though it seems to face the eye; the pass's colour
    /// scales the texel.
    #[test]
    fn the_reflection_keeps_the_faces_its_turned_winding_shows_in_its_colour() {
        let model = two_faced_model([200, 100, 50, 255]);
        let joints = [identity(); 2];
        let camera = straight_camera();
        let mut plain = Framebuffer::new();
        plain.draw_character_coloured(&model, &joints, &camera, [0, 0], [0x80; 3], true);
        let [left, right] = painted_halves(&plain);
        // The face wound toward the eye is the one at +x, on the right.
        assert!(left.is_empty(), "the face wound away is dropped");
        assert!(!right.is_empty(), "the facing one is drawn");
        let plain_side = 1;
        let mut turned = Framebuffer::new();
        turned.draw_character_coloured(
            &model,
            &joints,
            &camera.with_x_scale_negated(),
            [0, 0],
            [0x52; 3],
            true,
        );
        let halves = painted_halves(&turned);
        // The same face, mirrored to the left; the one wound away, which
        // now seems to face the eye on the right, is dropped.
        assert!(
            halves[plain_side].is_empty(),
            "the face wound away is dropped"
        );
        let drawn = &halves[1 - plain_side];
        assert!(!drawn.is_empty(), "the facing one is drawn, mirrored");
        // 0x52 of 0x80 of each channel.
        assert!(
            drawn.iter().all(|pixel| *pixel == [128, 64, 32, 255]),
            "{:?}",
            drawn[0]
        );
    }

    /// Two faces toward the eye with opposite normals, either side of the
    /// view's axis, in a `pixel` texture: the right one's normal faces -z,
    /// toward the eye, the left one's away.
    fn opposed_normals_model(pixel: [u8; 4]) -> std::sync::Arc<crate::model::Emd> {
        let model = two_faced_model(pixel);
        let mut model = (*model).clone();
        let right = &mut model.mesh.objects[0];
        right.normals = vec![[0, 0, -4096]];
        let left = &mut model.mesh.objects[1];
        left.vertices = vec![[-1200, 0, 1000], [-1200, -1000, 1000], [-200, 0, 1000]];
        left.normals = vec![[0, 0, 4096]];
        std::sync::Arc::new(model)
    }

    /// A lit draw is RE 2's corner light at the light matrix's scale, a
    /// unit of a light's channel a unit of the colour, as a byte times its
    /// modulate / 255: a directional light along +z lights the face whose
    /// normal meets it and not the other.
    #[test]
    fn a_lit_character_is_its_light_times_the_modulate() {
        let model = opposed_normals_model([200, 100, 50, 255]);
        let joints = [identity(); 2];
        let mut light = EntityLight {
            ambient: [50.0; 3],
            ..dark_entity_light()
        };
        light.sources[0] = EntityLightSource {
            dir: [0, 0, 4096],
            color: [100; 3],
        };
        let mut framebuffer = Framebuffer::new();
        framebuffer.draw_character_shaded(
            &model,
            &joints,
            &straight_camera(),
            [0, 0],
            &CharacterShade::Lit {
                light,
                modulate: 254,
            },
            true,
            Slots::All,
        );
        let [left, right] = painted_halves(&framebuffer);
        assert!(!left.is_empty() && !right.is_empty());
        let pixel = |lit: u32| {
            let colour = lit * 254 / 255;
            [200.0f32, 100.0, 50.0].map(|texel| (texel * colour as f32 / 255.0).round() as u8)
        };
        // 50 + 100 = 150, then 149; and 50 alone, then 49.
        for (drawn, lit) in [(&right, 150), (&left, 50)] {
            for got in drawn.iter() {
                for (got, want) in got[..3].iter().zip(pixel(lit)) {
                    assert!(got.abs_diff(want) <= 1, "{got} against {want} at {lit}");
                }
            }
        }
    }

    /// The slots keep the parts whose origin's view Z is in them, whatever
    /// their triangles' depth.
    #[test]
    fn slots_keep_the_parts_whose_origin_is_in_them() {
        let model = opposed_normals_model([200, 100, 50, 255]);
        let mut far = identity();
        far.t = [0, 0, 1600];
        let joints = [identity(), far];
        let draw = |slots| {
            let mut framebuffer = Framebuffer::new();
            framebuffer.draw_character_shaded(
                &model,
                &joints,
                &straight_camera(),
                [0, 0],
                &CharacterShade::Flat([0x80; 3]),
                true,
                slots,
            );
            painted_halves(&framebuffer).map(|half| half.len())
        };
        // Part 0's origin at Z 0, slot 0, on the right; part 1's at 1600,
        // slot 100, on the left, though its face is at 2600.
        let [left, right] = draw(Slots::Parts(0..=99));
        assert!(left == 0 && right > 0);
        let [left, right] = draw(Slots::Parts(100..=100));
        assert!(left > 0 && right == 0);
        assert_eq!(draw(Slots::Parts(101..=u32::MAX)), [0, 0]);
        assert_eq!(draw(Slots::All), draw(Slots::Parts(0..=u32::MAX)));
    }

    /// The patch, a sprite at view Z 5000, is depth tested against what the
    /// held depth has: a face drawn before it nearer than 5000 stays over
    /// it, one further is covered, and one drawn after it further stays
    /// under it.
    #[test]
    fn a_rect_put_back_at_a_depth_is_depth_tested() {
        let model = opposed_normals_model([200, 100, 50, 255]);
        let picture = [10u8, 20, 30, 255];
        let at = |z: i32| {
            let mut joint = identity();
            joint.t = [0, 0, z - 1000];
            [joint, joint]
        };
        let painted = |framebuffer: &Framebuffer| {
            framebuffer
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|pixel| **pixel != picture)
                .count()
        };
        let frame = || {
            let mut framebuffer = Framebuffer::new();
            for pixel in framebuffer.rgba.as_chunks_mut::<4>().0 {
                *pixel = picture;
            }
            framebuffer
        };
        let draw = |framebuffer: &mut Framebuffer, z| {
            framebuffer.draw_character_shaded(
                &model,
                &at(z),
                &straight_camera(),
                [0, 0],
                &CharacterShade::Flat([0x80; 3]),
                true,
                Slots::All,
            );
        };
        for (z, kept) in [(4999, true), (5001, false)] {
            let mut framebuffer = frame();
            let saved = framebuffer.save_rect([0, 0, 320, 240]).unwrap();
            framebuffer.hold_depth();
            draw(&mut framebuffer, z);
            assert!(painted(&framebuffer) > 0);
            framebuffer.restore_rect_at(
                &saved,
                5000.0,
                Some(re2_near_clip(straight_camera().fov) as f32),
            );
            assert_eq!(painted(&framebuffer) > 0, kept, "a face at {z}");
            // Drawn after the patch, further than it: under it.
            draw(&mut framebuffer, 5200);
            if !kept {
                assert_eq!(painted(&framebuffer), 0, "behind the patch");
            }
            framebuffer.release_depth();
        }
        // Without the held depth the rect simply goes back.
        let mut framebuffer = frame();
        let saved = framebuffer.save_rect([0, 0, 320, 240]).unwrap();
        draw(&mut framebuffer, 4999);
        framebuffer.restore_rect_at(
            &saved,
            5000.0,
            Some(re2_near_clip(straight_camera().fov) as f32),
        );
        assert_eq!(painted(&framebuffer), 0);
    }

    /// `DrawMonitorEffect(74)`: rows 74 to 80 move left by 2, 3, 4, 4, 4, 3
    /// and 2 pixels, twice that on the 640x480 display, and their right ends
    /// keep what they had.
    #[test]
    fn a_torn_line_moves_seven_rows() {
        assert_eq!(torn_rows(0).count(), 0);
        assert_eq!(torn_rows(237).count(), 3, "the screen's last rows");
        for scale in [1, 2] {
            let mut frame = Framebuffer::with_size(320 * scale, 240 * scale);
            frame.scale = scale;
            for (index, pixel) in frame.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                *pixel = (index as u32).to_le_bytes();
            }
            frame.tear(74);
            let (scale, width) = (scale as usize, 320 * scale as usize);
            let shifts = [0, 2, 3, 4, 4, 4, 3, 2, 0].map(|shift| shift * scale);
            for (y, shift) in
                (73 * scale..82 * scale).zip(shifts.iter().flat_map(|s| vec![s; scale]))
            {
                for x in 0..width {
                    let at = y * width + x;
                    let from = if x < width - shift { at + shift } else { at };
                    let bytes = frame.rgba.as_chunks::<4>().0[at];
                    assert_eq!(u32::from_le_bytes(bytes) as usize, from, "{x}, {y}");
                }
            }
        }
    }

    /// `WinMain`'s two draws of a torn frame: the bodies tear with the
    /// background, the room's objects go over them where they are.
    #[test]
    fn a_torn_line_moves_the_bodies_and_not_the_objects() {
        let background = solid_image(320, 240, [0, 90, 0, 255]);
        let texture = solid_texture([0, 0, 255, 255]);
        let mesh = mesh_at(1000, false);
        let joints = [identity()];
        let meshes = [EntityMesh {
            mesh: &mesh,
            texture: &texture,
            joints: &joints,
            tint: [255; 3],
            blend_weight: None,
            joint_blend: false,
            hidden_joints: 0,
            light_pos: None,
            per_joint_light: false,
            own_light: None,
            complex_object: None,
            view_z_shift: 0,
            light_rotation: None,
            fixed_light: None,
            joint_colours: NO_JOINT_COLOURS,
            hd_name: None,
            marni: None,
            nearest: false,
        }];
        let camera = straight_camera();
        let mut lights = [Light::default(); 3];
        lights[0].re2_gain = Some(1);
        let lighting = Lighting {
            ambient: [4095; 3],
            lights,
        };
        let draw = |torn_line: u8, mirror_from: usize| {
            let scene = GameplayScene {
                background: Some(&background),
                origin: [0, 0],
                torn_line,
                colour: [255; 3],
                meshes: &meshes,
                shadows: &[],
                ribbon: (&[], 0),
                camera: &camera,
                lighting: &lighting,
                mask_layer: None,
                effect_layer: None,
                mirror_from,
                mirror: None,
                debug: &[],
            };
            let mut framebuffer = Framebuffer::new();
            scene.draw(&mut framebuffer);
            framebuffer.rgba
        };
        let whole = draw(0, 0);
        let rows = |torn: &[u8]| -> Vec<usize> {
            let pairs = torn.chunks(320 * 4).zip(whole.chunks(320 * 4)).enumerate();
            pairs
                .filter(|(_, (a, b))| a != b)
                .map(|(row, _)| row)
                .collect()
        };
        assert_eq!(
            rows(&draw(100, 0)),
            (100..107).collect::<Vec<_>>(),
            "a body"
        );
        assert_eq!(rows(&draw(100, 1)), [0; 0], "an object");
    }

    /// The part of the picture drawn again is the same placement and
    /// sampling as the whole, on a band of the canvas as on the 4:3 frame.
    #[test]
    fn a_background_drawn_within_a_rect_is_the_wholes_pixels() {
        let mut image = Image {
            width: 320,
            height: 240,
            rgba: Vec::new(),
        };
        for y in 0..240u32 {
            for x in 0..320u32 {
                image.rgba.extend([x as u8, y as u8, 7, 255]);
            }
        }
        for height in [240, 180] {
            let mut whole = Framebuffer::with_size(320, height);
            whole.draw_background(&image, [0, 0], [255; 3]);
            let mut part = Framebuffer::with_size(320, height);
            let rect = [0, 0x38 - (240 - height as i32) / 2, 0x37, 0xA0];
            part.draw_background_within(&image, [0, 0], [255; 3], rect);
            for y in 0..height as i32 {
                for x in 0..320 {
                    let at = ((y * 320 + x) * 4) as usize;
                    let inside = x < rect[2] && y >= rect[1] && y < rect[1] + rect[3];
                    let want = if inside {
                        &whole.rgba[at..at + 4]
                    } else {
                        &[0, 0, 0, 0][..]
                    };
                    assert_eq!(&part.rgba[at..at + 4], want, "{x}, {y} of {height}");
                }
            }
            // On the band the strip's first row is the picture's row 0x38.
            let at = (rect[1] * 320 * 4) as usize;
            assert_eq!(part.rgba[at + 1], 0x38);
        }
    }

    /// Under the GPU renderer the shadows go to the 2D pass as a sprite of
    /// their own colour and coverage, the frame's pixels untouched and the
    /// software 3D path never reached; drawn on the software path the same
    /// shadow comes out as that sprite over the frame.
    #[test]
    fn shadows_queue_for_the_gpu_and_move_with_the_offset() {
        let texture = solid_image(4, 4, [10, 20, 30, 128]);
        let camera = Camera::from_set_view([0, -2000, -2000], [0, 0, 0], 0xD0);
        let shadow = Shadow {
            texture: &texture,
            pos: [0, 0, 0],
            angle: 0,
            half_x: 300,
            half_z: 300,
            shift: [0, 0],
            lift: 0,
            tint: [0; 3],
        };
        let mut software = Framebuffer::new();
        software.blit(&solid_image(320, 240, [200, 200, 200, 255]));
        let mut moved = software.clone();
        software.draw_shadows(&[shadow], &camera, [0, 0], None);
        moved.draw_shadows(&[shadow], &camera, [7, -5], None);
        let darkened = |framebuffer: &Framebuffer| -> Vec<(usize, usize)> {
            let mut at = Vec::new();
            for y in 0..240 {
                for x in 0..320 {
                    if framebuffer_pixel(framebuffer, x, y) != [200, 200, 200, 255] {
                        at.push((x, y));
                    }
                }
            }
            at
        };
        let under = darkened(&software);
        assert!(!under.is_empty(), "the shadow is drawn");
        let shifted: Vec<_> = under
            .iter()
            .filter(|&&(x, y)| x + 7 < 320 && y >= 5)
            .map(|&(x, y)| (x + 7, y - 5))
            .collect();
        assert_eq!(darkened(&moved), shifted);

        let mut recorded = Framebuffer::new();
        recorded.record();
        recorded.draw_shadows(&[shadow], &camera, [0, 0], None);
        let list = recorded.list().expect("recording");
        assert_eq!(list.error, None);
        assert_eq!(list.items.len(), 1);
        assert!(matches!(list.items[0].kind, crate::draw2d::Kind::Sprite));
        assert!(recorded.rgba.iter().all(|&channel| channel == 0));
    }

    #[test]
    fn a_mirrored_camera_reflects_the_eye_and_negates_the_x_scale() {
        let cut = Cut {
            pos: [0, 0, 1000],
            look_at: [0, 0, 0],
            fov: 200,
            ..Cut::default()
        };
        let camera = Camera::from_cut(&cut);
        let mirrored = camera.mirrored(2, 0);
        // The eye and the look-at are folded about the plane.
        assert_eq!(mirrored.from, [0, 0, -1000]);
        assert_eq!(mirrored.look_at, [0, 0, 0]);
        // The rebuilt reflection already flips the right and forward axes; the
        // X-scale negation restores the right row and flips forward back, so
        // the reflection projects with the live camera's orientation.
        assert_eq!(mirrored.view[0], camera.view[0]);
        assert_eq!(mirrored.view[1], camera.view[1]);
        assert_eq!(mirrored.view[2], camera.view[2].map(|entry| -entry));

        // Axis X folds the X pair.
        let mirrored = camera.mirrored(0, 500);
        assert_eq!(mirrored.from, [1000, 0, 1000]);
        assert_eq!(mirrored.look_at, [1000, 0, 0]);
    }

    /// Whatever the plane is across, the reflected camera sees a place where
    /// the live one would see its reflection, and as far off.
    #[test]
    fn a_reflected_camera_sees_a_place_where_its_reflection_is() {
        let camera = Camera::from_re2_view([900, -3000, -4000], [200, -400, 300], 300);
        for across in 0..3 {
            let mirrored = camera.mirrored(across, 700);
            for place in [[0, 0, 0], [500, -800, 400], [-300, -1700, 900]] {
                let mut reflection = place;
                reflection[across] = 1400 - place[across];
                let part = |t| anim::Mat4x3 { t, ..identity() };
                let seen = ref_composed(&mirrored, &part(place)).1;
                let expected = ref_composed(&camera, &part(reflection)).1;
                for (seen, expected) in seen.into_iter().zip(expected) {
                    assert!((seen - expected).abs() <= 3, "{across}: {place:?}");
                }
                let [x, y] = mirrored.project(place).unwrap();
                let [ex, ey] = camera.project(reflection).unwrap();
                assert!((x - ex).abs() <= 1 && (y - ey).abs() <= 1, "{across}");
            }
        }
    }

    #[test]
    fn hidden_joints_never_draw_and_never_mirror() {
        let texture = solid_texture([10, 20, 30, 255]);
        let mesh = mesh_at(1000, false);
        let joints = [identity()];
        let camera = straight_camera();
        let lighting = Lighting {
            ambient: [4095; 3],
            lights: [Light::default(); 3],
        };

        // The triangle's only joint is hidden: the scene list is empty.
        let hidden = [EntityMesh {
            mesh: &mesh,
            texture: &texture,
            joints: &joints,
            tint: [255; 3],
            blend_weight: None,
            joint_blend: false,
            hidden_joints: 0b1,
            light_pos: None,
            per_joint_light: false,
            own_light: None,
            complex_object: None,
            view_z_shift: 0,
            light_rotation: None,
            fixed_light: None,
            joint_colours: NO_JOINT_COLOURS,
            hd_name: None,
            marni: None,
            nearest: false,
        }];
        let mut framebuffer = Framebuffer::new();
        draw_gameplay_scene(
            &mut framebuffer,
            None,
            &hidden,
            &[],
            &camera,
            &lighting,
            None,
        );
        assert!(
            framebuffer
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel[..3] == [0, 0, 0]),
            "a hidden joint drew"
        );

        // The same mesh with the gate clear paints.
        let visible = [EntityMesh {
            mesh: &mesh,
            texture: &texture,
            joints: &joints,
            tint: [255; 3],
            blend_weight: None,
            joint_blend: false,
            hidden_joints: 0,
            light_pos: None,
            per_joint_light: false,
            own_light: None,
            complex_object: None,
            view_z_shift: 0,
            light_rotation: None,
            fixed_light: None,
            joint_colours: NO_JOINT_COLOURS,
            hd_name: None,
            marni: None,
            nearest: false,
        }];
        let mut framebuffer = Framebuffer::new();
        draw_gameplay_scene(
            &mut framebuffer,
            None,
            &visible,
            &[],
            &camera,
            &lighting,
            None,
        );
        assert_ne!(framebuffer_pixel(&framebuffer, 200, 100), [0, 0, 0, 255]);
    }

    #[test]
    fn the_mirror_pass_culls_a_joint_behind_the_camera_and_outside_the_extent() {
        let camera = [0, 0, 200];
        let pass = MirrorSpan {
            axis_x: false,
            plane: 100,
            extent_min: 0,
            extent_max: 7000,
            camera_pos: camera,
        };
        // Same side of the plane and inside the extent.
        assert!(pass.joint_visible([5000, 0, 150]));
        // Behind the plane: no reflection.
        assert!(!pass.joint_visible([5000, 0, 50]));
        // Outside the mirror's span (the crossing lands past extent_max).
        assert!(!pass.joint_visible([12000, 0, 150]));
    }

    #[test]
    fn the_mirror_pass_never_reflects_meshes_before_the_partition() {
        let texture = solid_texture([255, 0, 0, 255]);
        let mesh = mesh_at(1000, false);
        let joints = [identity()];
        let camera = straight_camera();
        let lighting = Lighting {
            ambient: [4095; 3],
            lights: [Light::default(); 3],
        };
        let pass = MirrorPass {
            camera: straight_camera().mirrored(2, 0),
            shows: MirrorShows::Joints(MirrorSpan {
                axis_x: false,
                plane: 0,
                extent_min: 0,
                extent_max: 7000,
                camera_pos: [0, 0, 200],
            }),
        };
        let meshes = [EntityMesh {
            mesh: &mesh,
            texture: &texture,
            joints: &joints,
            tint: [255; 3],
            blend_weight: None,
            joint_blend: false,
            hidden_joints: 0,
            light_pos: None,
            per_joint_light: false,
            own_light: None,
            complex_object: None,
            view_z_shift: 0,
            light_rotation: None,
            fixed_light: None,
            joint_colours: NO_JOINT_COLOURS,
            hd_name: None,
            marni: None,
            nearest: false,
        }];

        let render = |mirror_from: usize, mirror: Option<&MirrorPass<'_>>| {
            let mut framebuffer = Framebuffer::new();
            draw_gameplay_scene_with_effects(
                &mut framebuffer,
                None,
                [0, 0],
                [255; 3],
                &meshes,
                &[],
                &camera,
                &lighting,
                None,
                None,
                mirror_from,
                mirror,
            );
            framebuffer.rgba
        };
        let primary = render(0, None);
        // The mesh sits before the partition, so the only candidate is skipped
        // and the frame matches the mirror-less one exactly; the real-asset
        // ROOM112 test proves the same pass does draw an eligible entity.
        assert_eq!(primary, render(1, Some(&pass)));
    }

    #[test]
    fn the_mesh_tint_multiplies_the_shaded_triangle() {
        // The standard white-shaded triangle with a half tint paints grey.
        let texture = solid_texture([255, 255, 255, 255]);
        let mesh = mesh_at(1000, false);
        let joints = [identity()];
        let camera = straight_camera();
        let lighting = Lighting {
            ambient: [4095; 3],
            lights: [Light::default(); 3],
        };
        let tinted = [EntityMesh {
            mesh: &mesh,
            texture: &texture,
            joints: &joints,
            tint: [128, 128, 128],
            blend_weight: None,
            joint_blend: false,
            hidden_joints: 0,
            light_pos: None,
            per_joint_light: false,
            own_light: None,
            complex_object: None,
            view_z_shift: 0,
            light_rotation: None,
            fixed_light: None,
            joint_colours: NO_JOINT_COLOURS,
            hd_name: None,
            marni: None,
            nearest: false,
        }];
        let mut framebuffer = Framebuffer::new();
        draw_gameplay_scene(
            &mut framebuffer,
            None,
            &tinted,
            &[],
            &camera,
            &lighting,
            None,
        );
        // (200, 40) lies inside mesh_at's screen triangle.
        let pixel = framebuffer_pixel(&framebuffer, 200, 40);
        assert!(pixel[0] > 100 && pixel[0] < 160, "{pixel:?}");
    }

    #[test]
    fn a_joint_colour_draws_the_joint_unlit_in_that_colour() {
        // Zero light would paint black; the 0x30 red joint colour (0.375)
        // replaces the lighting outright.
        let texture = solid_texture([255, 255, 255, 255]);
        let mesh = mesh_at(1000, false);
        let joints = [identity()];
        let lighting = Lighting {
            ambient: [0; 3],
            lights: [Light::default(); 3],
        };
        let mut joint_colours = NO_JOINT_COLOURS;
        joint_colours[0] = [0x30, 0, 0];
        let tinted = [EntityMesh {
            mesh: &mesh,
            texture: &texture,
            joints: &joints,
            tint: [255; 3],
            blend_weight: None,
            joint_blend: false,
            hidden_joints: 0,
            light_pos: None,
            per_joint_light: false,
            own_light: None,
            complex_object: None,
            view_z_shift: 0,
            light_rotation: None,
            fixed_light: None,
            joint_colours,
            hd_name: None,
            marni: None,
            nearest: false,
        }];
        let mut framebuffer = Framebuffer::new();
        draw_gameplay_scene(
            &mut framebuffer,
            None,
            &tinted,
            &[],
            &straight_camera(),
            &lighting,
            None,
        );
        let pixel = framebuffer_pixel(&framebuffer, 200, 40);
        assert!((94..=97).contains(&pixel[0]), "{pixel:?}");
        assert_eq!(&pixel[1..3], &[0, 0], "{pixel:?}");
    }

    #[test]
    fn the_abe_clut_bit_blends_and_forces_the_packet_unlit() {
        // A packet whose CLUT word carries bit 15 is semi-transparent and is
        // drawn full-bright: a zero ambient cannot darken it.
        let mut abe = mesh_at(1000, false);
        abe.objects[0].prims[0].clut = 0x8000;
        let plain = mesh_at(1000, false);
        let lighting = Lighting {
            ambient: [0; 3],
            lights: [Light::default(); 3],
        };
        let mut triangles = Vec::new();
        collect_triangles(
            &abe.objects[0],
            &identity(),
            &straight_camera(),
            Some(&lighting),
            Some(dark_entity_light()),
            true,
            0,
            [255; 3],
            None,
            None,
            false,
            &mut triangles,
        );
        assert_eq!(triangles.len(), 1);
        assert!(triangles[0].blend, "the ABE bit must set the blend flag");
        assert_eq!(
            triangles[0].raster[0].shade, [1.0; 3],
            "a blended packet is full-bright"
        );

        // The same mesh without the bit is shaded black by the zero ambient.
        let mut triangles = Vec::new();
        collect_triangles(
            &plain.objects[0],
            &identity(),
            &straight_camera(),
            Some(&lighting),
            Some(dark_entity_light()),
            true,
            0,
            [255; 3],
            None,
            None,
            false,
            &mut triangles,
        );
        assert!(!triangles[0].blend);
        assert_eq!(triangles[0].raster[0].shade, [0.0; 3]);
    }

    /// Marni leaves the lights out by a packet's bit 31 alone: an RE2
    /// object that blends is lit like any other, and one with attribute
    /// 0x10 has its full-bright light.
    #[test]
    fn an_re2_packet_is_lit_whatever_its_blend() {
        let mut lights = [Light::default(); 3];
        lights[0].re2_gain = Some(1);
        let lighting = Lighting {
            ambient: [0; 3],
            lights,
        };
        assert!(lighting.is_re2());
        // A door has its camera's near clip and a scene with no lights.
        let unlit = Lighting {
            ambient: [0; 3],
            lights: [Light::default(); 3],
        };
        let door = Camera {
            near_clip: true,
            ..straight_camera()
        };
        let mixes = [
            PacketMix::Weighted,
            PacketMix::Add,
            PacketMix::AddQuarter,
            PacketMix::SourceColour,
        ];
        for (camera, lighting, mix) in mixes
            .into_iter()
            .flat_map(|mix| [(straight_camera(), &lighting, mix), (door, &unlit, mix)])
        {
            let mut mesh = mesh_at(1000, false);
            mesh.objects[0].prims[0].blend = true;
            mesh.objects[0].prims[0].mix = mix;
            for (light, shade) in [(dark_entity_light(), 0.0), (FULL_BRIGHT_LIGHT, 1.0)] {
                let mut triangles = Vec::new();
                collect_triangles(
                    &mesh.objects[0],
                    &identity(),
                    &camera,
                    Some(lighting),
                    Some(light),
                    true,
                    0,
                    [255; 3],
                    None,
                    None,
                    false,
                    &mut triangles,
                );
                assert!(triangles[0].blend, "{mix:?}");
                assert_eq!(triangles[0].raster[0].shade, [shade; 3], "{mix:?}");
            }
        }
    }

    #[test]
    fn the_abe_path_blends_half_over_the_destination() {
        let mut mesh = mesh_at(1000, false);
        mesh.objects[0].prims[0].clut = 0x8000;
        let mut texture = solid_texture([255, 255, 255, 255]);
        texture.stp = vec![false, true];
        let joints = [identity()];
        let lighting = Lighting {
            ambient: [0; 3],
            lights: [Light::default(); 3],
        };
        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&solid_image(320, 240, [100, 100, 100, 255]));
        framebuffer.draw_model(&mesh, &texture, &joints, &straight_camera(), &lighting);
        // llvmpipe's unorm8 blend at alpha 128: 128 + 50 = 178.
        assert_eq!(
            framebuffer_pixel(&framebuffer, 200, 100),
            [178, 178, 178, 255]
        );
        // Untouched grey outside it.
        assert_eq!(
            framebuffer_pixel(&framebuffer, 10, 220),
            [100, 100, 100, 255]
        );
    }

    #[test]
    fn per_texel_stp_selects_which_texels_blend() {
        // A three-texel page: entry 1 is opaque, entry 2 carries the STP bit.
        // Opaque texels outnumber STP ones, so the page gets a knock-out twin.
        let mut texture = Texture8 {
            width: 3,
            height: 1,
            indices: vec![1, 1, 2],
            palettes: vec![[0u8; 4]; 2 * crate::model::PALETTE_ROW_LEN],
            stp: vec![false; 2 * crate::model::PALETTE_ROW_LEN],
        };
        texture.palettes[1] = [255, 255, 255, 255];
        texture.palettes[2] = [255, 255, 255, 255];
        texture.stp[2] = true;
        let raster_vertex = |position: [f32; 2], u: f32, v: f32| RasterVertex {
            position,
            w: 1000.0,
            u,
            v,
            shade: [1.0; 3],
        };
        let triangle = Triangle {
            raster: [
                raster_vertex([10.0, 10.0], 0.0, 0.0),
                raster_vertex([20.0, 10.0], 3.0, 0.0),
                raster_vertex([10.0, 20.0], 0.0, 0.0),
            ],
            depth: 1000.0,
            key: 1000,
            texture: 0,
            palette_row: 0,
            flat: None,
            blend: true,
            blend_weight: None,
            mix: PacketMix::Weighted,
            uv_nudge: [0; 3],
            view_depth: false,
            filtered: false,
            page_x: 0,
            marni: None,
            queue_key: 0.0,
            marni_half: 0.0,
        };
        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&solid_image(320, 240, [100, 100, 100, 255]));
        rasterize_alone(&mut framebuffer, &texture, &triangle);
        // The twin paints the opaque texel back; the STP texel stays blended.
        assert_eq!(
            framebuffer_pixel(&framebuffer, 11, 11),
            [255, 255, 255, 255]
        );
        assert_eq!(
            framebuffer_pixel(&framebuffer, 17, 11),
            [178, 178, 178, 255]
        );

        // With no STP texels there is no twin, so every texel blends.
        texture.stp = vec![false; 2 * crate::model::PALETTE_ROW_LEN];
        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&solid_image(320, 240, [100, 100, 100, 255]));
        rasterize_alone(&mut framebuffer, &texture, &triangle);
        assert_eq!(
            framebuffer_pixel(&framebuffer, 11, 11),
            [178, 178, 178, 255]
        );

        // RE 2 goes by the object, not the texels: only one with the
        // knock-out has its opaque texel painted back, a row with more STP
        // texels than others (which RE 1 gives no twin) included.
        texture.stp[2] = true;
        let mostly = Texture8 {
            height: 2,
            indices: vec![1, 1, 2, 2, 2, 2],
            ..texture.clone()
        };
        assert!(texture.has_knockout_twin(0) && !mostly.has_knockout_twin(0));
        for (mix, first) in [(PacketMix::Weighted, 178), (PacketMix::KnockOut, 255)] {
            let object = Triangle {
                view_depth: true,
                mix,
                ..triangle
            };
            let mut framebuffer = Framebuffer::new();
            framebuffer.blit(&solid_image(320, 240, [100, 100, 100, 255]));
            rasterize_alone(&mut framebuffer, &mostly, &object);
            let pixel = |x| framebuffer_pixel(&framebuffer, x, 11);
            assert_eq!(pixel(11), [first, first, first, 255], "{mix:?}");
            assert_eq!(pixel(17), [178, 178, 178, 255], "{mix:?}");
        }
        texture.stp[2] = false;

        // Nor when STP texels are the majority.
        texture.stp[1] = true;
        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&solid_image(320, 240, [100, 100, 100, 255]));
        rasterize_alone(&mut framebuffer, &texture, &triangle);
        assert_eq!(
            framebuffer_pixel(&framebuffer, 17, 11),
            [178, 178, 178, 255]
        );
    }

    #[test]
    fn a_door_object_samples_its_single_page_and_clut_row() {
        let prim = |clut: u16, tsb: u16| TmdPrim {
            vertices: [0, 1, 2],
            normals: [0, 0, 0],
            uv: [[0, 0]; 3],
            clut,
            tsb,
            textured: true,
            blend: false,
            mix: PacketMix::Weighted,
            raw_y: false,
            flat_color: None,
            quad: None,
            uv_nudge: [0; 3],
        };
        let mesh = TmdObject {
            vertices: vec![[0; 3]; 3],
            normals: vec![[0, 0, 4096]],
            prims: vec![prim(0x7FC0, 0x95), prim(ABE_BIT | 0x7FC0 | 0x3F, 0x75)],
            size: DrawSize::Whole,
            screen: None,
        };
        let object = door_object(&mesh, false);
        let rows: Vec<_> = object
            .prims
            .iter()
            .map(|prim| (prim.clut, prim.tsb))
            .collect();
        assert_eq!(rows, [(480 << 6, 0x80), (ABE_BIT | 480 << 6 | 0x3F, 0x60)]);
        assert_eq!(object.prims[0].uv, mesh.prims[0].uv);
    }

    /// The lift's page 5 puts RE 2's texels one column on, as its loader's
    /// 128 more wrap over 127; a door on page 0 has its own, and so has RE 1's.
    #[test]
    fn an_re2_door_on_an_odd_page_samples_the_next_column() {
        let prim = |tsb: u16| TmdPrim {
            uv: [[83, 157], [14, 157], [83, 233]],
            tsb,
            textured: true,
            ..triangle_object([[0; 3]; 3]).prims[0].clone()
        };
        let mesh = TmdObject {
            prims: vec![prim(0x95), prim(0x80)],
            ..TmdObject::default()
        };
        let uvs = |re2: bool| {
            let frame = door_frame(&mesh, re2, crate::door::vm::DoorShading::Lit);
            let scene = DoorScene::new(&frame);
            let prims = &scene.mesh.objects[0].prims;
            [prims[0].uv, prims[1].uv]
        };
        let own = mesh.prims[0].uv;
        assert_eq!(uvs(true), [[[84, 157], [15, 157], [84, 233]], own]);
        assert_eq!(uvs(false), [own, own]);
        // A column's colour is its number.
        let texture = Texture8 {
            width: 128,
            height: 256,
            indices: (0..256).flat_map(|_| 0..128).collect(),
            palettes: (0..=255).map(|index| [index, 1, 1, 0xFF]).collect(),
            stp: Vec::new(),
        };
        let surface = MarniSurface {
            base: 0,
            width: 128,
            origin: 0,
        };
        let at = |u: f32| {
            let corner = RasterVertex {
                position: [0.0; 2],
                w: 1.0,
                u,
                v: 157.0,
                shade: [1.0; 3],
            };
            let [u, v] = surface.uv(&corner, &texture);
            sample_marni(&texture, surface, ROW0, u, v).0[0]
        };
        for u in [14.0, 83.0, 117.0] {
            assert_eq!(at(u + 1.0), at(u + 128.0));
            assert_eq!(at(u + 1.0), at(u) + 1);
        }
    }

    #[test]
    fn record_blend_weight_remaps_the_abr_table() {
        let with_prim = |blend: bool, tsb: u16| Tmd {
            objects: vec![TmdObject {
                vertices: vec![[0; 3]; 3],
                normals: vec![[0, 0, 4096]],
                prims: vec![TmdPrim {
                    vertices: [0, 1, 2],
                    normals: [0, 0, 0],
                    uv: [[0, 0]; 3],
                    clut: 0,
                    tsb,
                    textured: true,
                    blend,
                    mix: PacketMix::Weighted,
                    raw_y: false,
                    flat_color: None,
                    quad: None,
                    uv_nudge: [0; 3],
                }],
                size: DrawSize::Whole,
                screen: None,
            }],
        };
        // No semi-transparent primitive means no record weight.
        assert_eq!(record_blend_weight(&with_prim(false, 0), None), None);
        // The ABR field is texpage bits 5-6. Its raw table value only carries
        // the zero/non-zero distinction: ABR 1 is opaque, 0, 2 and 3 all
        // collapse to the half blend.
        assert_eq!(
            record_blend_weight(&with_prim(true, 0 << 5), None),
            Some(0x80)
        );
        assert_eq!(
            record_blend_weight(&with_prim(true, 1 << 5), None),
            Some(0x00)
        );
        assert_eq!(
            record_blend_weight(&with_prim(true, 2 << 5), None),
            Some(0x80)
        );
        assert_eq!(
            record_blend_weight(&with_prim(true, 3 << 5), None),
            Some(0x80)
        );
        // The armed `cmd_omodel_set` override wins over the ABR and becomes
        // the 0.2 background weight.
        assert_eq!(
            record_blend_weight(&with_prim(true, 0 << 5), Some(0x30)),
            Some(0x33)
        );
        assert_eq!(
            record_blend_weight(&with_prim(true, 3 << 5), Some(0x30)),
            Some(0x33)
        );
    }

    #[test]
    fn an_entity_weighs_each_joint_record_on_its_own() {
        let object = |blend: bool, tsb: u16| TmdObject {
            vertices: vec![[0; 3]; 3],
            normals: vec![[0, 0, 4096]],
            prims: vec![TmdPrim {
                vertices: [0, 1, 2],
                normals: [0, 0, 0],
                uv: [[0, 0]; 3],
                clut: 0,
                tsb,
                textured: true,
                blend,
                mix: PacketMix::Weighted,
                raw_y: false,
                flat_color: None,
                quad: None,
                uv_nudge: [0; 3],
            }],
            size: DrawSize::Whole,
            screen: None,
        };
        let model = Tmd {
            objects: vec![object(false, 0), object(true, 0), object(true, 1 << 5)],
        };
        let texture = solid_texture([255, 255, 255, 255]);
        let joints = [anim::Mat4x3::default(); 3];
        let mut mesh = EntityMesh {
            mesh: &model,
            texture: &texture,
            joints: &joints,
            tint: [255; 3],
            blend_weight: None,
            joint_blend: true,
            hidden_joints: 0,
            light_pos: None,
            per_joint_light: false,
            own_light: None,
            complex_object: None,
            view_z_shift: 0,
            light_rotation: None,
            fixed_light: None,
            joint_colours: NO_JOINT_COLOURS,
            hd_name: None,
            marni: None,
            nearest: false,
        };
        // An opaque joint stays on the per-packet path; each blending joint
        // takes its own ABR's weight, not the model's first.
        let weights: Vec<_> = model
            .objects
            .iter()
            .map(|object| mesh.object_blend_weight(object))
            .collect();
        assert_eq!(weights, [None, Some(0x80), Some(0x00)]);
        // A room record keeps the one weight it was given.
        mesh.joint_blend = false;
        mesh.blend_weight = Some(0x33);
        assert!(
            model
                .objects
                .iter()
                .all(|object| mesh.object_blend_weight(object) == Some(0x33))
        );
    }

    #[test]
    fn a_record_blend_weight_scales_the_per_texel_mix() {
        let mut texture = solid_texture([255, 255, 255, 255]);
        texture.stp = vec![false, true];
        let raster_vertex = |position: [f32; 2], u: f32, v: f32| RasterVertex {
            position,
            w: 1000.0,
            u,
            v,
            shade: [1.0; 3],
        };
        let triangle = |blend_weight| Triangle {
            raster: [
                raster_vertex([10.0, 10.0], 0.0, 0.0),
                raster_vertex([20.0, 10.0], 2.0, 0.0),
                raster_vertex([10.0, 20.0], 0.0, 0.0),
            ],
            depth: 1000.0,
            key: 1000,
            texture: 0,
            palette_row: 0,
            flat: None,
            blend: true,
            blend_weight,
            mix: PacketMix::Weighted,
            uv_nudge: [0; 3],
            view_depth: false,
            filtered: false,
            page_x: 0,
            marni: None,
            queue_key: 0.0,
            marni_half: 0.0,
        };
        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&solid_image(320, 240, [100, 100, 100, 255]));

        // The 0x33 override weight (0.2 background): (255 * 205 + 100 * 51) /
        // 256 = 224.
        rasterize_alone(&mut framebuffer, &texture, &triangle(Some(0x33)));
        assert_eq!(
            framebuffer_pixel(&framebuffer, 11, 11),
            [224, 224, 224, 255]
        );

        // The 0x80 half blend in unorm8: alpha 128 gives 128 + 50 = 178.
        framebuffer.blit(&solid_image(320, 240, [100, 100, 100, 255]));
        rasterize_alone(&mut framebuffer, &texture, &triangle(Some(0x80)));
        assert_eq!(
            framebuffer_pixel(&framebuffer, 11, 11),
            [178, 178, 178, 255]
        );

        // A zero background weight is opaque, the ABR 1 `B + F` rule.
        framebuffer.blit(&solid_image(320, 240, [100, 100, 100, 255]));
        rasterize_alone(&mut framebuffer, &texture, &triangle(Some(0)));
        assert_eq!(
            framebuffer_pixel(&framebuffer, 11, 11),
            [255, 255, 255, 255]
        );
    }

    #[test]
    fn an_additive_packet_adds_its_shaded_texel() {
        let mut texture = solid_texture([200, 120, 40, 255]);
        texture.stp = vec![false, true];
        let raster_vertex = |position: [f32; 2], u: f32, v: f32| RasterVertex {
            position,
            w: 1000.0,
            u,
            v,
            shade: [0.5; 3],
        };
        let triangle = Triangle {
            raster: [
                raster_vertex([10.0, 10.0], 0.0, 0.0),
                raster_vertex([20.0, 10.0], 2.0, 0.0),
                raster_vertex([10.0, 20.0], 0.0, 0.0),
            ],
            depth: 1000.0,
            key: 1000,
            texture: 0,
            palette_row: 0,
            flat: None,
            blend: true,
            blend_weight: None,
            mix: PacketMix::Add,
            uv_nudge: [0; 3],
            view_depth: false,
            filtered: false,
            page_x: 0,
            marni: None,
            queue_key: 0.0,
            marni_half: 0.0,
        };
        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&solid_image(320, 240, [100, 100, 100, 255]));
        rasterize_alone(&mut framebuffer, &texture, &triangle);
        // Half the texel on top of the background, saturating.
        assert_eq!(
            framebuffer_pixel(&framebuffer, 11, 11),
            [200, 160, 120, 255]
        );
    }

    #[test]
    fn a_quarter_packet_adds_a_quarter_of_its_shaded_texel() {
        let mut texture = solid_texture([200, 120, 40, 255]);
        texture.stp = vec![false, true];
        let raster_vertex = |position: [f32; 2], u: f32, v: f32| RasterVertex {
            position,
            w: 1000.0,
            u,
            v,
            shade: [0.5; 3],
        };
        let triangle = Triangle {
            raster: [
                raster_vertex([10.0, 10.0], 0.0, 0.0),
                raster_vertex([20.0, 10.0], 2.0, 0.0),
                raster_vertex([10.0, 20.0], 0.0, 0.0),
            ],
            depth: 1000.0,
            key: 1000,
            texture: 0,
            palette_row: 0,
            flat: None,
            blend: true,
            blend_weight: None,
            mix: PacketMix::AddQuarter,
            uv_nudge: [0; 3],
            view_depth: false,
            filtered: false,
            page_x: 0,
            marni: None,
            queue_key: 0.0,
            marni_half: 0.0,
        };
        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&solid_image(320, 240, [100, 100, 100, 255]));
        rasterize_alone(&mut framebuffer, &texture, &triangle);
        // Alpha 0x40 of half the texel (100, 60, 20) on top of the background.
        assert_eq!(
            framebuffer_pixel(&framebuffer, 11, 11),
            [125, 115, 105, 255]
        );
    }

    #[test]
    fn a_source_colour_packet_scales_the_background_by_its_texel() {
        let mut texture = solid_texture([200, 120, 40, 255]);
        texture.stp = vec![false, true];
        let raster_vertex = |position: [f32; 2], u: f32, v: f32| RasterVertex {
            position,
            w: 1000.0,
            u,
            v,
            shade: [1.0; 3],
        };
        let triangle = Triangle {
            raster: [
                raster_vertex([10.0, 10.0], 0.0, 0.0),
                raster_vertex([20.0, 10.0], 2.0, 0.0),
                raster_vertex([10.0, 20.0], 0.0, 0.0),
            ],
            depth: 1000.0,
            key: 1000,
            texture: 0,
            palette_row: 0,
            flat: None,
            blend: true,
            blend_weight: None,
            mix: PacketMix::SourceColour,
            uv_nudge: [0; 3],
            view_depth: false,
            filtered: false,
            page_x: 0,
            marni: None,
            queue_key: 0.0,
            marni_half: 0.0,
        };
        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&solid_image(320, 240, [100, 100, 100, 255]));
        rasterize_alone(&mut framebuffer, &texture, &triangle);
        // 200: 157 + 78; 120: 56 + 47; 40: 6 + 16.
        assert_eq!(framebuffer_pixel(&framebuffer, 11, 11), [235, 103, 22, 255]);
    }

    #[test]
    fn the_re2_door_light_is_marnis() {
        use crate::door2::vm::LIGHT_MATRIX;
        let camera = Camera::from_points(
            crate::door2::vm::CAMERA_FROM,
            [0; 3],
            crate::door2::vm::FOCAL_LENGTH,
        );
        let ambient = [63, 63, 73];
        let light = re2_door_light(&camera, ambient);
        assert_eq!(light.ambient, [63.0, 63.0, 73.0]);
        let stored = stored_camera_matrix(camera.from, camera.look_at);
        // The last is door `0x16`'s ladder as it comes down into 410.
        for rotation in [[0, 0, 0], [0, 1024, 0], [300, -700, 90], [2048, 0, -600]] {
            let world = anim::rotation_matrix(rotation[0], rotation[1], rotation[2]);
            let draw_matrix = mul_matrix0(&stored, &world)
                .map(|row| row.map(|entry| f32::from(entry as i16) / 4096.0));
            for normal in [
                [4096i16, 0, 0],
                [0, 4096, 0],
                [0, -4096, 0],
                [2896, -2896, 0],
            ] {
                let shade = reference_vertex_shade(&stored, &draw_matrix, normal, &light, None);
                // `door_ll * view * world`, applied to the normal the
                // vertices' Y flip applies to as well.
                let n = [
                    f64::from(normal[0]),
                    -f64::from(normal[1]),
                    f64::from(normal[2]),
                ];
                let composite = mul_matrix0(&stored, &world);
                let view_normal: [f64; 3] = std::array::from_fn(|row| {
                    (0..3)
                        .map(|k| f64::from(composite[row][k]) * n[k])
                        .sum::<f64>()
                        / 4096.0
                });
                // Marni's light matrix has its Y column negated against the
                // Y-up view's normal.
                let expected = LIGHT_MATRIX
                    .iter()
                    .map(|row| {
                        let l = (0..3)
                            .map(|k| {
                                f64::from(row[k]) * view_normal[k] * if k == 1 { -1.0 } else { 1.0 }
                            })
                            .sum::<f64>()
                            / (4096.0 * 4096.0);
                        100.0 * l.max(0.0)
                    })
                    .sum::<f64>();
                for (channel, ambient) in shade.into_iter().zip(ambient) {
                    let expected = (f64::from(ambient) + expected).min(CHANNEL_MAX);
                    assert!(
                        (channel.min(CHANNEL_MAX) - expected).abs() < 1.0,
                        "{rotation:?} {normal:?}: {channel} vs {expected}"
                    );
                }
            }
        }
    }

    /// The room's camera on screen gives a door its ambient, which the door's
    /// lit parts are drawn over.
    #[test]
    fn an_re2_doors_ambient_is_the_cut_it_leaves() {
        let cut = |ambient, re2_gain| crate::state::Cut {
            light: Some(crate::state::CameraLight {
                // A LIT byte on the 12-bit scale, as `rdt2` keeps it.
                ambient: ambient_bytes(ambient),
                lights: [Light {
                    re2_gain,
                    ..Light::default()
                }; 3],
            }),
            ..crate::state::Cut::default()
        };
        fn ambient_bytes(bytes: [u32; 3]) -> [i16; 3] {
            bytes.map(|byte| (byte * 0x1000).div_ceil(255) as i16)
        }
        let mut room = RoomState {
            cuts: vec![cut([9, 9, 9], Some(1)), cut([1, 83, 255], Some(1))],
            current_cut: 1,
            ..RoomState::default()
        };
        assert_eq!(re2_door_ambient(&room), [1, 83, 255]);
        // An RE1 room has none for its doors.
        room.cuts[1] = cut([1, 83, 255], None);
        assert_eq!(re2_door_ambient(&room), [0; 3]);

        let object = triangle_object([[0, 0, 600], [0, -100, 600], [100, 0, 600]]);
        let mut frame = door_frame(&object, true, crate::door::vm::DoorShading::Lit);
        frame.ambient = [1, 83, 255];
        let door = DoorScene::new(&frame);
        let texture = solid_texture([200, 150, 100, 255]);
        let lit = &door.meshes(&texture)[1];
        assert_eq!(lit.fixed_light.unwrap().ambient, [1.0, 83.0, 255.0]);
    }

    /// `Door_Trans` lights a part as it stood on the frame before, and by
    /// the ambient alone on its first.
    #[test]
    fn an_re2_doors_part_is_lit_as_it_stood_a_frame_ago() {
        let object = triangle_object([[0, 0, 600], [0, -100, 600], [100, 0, 600]]);
        let mut frame = door_frame(&object, true, crate::door::vm::DoorShading::Lit);
        frame.camera.from = crate::door2::vm::CAMERA_FROM;
        frame.camera.to = [0; 3];
        frame.ambient = [10, 20, 30];
        let texture = solid_texture([255; 4]);
        let shade = |frame: &crate::door::vm::Frame<'_>, turn: &[[i32; 3]; 3], normal| {
            let door = DoorScene::new(frame);
            let light = door.meshes(&texture)[1].primary_light(dark_entity_light());
            let view = stored_camera_matrix(door.camera.from, door.camera.look_at);
            let draw = mul_matrix0(&view, turn)
                .map(|row| row.map(|entry| f32::from(entry as i16) / 4096.0));
            reference_vertex_shade(&view, &draw, normal, &light, None)
        };
        let before = anim::rotation_matrix(0, 700, 100);
        let now = anim::rotation_matrix(0, 1000, 100);
        let mut moved = false;
        for normal in [[4096i16, 0, 0], [0, -4096, 0], [-2896, 0, 2896]] {
            frame.orders[0].matrix.r = before;
            frame.orders[0].light_turn = before;
            let stood = shade(&frame, &before, normal);
            frame.orders[0].matrix.r = now;
            let still = shade(&frame, &now, normal);
            for (stood, still) in stood.iter().zip(still) {
                assert!((stood - still).abs() < 1.0, "{stood} against {still}");
            }
            frame.orders[0].light_turn = now;
            let turned = shade(&frame, &now, normal);
            moved |= (turned[0] - still[0]).abs() > 5.0;
            frame.orders[0].light_turn = [[0; 3]; 3];
            assert_eq!(shade(&frame, &now, normal), [10.0, 20.0, 30.0]);
        }
        assert!(moved);
    }

    /// `MarniOTag::AddPrimitiveAsZ` (`0x416500`) puts a part at the head of
    /// its slot, so of a gate's bars, all in one, the last is drawn first.
    #[test]
    fn an_re2_doors_parts_are_drawn_the_last_of_a_slot_first() {
        use crate::door::vm::DoorShading;
        let object = triangle_object([[0, 0, 0], [0, -100, 0], [100, 0, 0]]);
        let mut frame = door_frame(&object, true, DoorShading::Lit);
        frame.camera.from = crate::door2::vm::CAMERA_FROM;
        frame.camera.to = [0; 3];
        frame.orders.clear();
        // Each part's distance from the camera: the table's slots are 2048
        // deep.
        for (ahead, shading) in [
            (9000, DoorShading::Lit),
            (9000, DoorShading::Lit),
            (14000, DoorShading::Lit),
            (14000, DoorShading::LitAdditive),
            (10000, DoorShading::Lit),
        ] {
            let mut order = door_frame(&object, true, shading).orders.remove(0);
            order.matrix.t = [frame.camera.from[0] - ahead, 0, 0];
            frame.orders.push(order);
        }
        let texture = solid_texture([255; 4]);
        let door = DoorScene::new(&frame);
        let drawn: Vec<u32> = (door.meshes(&texture).iter().skip(1))
            .map(|mesh| (!mesh.hidden_joints).trailing_zeros())
            .collect();
        assert_eq!(drawn, [2, 4, 1, 0, 3]);
    }

    /// RE2 dots a part's normals with `llMatrix * Workm`, with no camera in
    /// between (#383): a light above a body lights its upward faces fully
    /// however the camera looks at it. RE1's camera-space dot agrees only
    /// for a level camera.
    #[test]
    fn an_re2_part_meets_its_light_in_its_own_space() {
        let lighting = Lighting {
            ambient: [0; 3],
            lights: [
                Light {
                    pos: [0, -4000, 0],
                    color: [0xFF; 3],
                    kind: 0,
                    radius: 0xFFFF,
                    re2_gain: Some(1),
                },
                Light::default(),
                Light::default(),
            ],
        };
        assert!(lighting.is_re2());
        let light = lighting.latched([0; 3]);
        // A normal facing up (the file's -Y) under a light straight above.
        let up = [0i16, -4096, 0];
        let identity = anim::rotation_matrix(0, 0, 0);
        let lit = |rotation: &[[i32; 3]; 3]| re2_vertex_shade(rotation, up, &light)[0];
        assert!(
            (lit(&identity) - CHANNEL_MAX).abs() < 0.5,
            "{}",
            lit(&identity)
        );
        // A part turned on its side faces the same normal away from it.
        let side = anim::rotation_matrix(1024, 0, 0);
        assert_eq!(lit(&side), 0.0);

        let level = Camera::from_points([0, -1000, -6000], [0, -1000, 0], 600);
        let pitched = Camera::from_points([0, -5000, -3000], [0, 0, 0], 600);
        let shade_through = |camera: &Camera, rotation: &[[i32; 3]; 3], normal| {
            let stored = stored_camera_matrix(camera.from, camera.look_at);
            let draw_matrix = mul_matrix0(&stored, rotation)
                .map(|row| row.map(|entry| f32::from(entry as i16) / 4096.0));
            reference_vertex_shade(&stored, &draw_matrix, normal, &light, None)
        };
        let mut pitch_differs = false;
        for rotation in [[0, 0, 0], [0, 1024, 0], [300, -700, 90]] {
            let rotation = anim::rotation_matrix(rotation[0], rotation[1], rotation[2]);
            for normal in [up, [4096, 0, 0], [2896, -2896, 0], [-1000, -3000, 2000]] {
                let shade = re2_vertex_shade(&rotation, normal, &light);
                let level = shade_through(&level, &rotation, normal);
                for (part, camera) in shade.iter().zip(level) {
                    assert!(
                        (part - camera).abs() < 1.0,
                        "{normal:?}: {shade:?} vs {level:?}"
                    );
                }
                let pitched = shade_through(&pitched, &rotation, normal);
                pitch_differs |= (shade[0] - pitched[0]).abs() > 20.0;
            }
        }
        assert!(pitch_differs);
    }

    fn re2_light(kind: u16, pos: [i32; 3], color: [u8; 3], radius: u16, gain: u8) -> Light {
        Light {
            pos,
            color,
            kind,
            radius,
            re2_gain: Some(gain),
        }
    }

    /// `Set_light`'s matrices as the original left them, their rows signed as
    /// arklay has them: room 500's first camera as Claire comes in, whose
    /// second colour only the table's coarse root gives (an exact one has 27),
    /// and a directional light under a gain of 2.
    #[test]
    fn an_re2_light_is_latched_in_the_originals_steps() {
        let room = Lighting {
            ambient: [0; 3],
            lights: [
                re2_light(0, [-21100, -4500, -24400], [168; 3], 21800, 1),
                re2_light(0, [-22750, -4500, -26600], [158; 3], 17500, 1),
                re2_light(0, [0; 3], [0; 3], 0, 1),
            ],
        };
        let lit = room.latched([-8362, -8923, -25842]);
        let source = |dir, colour| EntityLightSource {
            dir,
            color: [colour; 3],
        };
        assert_eq!(
            lit.sources,
            [
                source([3846, 1338, -439], 69),
                source([3909, 1204, 204], 28),
                source([-1198, 1278, -3702], 0),
            ]
        );
        assert_eq!(lit.unit(), 1.0);

        let sun = Lighting {
            ambient: [0; 3],
            lights: [re2_light(1, [1000, 2000, -3000], [200, 90, 255], 0, 2); 3],
        };
        let [first, ..] = sun.latched([5, 6, 7]).sources;
        // 4096 / sqrt(14) is 1094.7: the gain doubles what is left of it.
        assert_eq!(first.dir, [2188, -4378, -6568]);
        assert_eq!(first.color, [200, 90, 255]);
    }

    /// `MulMatrix0(llMatrix, Workm)` for room 200's object 5, turned 576, as
    /// the original left `Marni`'s light matrix: its nine sums are floored on
    /// its own signs.
    #[test]
    fn an_re2_light_row_is_floored_once_on_the_originals_signs() {
        let turn = crate::player2::Matrix {
            m: crate::player2::rot_matrix([0, 576, 0]),
            t: [0; 3],
        }
        .drawn();
        let of = |[x, y, z]: [i32; 3]| [-x, y, -z];
        for (stored, row) in [
            ([-1308, -184, -3877], [2167, -184, -3471]),
            ([-2383, -334, 3314], [-4074, -334, 260]),
            ([3835, 1425, -195], [2583, 1425, 2840]),
            ([-888, -125, -3996], [2525, -125, -3221]),
            ([-2636, -126, -3132], [748, -126, -4025]),
        ] {
            assert_eq!(re2_light_row(of(stored), &turn.r), of(row));
        }
    }

    /// Marni keeps a corner's lit channel as a byte, and its product with the
    /// part's colour as another; an RE1 room's stays whole.
    #[test]
    fn an_re2_corners_shade_is_truncated_twice() {
        let mesh = mesh_at(1000, false);
        let shade = |re2: bool| {
            let lighting = Lighting {
                ambient: [1000, 1000, 1000],
                lights: [Light {
                    re2_gain: re2.then_some(1),
                    ..Light::default()
                }; 3],
            };
            let mut triangles = Vec::new();
            let mut light = lighting.latched([0; 3]);
            light.ambient = [100.7; 3];
            collect_triangles(
                &mesh.objects[0],
                &identity(),
                &straight_camera(),
                Some(&lighting),
                Some(light),
                false,
                0,
                [200; 3],
                None,
                None,
                false,
                &mut triangles,
            );
            triangles[0].raster[0].shade[0]
        };
        assert_eq!(shade(true), 78.0 / 255.0);
        let whole = (100.7 * 200.0 / 255.0 / 255.0) as f32;
        assert!((shade(false) - whole).abs() < 1e-6);
    }

    /// `Mirror_trans` lights the reflection from where the first draw has just
    /// put part 0, not from where the draw before left it.
    #[test]
    fn an_re2_reflection_is_lit_from_this_draws_part_0() {
        let mesh = mesh_at(1000, false);
        let texture = solid_texture([0; 4]);
        let mut joint = identity();
        joint.t = [7, 8, 9];
        let joints = [joint];
        let mesh = EntityMesh {
            mesh: &mesh,
            texture: &texture,
            joints: &joints,
            tint: [255; 3],
            blend_weight: None,
            joint_blend: false,
            hidden_joints: 0,
            light_pos: Some([1, 2, 3]),
            per_joint_light: false,
            own_light: None,
            complex_object: None,
            view_z_shift: 0,
            light_rotation: None,
            fixed_light: None,
            joint_colours: NO_JOINT_COLOURS,
            hd_name: None,
            marni: None,
            nearest: false,
        };
        let shown = [1; 2];
        let moved = Default::default();
        // The second is hung on a body whose part 0 is elsewhere.
        let roots = [(1, [70, 80, 90])].into();
        let of = |shows| MirrorPass {
            camera: straight_camera(),
            shows,
        };
        let parts = of(MirrorShows::Parts {
            shown: &shown,
            moved: &moved,
            roots: &roots,
        });
        assert_eq!(parts.seen(0, &mesh).light_pos, Some([7, 8, 9]));
        assert_eq!(parts.seen(1, &mesh).light_pos, Some([70, 80, 90]));
        let joints = of(MirrorShows::Joints(MirrorSpan {
            axis_x: true,
            plane: 0,
            extent_min: 0,
            extent_max: 0,
            camera_pos: [0; 3],
        }));
        assert_eq!(joints.seen(0, &mesh).light_pos, Some([1, 2, 3]));
    }

    #[test]
    fn a_back_facing_door_packet_is_culled() {
        let mesh = mesh_at(1000, true);
        let texture = solid_texture([10, 20, 30, 255]);
        let joints = [identity()];
        let mut framebuffer = Framebuffer::new();
        framebuffer.draw_model_unlit(&mesh, &texture, &joints, &straight_camera());
        assert!(
            framebuffer.rgba.iter().all(|&byte| byte == 0),
            "a door packet facing away must not paint"
        );

        // The same packet the other way round paints.
        let mut framebuffer = Framebuffer::new();
        let front = mesh_at(1000, false);
        framebuffer.draw_model_unlit(&front, &texture, &joints, &straight_camera());
        assert_ne!(framebuffer_pixel(&framebuffer, 200, 100), [0, 0, 0, 0]);
    }

    #[test]
    fn a_quad_drops_whole_when_one_corner_is_inside_the_near_plane() {
        // Ring (0,1,3,2); only the (0,3,2) half is supplied. With corner 1 in
        // front the half paints; with corner 1 behind the near plane the whole
        // quad must drop instead of leaving the half.
        let quad = |behind: bool| Tmd {
            objects: vec![TmdObject {
                vertices: vec![
                    [0, 0, 1000],
                    [1000, -1000, if behind { 0 } else { 1000 }],
                    [1000, 0, 1000],
                    [0, -1000, 1000],
                ],
                normals: vec![[0, 0, 4096]],
                prims: vec![TmdPrim {
                    vertices: [0, 3, 2],
                    normals: [0, 0, 0],
                    uv: [[0, 0]; 3],
                    clut: 0x7800,
                    tsb: 0x80,
                    textured: true,
                    blend: false,
                    mix: PacketMix::Weighted,
                    raw_y: false,
                    flat_color: None,
                    quad: Some([0, 1, 3, 2]),
                    uv_nudge: [0; 3],
                }],
                size: DrawSize::Whole,
                screen: None,
            }],
        };
        let texture = solid_texture([10, 20, 30, 255]);
        let joints = [identity()];
        let lighting = Lighting {
            ambient: [4095; 3],
            lights: [Light::default(); 3],
        };

        let mut visible = Framebuffer::new();
        visible.draw_model(
            &quad(false),
            &texture,
            &joints,
            &straight_camera(),
            &lighting,
        );
        assert_ne!(framebuffer_pixel(&visible, 200, 100), [0, 0, 0, 0]);

        let mut dropped = Framebuffer::new();
        dropped.draw_model(
            &quad(true),
            &texture,
            &joints,
            &straight_camera(),
            &lighting,
        );
        assert!(
            dropped.rgba.iter().all(|&byte| byte == 0),
            "half a quad survived a clipped corner"
        );
    }

    #[test]
    fn the_clip_rect_bounds_an_ivm_draw() {
        use crate::ivm::{Ivm, IvmObject, IvmPrim, IvmPrimKind};
        let model = Ivm {
            texture: solid_texture([255, 255, 255, 255]),
            objects: vec![IvmObject {
                vertices: vec![[-3000, 3000, 1000], [0, -3000, 1000], [3000, 3000, 1000]],
                normals: vec![[0, 0, 4096]],
                prims: vec![IvmPrim {
                    kind: IvmPrimKind::Gouraud,
                    vertex_count: 3,
                    vertices: [0, 1, 2, 0],
                    normals: [0; 4],
                    uv: [[0, 0]; 4],
                    colors: [[255; 3]; 3],
                    clut: 0,
                    tsb: 0,
                    blend: false,
                }],
            }],
        };
        let clip = [150, 110, 20, 20];
        let mut framebuffer = Framebuffer::new();
        framebuffer.set_clip_rect(Some(clip));
        framebuffer.draw_ivm_unlit(&model, &[identity()], &straight_camera());
        let width = framebuffer.width as usize;
        let painted: Vec<(usize, usize)> = framebuffer
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, pixel)| pixel[3] != 0)
            .map(|(index, _)| (index % width, index / width))
            .collect();
        assert_eq!(painted.len(), 20 * 20, "the triangle should fill the clip");
        assert!(
            painted
                .iter()
                .all(|&(x, y)| (150..170).contains(&x) && (110..130).contains(&y))
        );
    }

    #[test]
    fn a_recorded_ivm_draw_is_a_model_item_over_its_clip() {
        use crate::ivm::{Ivm, IvmObject, IvmPrim, IvmPrimKind};
        let model = std::sync::Arc::new(Ivm {
            texture: solid_texture([255, 255, 255, 255]),
            objects: vec![IvmObject {
                vertices: vec![[-3000, 3000, 1000], [0, -3000, 1000], [3000, 3000, 1000]],
                normals: vec![[0, 0, 4096]],
                prims: vec![IvmPrim {
                    kind: IvmPrimKind::Gouraud,
                    vertex_count: 3,
                    vertices: [0, 1, 2, 0],
                    normals: [0; 4],
                    uv: [[0, 0]; 4],
                    colors: [[255; 3]; 3],
                    clut: 0,
                    tsb: 0,
                    blend: false,
                }],
            }],
        });
        let clip = [150, 110, 20, 20];
        let navy = |framebuffer: &mut Framebuffer| {
            for y in 100..140 {
                for x in 140..180 {
                    let offset = (y * 320 + x) * 4;
                    framebuffer.rgba[offset..offset + 4].copy_from_slice(&[0, 0, 0x20, 255]);
                }
            }
        };
        let pixel = |framebuffer: &Framebuffer, x: usize, y: usize| {
            let offset = (y * 320 + x) * 4;
            [
                framebuffer.rgba[offset],
                framebuffer.rgba[offset + 1],
                framebuffer.rgba[offset + 2],
            ]
        };

        let mut framebuffer = Framebuffer::new();
        navy(&mut framebuffer);
        framebuffer.record();
        framebuffer.list_mut().unwrap().offset = [8, 0];
        framebuffer.set_clip_rect(Some(clip));
        framebuffer.draw_ivm_captured(&model, &[identity()], &straight_camera(), None, None);
        // Nothing is drawn in software: the model is an item over the clip,
        // drawn over whatever the frame drew under it.
        assert_eq!(pixel(&framebuffer, 160, 120), [0, 0, 0x20]);
        let items = &framebuffer.list().unwrap().items;
        let [item] = &items[..] else {
            panic!("expected one item, got {}", items.len());
        };
        assert_eq!(item.rect, [158.0, 110.0, 178.0, 130.0]);
        assert_eq!(item.clip, [158, 110, 178, 130]);
        assert_eq!(item.uv, [0.0, 0.0, 1.0, 1.0]);
        let crate::draw2d::Kind::Model(queued) = &item.kind else {
            panic!("not a model item");
        };
        assert!(matches!(
            &queued.source,
            crate::hires::ModelSource::Item(ivm) if std::sync::Arc::ptr_eq(ivm, &model)
        ));
        assert_eq!(queued.vertices.len(), 3);
        // Untextured, and the triangle spans the whole clip: its corners
        // land outside the item's clip space.
        assert!(
            queued
                .vertices
                .iter()
                .all(|vertex| vertex.packed == 1 << 25)
        );
        assert!(queued.vertices.iter().all(|vertex| {
            let [x, y, _, w] = vertex.clip;
            w > 0.0 && (x / w).abs().max((y / w).abs()) > 1.0
        }));

        // Without a list the software draws it.
        let mut framebuffer = Framebuffer::new();
        navy(&mut framebuffer);
        framebuffer.set_clip_rect(Some(clip));
        framebuffer.draw_ivm_captured(&model, &[identity()], &straight_camera(), None, None);
        assert_eq!(pixel(&framebuffer, 160, 120), [255; 3]);
        assert_eq!(pixel(&framebuffer, 149, 110), [0, 0, 0x20]);

        // A model with nothing to draw records nothing.
        let empty = std::sync::Arc::new(Ivm {
            texture: solid_texture([255, 255, 255, 255]),
            objects: Vec::new(),
        });
        let mut framebuffer = Framebuffer::new();
        framebuffer.record();
        framebuffer.set_clip_rect(Some(clip));
        framebuffer.draw_ivm_captured(&empty, &[], &straight_camera(), None, None);
        assert!(framebuffer.list().unwrap().items.is_empty());
    }

    #[test]
    fn an_ivm_quad_drops_whole_and_gouraud_interpolates_corner_colours() {
        use crate::ivm::{Ivm, IvmObject, IvmPrim, IvmPrimKind};
        let texture = solid_texture([255, 255, 255, 255]);
        let camera = straight_camera();

        // A quad fan's corner 1 is behind the near plane: both halves drop.
        let mut quad = Ivm {
            texture: texture.clone(),
            objects: vec![IvmObject {
                vertices: vec![
                    [1000, -1000, 1000],
                    [0, 0, 0],
                    [-1000, -1000, 1000],
                    [0, 1000, 1000],
                ],
                normals: vec![[0, 0, 4096]],
                prims: vec![IvmPrim {
                    kind: IvmPrimKind::TexturedGouraud,
                    vertex_count: 4,
                    // The corner ring is (0, 1, 3, 2).
                    vertices: [0, 1, 3, 2],
                    normals: [0; 4],
                    uv: [[0, 0]; 4],
                    colors: [[255; 3]; 3],
                    clut: 0,
                    tsb: 0,
                    blend: false,
                }],
            }],
        };
        let mut framebuffer = Framebuffer::new();
        framebuffer.draw_ivm_unlit(&quad, &[identity()], &camera);
        assert!(
            framebuffer.rgba.iter().all(|&byte| byte == 0),
            "an IVM quad survived a clipped corner"
        );

        // With every corner in front the quad paints.
        quad.objects[0].vertices[1] = [0, 0, 1000];
        let mut framebuffer = Framebuffer::new();
        framebuffer.draw_ivm_unlit(&quad, &[identity()], &camera);
        assert!(
            framebuffer
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[3] != 0),
            "an unclipped IVM quad did not paint"
        );

        // An untextured gouraud triangle with three distinct corner colours
        // interpolates: each corner is dominated by its own channel and the
        // centre is a near-equal mix.
        let gouraud = Ivm {
            texture: solid_texture([0, 0, 0, 255]),
            objects: vec![IvmObject {
                vertices: vec![[-300, 200, 1000], [0, -200, 1000], [300, 200, 1000]],
                normals: vec![[0, 0, 4096]],
                prims: vec![IvmPrim {
                    kind: IvmPrimKind::Gouraud,
                    vertex_count: 3,
                    vertices: [0, 1, 2, 0],
                    normals: [0; 4],
                    uv: [[0, 0]; 4],
                    colors: [[255, 0, 0], [0, 0, 255], [0, 255, 0]],
                    clut: 0,
                    tsb: 0,
                    blend: false,
                }],
            }],
        };
        let mut framebuffer = Framebuffer::new();
        framebuffer.draw_ivm_unlit(&gouraud, &[identity()], &camera);
        let red = framebuffer_pixel(&framebuffer, 110, 155);
        let green = framebuffer_pixel(&framebuffer, 210, 155);
        let blue = framebuffer_pixel(&framebuffer, 160, 95);
        assert!(
            red[0] > 200 && red[1] < 60 && red[2] < 60,
            "red corner {red:?}"
        );
        assert!(
            green[1] > 200 && green[0] < 60 && green[2] < 60,
            "green corner {green:?}"
        );
        assert!(
            blue[2] > 200 && blue[0] < 60 && blue[1] < 60,
            "blue corner {blue:?}"
        );
        let centre = framebuffer_pixel(&framebuffer, 160, 140);
        for channel in centre[..3].iter() {
            assert!(*channel > 40 && *channel < 200, "centre {centre:?}");
        }
    }

    #[test]
    fn the_item_view_and_door_captures_stay_deterministic() {
        let texture = solid_texture([10, 20, 30, 255]);
        let joints = [identity()];
        let mut first = Framebuffer::new();
        first.draw_model_unlit(&mesh_at(1000, false), &texture, &joints, &straight_camera());
        let mut second = Framebuffer::new();
        second.draw_model_unlit(&mesh_at(1000, false), &texture, &joints, &straight_camera());
        assert_eq!(first.rgba, second.rgba, "door captures differ");

        let ivm = crate::ivm::Ivm {
            texture: solid_texture([1, 2, 3, 255]),
            objects: vec![crate::ivm::IvmObject {
                vertices: vec![[-1000, 1000, 1000], [1000, 1000, 1000], [0, -1000, 1000]],
                normals: vec![[0, 0, 4096]],
                prims: vec![crate::ivm::IvmPrim {
                    kind: crate::ivm::IvmPrimKind::Gouraud,
                    vertex_count: 3,
                    vertices: [0, 1, 2, 0],
                    normals: [0; 4],
                    uv: [[0, 0]; 4],
                    colors: [[10, 0, 0], [0, 10, 0], [0, 0, 10]],
                    clut: 0,
                    tsb: 0,
                    blend: false,
                }],
            }],
        };
        let mut first = Framebuffer::new();
        first.draw_ivm_unlit(&ivm, &[identity()], &straight_camera());
        let mut second = Framebuffer::new();
        second.draw_ivm_unlit(&ivm, &[identity()], &straight_camera());
        assert_eq!(first.rgba, second.rgba, "item-view captures differ");
    }

    #[test]
    fn latched_lighting_uses_xz_falloff_the_80_cap_and_truncated_ambient() {
        let ambient_only = Lighting {
            ambient: [4095, 1775, 15],
            lights: [Light::default(); 3],
        };
        // The 12-bit ambient converts with the original's `value * 255 / 4096`.
        let light = ambient_only.latched([0, 0, 0]);
        assert_eq!(light.ambient, [254.0, 110.0, 0.0]);
        for source in light.sources {
            assert_eq!(source.color, [0; 3]);
        }

        // A point light at the entity's own X/Z (a huge Y offset does not
        // count for falloff) reaches full attenuation; its 255 colour caps at
        // 0x80 before the 1/128 scale, so the latched colour is 255.
        let point = Lighting {
            ambient: [0; 3],
            lights: [
                Light {
                    pos: [0, 100_000, 0],
                    color: [255, 255, 255],
                    kind: 0,
                    radius: 1000,
                    re2_gain: None,
                },
                Light::default(),
                Light::default(),
            ],
        };
        let light = point.latched([0, 0, 0]);
        assert_eq!(light.sources[0].color, [128, 128, 128]);
        // The stored direction is `F * normalize(entity - light)` in 4.12: the
        // entity sits at the light's X/Z, so only the Y term survives and the
        // negation flips it.
        assert_eq!(light.sources[0].dir, [0, 4096, 0]);

        // Half the radius out on X/Z truncates each channel, and the direction
        // is normalized over all three axes.
        let point = Lighting {
            ambient: [0; 3],
            lights: [
                Light {
                    pos: [0, 0, 0],
                    color: [201, 101, 3],
                    kind: 0,
                    radius: 1000,
                    re2_gain: None,
                },
                Light::default(),
                Light::default(),
            ],
        };
        let light = point.latched([300, 0, 400]);
        assert_eq!(
            light.sources[0].color,
            [100, 50, 1],
            "attenuated bytes before the 0x80 cap"
        );
        // normalize(entity - light) = (0.6, 0, 0.8), Y negated (zero here),
        // truncated to 4.12.
        assert_eq!(light.sources[0].dir, [2457, 0, 3276]);

        // A light at or beyond the radius contributes nothing, and a zero
        // radius is black.
        assert_eq!(point.latched([0, 0, 1000]).sources[0].color, [0; 3]);
        let zero = Lighting {
            ambient: [0; 3],
            lights: [
                Light {
                    pos: [0; 3],
                    color: [255, 0, 0],
                    kind: 0,
                    radius: 0,
                    re2_gain: None,
                },
                Light::default(),
                Light::default(),
            ],
        };
        let light = zero.latched([0, 0, 0]);
        assert_eq!(light.sources[0].color, [0; 3]);
        assert_eq!(light.sources[0].dir, [0, 0, 0]);

        // The radius is unsigned: 0xFFFF is the widest falloff, not -1, so a
        // room whose lights store it stays lit at any in-room distance.
        let wide = Lighting {
            ambient: [0; 3],
            lights: [
                Light {
                    pos: [0; 3],
                    color: [255, 255, 255],
                    kind: 0,
                    radius: 0xFFFF,
                    re2_gain: None,
                },
                Light::default(),
                Light::default(),
            ],
        };
        let light = wide.latched([0, 0, 1000]);
        assert_eq!(light.sources[0].color, [128, 128, 128]);

        // A directional light's position is its direction vector: it is
        // normalized, capped at 0x80 and reversed (the stored direction points
        // towards the light).
        let directional = Lighting {
            ambient: [16, 16, 16],
            lights: [
                Light {
                    pos: [1, 0, 0],
                    color: [200, 200, 200],
                    kind: 1,
                    radius: 0,
                    re2_gain: None,
                },
                Light::default(),
                Light::default(),
            ],
        };
        let light = directional.latched([0, 0, 0]);
        assert_eq!(light.sources[0].color, [128, 128, 128]);
        // `F * normalize((1,0,0))` in 4.12.
        assert_eq!(light.sources[0].dir, [4096, 0, 0]);
        assert!((light.ambient[0] - 0.0).abs() < 1e-9);
    }

    #[test]
    fn untextured_gouraud_folds_the_packet_colour_into_the_shade() {
        // An untextured packet's colour word is a vertex colour in the
        // original's 1/1024 units; the sampled flat colour is white, so a full
        // ambient and an 0xFF colour give 255 * 255 / 1024 = 63.
        let mut mesh = mesh_at(1000, false);
        mesh.objects[0].prims[0].textured = false;
        mesh.objects[0].prims[0].flat_color = Some([255, 255, 255]);
        let texture = solid_texture([200, 200, 200, 255]);
        let joints = [identity()];
        let lighting = Lighting {
            ambient: [4096; 3],
            lights: [Light::default(); 3],
        };
        let mut framebuffer = Framebuffer::new();
        framebuffer.draw_model(&mesh, &texture, &joints, &straight_camera(), &lighting);
        assert_eq!(framebuffer_pixel(&framebuffer, 200, 100), [64, 64, 64, 255]);
    }

    #[test]
    fn a_lit_scene_matches_hand_computed_pixels() {
        // The texture is 200 grey. A directional light [-1] points its
        // direction along +Z, so the triangle's +Z normal takes the full
        // diffuse; its 64 colour scales to 64 / 128 = 0.5 by the original's
        // byte conversion, and 200 * 127.5 / 255 = 100.
        let mesh = mesh_at(1000, false);
        let texture = solid_texture([200, 200, 200, 255]);
        let joints = [identity()];
        let lighting = Lighting {
            ambient: [0; 3],
            lights: [
                Light {
                    pos: [0, 0, -1],
                    color: [64, 64, 64],
                    kind: 1,
                    radius: 0,
                    re2_gain: None,
                },
                Light::default(),
                Light::default(),
            ],
        };
        let mut framebuffer = Framebuffer::new();
        framebuffer.draw_model(&mesh, &texture, &joints, &straight_camera(), &lighting);
        assert_eq!(
            framebuffer_pixel(&framebuffer, 200, 100),
            [100, 100, 100, 255]
        );

        // A point light on the normal's side with half the falloff radius:
        // the 500-unit X/Z distance halves the colour to 32 (63.75 after the
        // 1/128 scale), so the pixel is 200 * 63.75 / 255 = 50.
        let lighting = Lighting {
            ambient: [0; 3],
            lights: [
                Light {
                    pos: [0, 0, 500],
                    color: [64, 64, 64],
                    kind: 0,
                    radius: 1000,
                    re2_gain: None,
                },
                Light::default(),
                Light::default(),
            ],
        };
        let mut framebuffer = Framebuffer::new();
        framebuffer.draw_model(&mesh, &texture, &joints, &straight_camera(), &lighting);
        assert_eq!(framebuffer_pixel(&framebuffer, 200, 100), [50, 50, 50, 255]);

        // The same light on the other side of the surface leaves the +Z normal
        // unlit: the per-vertex normal is what selects diffuse.
        let lighting = Lighting {
            ambient: [0; 3],
            lights: [
                Light {
                    pos: [0, 0, 1],
                    color: [64, 64, 64],
                    kind: 1,
                    radius: 0,
                    re2_gain: None,
                },
                Light::default(),
                Light::default(),
            ],
        };
        let mut framebuffer = Framebuffer::new();
        framebuffer.draw_model(&mesh, &texture, &joints, &straight_camera(), &lighting);
        assert_eq!(framebuffer_pixel(&framebuffer, 200, 100), [0, 0, 0, 255]);
    }

    #[test]
    fn background_sampling_follows_the_origin_and_colour() {
        let mut image = Image {
            width: 320,
            height: 240,
            rgba: Vec::with_capacity(320 * 240 * 4),
        };
        for y in 0..240u32 {
            for x in 0..320u32 {
                image
                    .rgba
                    .extend_from_slice(&[(x % 256) as u8, (y % 256) as u8, 7, 255]);
            }
        }
        let mut framebuffer = Framebuffer::new();
        framebuffer.draw_background(&image, [1, 2], [255, 255, 255]);
        // Origin +1 samples one pixel further left; +1 in Y samples one row
        // up. The trailing edge clamps to the image's own edge.
        assert_eq!(framebuffer_pixel(&framebuffer, 0, 0), [0, 0, 7, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 5, 5), [4, 3, 7, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 319, 239), [62, 237, 7, 255]);

        let mut framebuffer = Framebuffer::new();
        framebuffer.draw_background(&image, [0, 0], [128, 255, 0]);
        assert_eq!(
            framebuffer_pixel(&framebuffer, 4, 3),
            [(4u32 * 128 / 255) as u8, 3, 0, 255]
        );
    }

    #[test]
    fn background_colour_rounds_like_the_reference() {
        // Texels of the RE1 epilogue backdrop and what the reference shows
        // them as under its 0x60 shade (colour 191): truncating shows 8 and 41
        // a level dark, and a doubled shade (192) shows 74 and 82 a level
        // bright.
        let texels = [8u8, 41, 74, 82, 115, 131];
        let shown = [6u8, 31, 55, 61, 86, 98];
        let mut image = Image {
            width: 320,
            height: 240,
            rgba: vec![0; 320 * 240 * 4],
        };
        for (x, texel) in texels.iter().enumerate() {
            image.rgba[x * 4..x * 4 + 4].copy_from_slice(&[*texel, *texel, *texel, 255]);
        }
        let mut framebuffer = Framebuffer::new();
        framebuffer.draw_background(&image, [0, 0], [191; 3]);
        for (x, value) in shown.iter().enumerate() {
            assert_eq!(
                framebuffer_pixel(&framebuffer, x, 0),
                [*value, *value, *value, 255],
                "texel {}",
                texels[x]
            );
        }
    }

    /// Draw a one-texel indexed sprite of grey `texel` at colour `scale` over a
    /// grey `destination` and read the pixel back.
    fn scaled_texel(texel: u8, scale: u8, destination: u8, blend: SpriteBlend) -> u8 {
        let texture = indexed_texture(vec![1; 4], &[[0; 4], [texel, texel, texel, 255]]);
        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&solid_image(
            320,
            240,
            [destination, destination, destination, 255],
        ));
        framebuffer.draw_indexed_sprite_full(
            &texture,
            [0, 0, 1, 1],
            [0, 0, 1, 1],
            0,
            scale,
            Tint::White,
            blend,
            [false; 2],
        );
        framebuffer_pixel(&framebuffer, 0, 0)[0]
    }

    #[test]
    fn scaled_sprite_colour_rounds_like_the_reference() {
        // The RE1 RESULT plates fading in: the reference's GL modulate rounds
        // texel x colour, where truncating left them a level dark.
        assert_eq!(scaled_texel(41, 128, 0, SpriteBlend::Opaque), 21);
        assert_eq!(scaled_texel(8, 144, 0, SpriteBlend::Opaque), 5);
        // Full colour is exact either way.
        assert_eq!(scaled_texel(131, 255, 0, SpriteBlend::Opaque), 131);
    }

    #[test]
    fn an_rgba_page_fades_like_the_indexed_page_it_replaces() {
        for (texel, scale) in [(41u8, 128u8), (8, 144), (131, 255), (200, 37)] {
            let mut framebuffer = Framebuffer::new();
            framebuffer.draw_page_sprite_scaled(
                &Artwork::Rgba(solid_image(1, 1, [texel, texel, texel, 255])),
                [0, 0, 1, 1],
                [0, 0, 1, 1],
                0,
                scale,
                Tint::White,
                SpriteBlend::Opaque,
            );
            assert_eq!(
                framebuffer_pixel(&framebuffer, 0, 0)[0],
                scaled_texel(texel, scale, 0, SpriteBlend::Opaque),
                "texel {texel} at {scale}"
            );
        }
    }

    #[test]
    fn half_variant_rounds_each_blend_term_like_the_reference() {
        // The RE1 epilogue caption fading in over its backdrop at colour 144:
        // the reference rounds `source * 127/255` and `destination * 128/255`
        // separately. The old single `(s * 127 + d * 129) / 256` showed each
        // of these a level bright.
        for (texel, destination, shown) in [(8, 8, 6), (8, 74, 39), (41, 24, 23), (24, 148, 81)] {
            assert_eq!(
                scaled_texel(texel, 144, destination, SpriteBlend::HalfVariant),
                shown,
                "texel {texel} over {destination}"
            );
        }
    }

    #[test]
    fn an_alpha_sprite_goes_over_the_frame_at_its_weight() {
        // RE 2's prologue at its full colour (0x60 of 0x80, an alpha of
        // 191): a quarter of what is under the picture stays.
        assert_eq!(scaled_texel(200, 255, 40, SpriteBlend::Alpha(191)), 160);
        assert_eq!(scaled_texel(200, 255, 40, SpriteBlend::Alpha(0)), 40);
        assert_eq!(scaled_texel(200, 255, 40, SpriteBlend::Alpha(255)), 200);
        assert_eq!(scaled_texel(0, 255, 40, SpriteBlend::Alpha(191)), 10);
        // A transparent texel leaves the frame as it was.
        let clear = indexed_texture(vec![0; 4], &[[0; 4]]);
        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&solid_image(320, 240, [40, 40, 40, 255]));
        framebuffer.draw_page_sprite_scaled(
            &Artwork::Indexed(clear),
            [0, 0, 2, 2],
            [0, 0, 2, 2],
            0,
            255,
            Tint::White,
            SpriteBlend::Alpha(191),
        );
        assert_eq!(framebuffer_pixel(&framebuffer, 0, 0)[0], 40);
    }

    #[test]
    fn a_scaled_alpha_sprite_is_the_mean_of_its_device_pixels() {
        // Two texels across three pixels, as the original's 640 x 480 frame
        // samples them at six device pixels' centres: the first three read
        // the left texel, so the middle pixel is half of each.
        let texture = indexed_texture(
            vec![1, 2, 1, 2],
            &[[0; 4], [0, 0, 0, 255], [200, 200, 200, 255]],
        );
        let draw = |alpha: u8| {
            let mut framebuffer = Framebuffer::new();
            framebuffer.blit(&solid_image(320, 240, [40, 40, 40, 255]));
            framebuffer.draw_page_sprite_scaled(
                &Artwork::Indexed(texture.clone()),
                [0, 0, 2, 2],
                [10, 10, 3, 3],
                0,
                255,
                Tint::White,
                SpriteBlend::Alpha(alpha),
            );
            [9, 10, 11, 12, 13].map(|x| framebuffer_pixel(&framebuffer, x, 11)[0])
        };
        assert_eq!(draw(255), [40, 0, 100, 200, 40]);
        // Each device pixel is blended, then the four are averaged.
        assert_eq!(draw(191), [40, 10, 85, 160, 40]);

        // A rectangle far off the frame, as wide as a rectangle can be,
        // still samples within the page.
        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&solid_image(320, 240, [40, 40, 40, 255]));
        framebuffer.draw_page_sprite_scaled(
            &Artwork::Indexed(texture.clone()),
            [0, 0, 2, 2],
            [-2_000_000_000, 0, i32::MAX, 240],
            0,
            255,
            Tint::White,
            SpriteBlend::Alpha(255),
        );
        assert_eq!(framebuffer_pixel(&framebuffer, 0, 0)[0], 200);
        framebuffer.draw_page_sprite_scaled(
            &Artwork::Indexed(texture),
            [i32::MAX - 1, 0, i32::MAX, 2],
            [-2_000_000_000, 0, i32::MAX, 240],
            0,
            255,
            Tint::White,
            SpriteBlend::Alpha(255),
        );
        assert_eq!(
            framebuffer_pixel(&framebuffer, 0, 0)[0],
            200,
            "off the page"
        );
    }

    #[test]
    fn sprite_blend_and_mirror_flags_change_the_pixels() {
        let texture = indexed_texture(
            vec![1, 2],
            &[[0, 0, 0, 0], [200, 40, 40, 255], [40, 200, 40, 255]],
        );
        // A 2x1 source drawn into a 2x1 destination.
        assert_eq!(texture.width, 2);
        assert_eq!(texture.height, 2);

        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&solid_image(320, 240, [100, 100, 100, 255]));
        let mut sprites = vec![
            SpriteDraw::indexed(&texture, [0, 0, 2, 1], [0, 0, 2, 1], 0, 2, Tint::White)
                .with_mirror([true, false]),
        ];
        framebuffer.draw_sprites(&mut sprites);
        assert_eq!(framebuffer_pixel(&framebuffer, 0, 0), [40, 200, 40, 255]);
        assert_eq!(framebuffer_pixel(&framebuffer, 1, 0), [200, 40, 40, 255]);

        // A half blend mixes with the grey destination.
        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&solid_image(320, 240, [100, 100, 100, 255]));
        let mut sprites = vec![
            SpriteDraw::indexed(&texture, [0, 0, 1, 1], [0, 0, 1, 1], 0, 2, Tint::White)
                .with_blend(SpriteBlend::Half),
        ];
        framebuffer.draw_sprites(&mut sprites);
        assert_eq!(framebuffer_pixel(&framebuffer, 0, 0), [150, 70, 70, 255]);

        // A black-alpha blend mixes the destination towards zero.
        let mut framebuffer = Framebuffer::new();
        framebuffer.blit(&solid_image(320, 240, [200, 200, 200, 255]));
        let mut sprites = vec![
            SpriteDraw::indexed(&texture, [0, 0, 1, 1], [0, 0, 1, 1], 0, 2, Tint::White)
                .with_blend(SpriteBlend::BlackAlpha(128)),
        ];
        framebuffer.draw_sprites(&mut sprites);
        assert_eq!(framebuffer_pixel(&framebuffer, 0, 0), [99, 99, 99, 255]);
    }

    #[test]
    fn fade_to_color_blends_towards_white_or_black() {
        use crate::transition::FadeColor;

        let mut frame = Framebuffer::new();
        frame.fill_rect([0, 0, 2, 1], [100, 50, 200, 255]);

        // Alpha 0 leaves the frame untouched.
        frame.fade_to_color(FadeColor::White, 0);
        assert_eq!(&frame.rgba[..4], &[100, 50, 200, 255]);

        // A mid white blends each channel towards 255.
        frame.fade_to_color(FadeColor::White, 128);
        assert_eq!(&frame.rgba[..4], &[177, 152, 227, 255]);

        // Full alpha paints the overlay colour and preserves alpha.
        frame.fade_to_color(FadeColor::White, 255);
        assert_eq!(&frame.rgba[..4], &[255, 255, 255, 255]);

        frame.fade_to_color(FadeColor::Black, 128);
        assert_eq!(&frame.rgba[..4], &[127, 127, 127, 255]);
        frame.fade_to_color(FadeColor::Black, 255);
        assert_eq!(&frame.rgba[..4], &[0, 0, 0, 255]);

        // The overlay helper maps `None` to no draw.
        let mut clear = Framebuffer::new();
        clear.fill_rect([0, 0, 1, 1], [1, 2, 3, 255]);
        clear.fade_overlay(None);
        assert_eq!(&clear.rgba[..4], &[1, 2, 3, 255]);
        clear.fade_overlay(Some((FadeColor::White, 255)));
        assert_eq!(&clear.rgba[..4], &[255, 255, 255, 255]);
    }

    /// `System_trans`'s tile in each type of `Sce_fade_set`, over one pixel.
    /// Room 501's flare is type 3 at level 32, which adds 8 to the original's
    /// frames (`s5_leon_501_flare`, tick 728).
    #[test]
    fn an_re2_scripts_fade_blends_by_its_type_and_mask() {
        let drawn = |kind, mask, level: i16| {
            let mut fade = crate::transition::Fade::inactive();
            fade.set_scripted(kind, mask, 0);
            fade.set_state(level << 7);
            let overlay = fade.overlay().unwrap();
            let mut frame = Framebuffer::new();
            frame.fill_rect([0, 0, 1, 1], [100, 200, 40, 255]);
            frame.fade_to_color(overlay.color, overlay.alpha);
            [frame.rgba[0], frame.rgba[1], frame.rgba[2], frame.rgba[3]]
        };
        assert_eq!(drawn(3, 7, 32), [108, 208, 48, 255], "a quarter added");
        assert_eq!(drawn(1, 7, 32), [132, 232, 72, 255], "added whole");
        assert_eq!(drawn(1, 7, 255), [255; 4]);
        assert_eq!(drawn(0, 7, 200), [150, 200, 120, 255], "half and half");
        assert_eq!(drawn(0, 7, 0), [100, 200, 40, 255], "no tile at level 0");
        assert_eq!(drawn(2, 7, 128), [50, 100, 20, 255], "black");
        assert_eq!(drawn(2, 7, 255), [0, 0, 0, 255]);
        assert_eq!(drawn(6, 7, 128), [50, 100, 20, 255], "the type is `& 3`");
        assert_eq!(drawn(1, 4, 32), [132, 200, 40, 255], "red alone");
        assert_eq!(drawn(1, 1, 32), [100, 200, 72, 255], "blue alone");
        assert_eq!(drawn(2, 3, 128), [100, 200, 40, 255], "no red, no veil");
    }
}
