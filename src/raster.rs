//! The reference's 3D triangle pipeline, reproduced step for step.
//!
//! The reference draws every model triangle through one GL 3.3 shader pair
//! (`MarniDX_GL.cpp`: `DrawTriangles3D`) and the oracle runs it on Mesa's
//! llvmpipe. Which pixels a triangle covers, which texel each pixel samples
//! and how its colour rounds all fall out of llvmpipe's arithmetic, so this
//! module follows it operation by operation in 32-bit floats:
//!
//! * the vertex shader's ortho matrix and its perspective premultiply by `w`,
//!   then the draw module's `1/w` divide and viewport transform;
//! * triangle setup: positions snapped to 1/256 pixel, fixed-point edge
//!   functions with GL's bottom-left fill rule on a Y-down framebuffer, and
//!   plane coefficients for every attribute at the framebuffer origin;
//! * per-pixel plane evaluation with fused multiply-adds and the perspective
//!   divide by the interpolated `1/w`.
//!
//! Sampling, the depth test and blending stay with the caller, which gets one
//! [`Fragment`] per covered pixel in the triangle.

/// One vertex as the reference hands it to `DrawTriangles3D`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlVertex {
    /// Game-space screen position (320x240, Y down).
    pub x: f32,
    pub y: f32,
    /// Normalised depth in `[0, 1]` (`TmdDepthNdc`).
    pub depth: f32,
    /// View-space Z, the perspective divisor.
    pub w: f32,
    /// Normalised texture coordinates.
    pub u: f32,
    pub v: f32,
    /// Vertex colour, multiplied into the texel.
    pub color: [f32; 4],
}

/// One covered pixel with its interpolated attributes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fragment {
    pub x: usize,
    pub y: usize,
    /// Window depth converted to the 24-bit depth buffer's integer scale.
    pub depth: u32,
    pub u: f32,
    pub v: f32,
    pub color: [f32; 4],
}

/// The largest 24-bit depth value, the cleared depth buffer.
pub const DEPTH_CLEAR: u32 = 0x00FF_FFFF;

/// Subpixel precision of llvmpipe's rasteriser (`FIXED_ORDER`).
const FIXED_ORDER: u32 = 8;
const FIXED_ONE: f32 = (1 << FIXED_ORDER) as f32;

/// A post-viewport vertex: window position, window depth, `1/w` and the
/// perspective-premultiplied attributes (`u, v, r, g, b, a`, each times `1/w`).
#[derive(Clone, Copy)]
struct SetupVertex {
    position: [f32; 4],
    attributes: [f32; 6],
}

/// A vertex as the draw module holds it: the clip-space position, the
/// window position (`x, y, z, 1/w`) and the raw shader outputs.
#[derive(Clone, Copy)]
struct DrawVertex {
    clip: [f32; 4],
    window: [f32; 4],
    outputs: [f32; 6],
}

impl DrawVertex {
    /// The setup stage's view: attributes premultiplied by `1/w`.
    fn setup(&self) -> SetupVertex {
        SetupVertex {
            position: self.window,
            attributes: self.outputs.map(|value| value * self.window[3]),
        }
    }

    /// The JIT cliptest's outcode: bit `n` selects `draw->plane[n]`.
    fn clipmask(&self) -> u32 {
        let [x, y, z, w] = self.clip;
        u32::from(x > w)
            | u32::from(0.0 > x + w) << 1
            | u32::from(y > w) << 2
            | u32::from(0.0 > y + w) << 3
            | u32::from(0.0 > z + w) << 4
            | u32::from(z > w) << 5
    }
}

/// `draw->plane[0..6]`, the view volume.
const PLANES: [[f32; 4]; 6] = [
    [-1.0, 0.0, 0.0, 1.0],
    [1.0, 0.0, 0.0, 1.0],
    [0.0, -1.0, 0.0, 1.0],
    [0.0, 1.0, 0.0, 1.0],
    [0.0, 0.0, 1.0, 1.0],
    [0.0, 0.0, -1.0, 1.0],
];

/// The vertex shader and the draw module's viewport stage for a
/// `width` x `height` target.
fn transform(vertex: &GlVertex, width: u32, height: u32) -> DrawVertex {
    // `uMVP`: a Y-down ortho mapping game pixels onto clip space.
    let scale_x = 2.0f32 / width as f32;
    let scale_y = -2.0f32 / height as f32;
    let clip_x = vertex.x * scale_x + -1.0;
    let clip_y = vertex.y * scale_y + 1.0;
    let clip_z = vertex.depth * 2.0 - 1.0;
    // `uPersp`: premultiply by w (clamped like the shader) so the divide
    // restores the same position while the attributes interpolate in 1/w.
    let w = vertex.w.max(1e-4);
    let (clip_x, clip_y, clip_z) = (clip_x * w, clip_y * w, clip_z * w);
    let one_over_w = 1.0 / w;
    let half_width = width as f32 * 0.5;
    let half_height = height as f32 * 0.5;
    // The window-system framebuffer is Y_0_TOP, so the state tracker flips
    // the viewport's Y scale.
    let window = [
        (clip_x * one_over_w).mul_add(half_width, half_width),
        (clip_y * one_over_w).mul_add(-half_height, half_height),
        (clip_z * one_over_w).mul_add(0.5, 0.5),
        one_over_w,
    ];
    DrawVertex {
        clip: [clip_x, clip_y, clip_z, w],
        window,
        outputs: [
            vertex.u,
            vertex.v,
            vertex.color[0],
            vertex.color[1],
            vertex.color[2],
            vertex.color[3],
        ],
    }
}

/// `draw_pipe_clip.c`'s `interp`: the vertex at `t` from `out` towards
/// `in_`, its window position rederived through the C viewport transform.
fn interpolate(t: f32, out: &DrawVertex, in_: &DrawVertex, width: u32, height: u32) -> DrawVertex {
    let lerp = |out: f32, in_: f32| out + t * (in_ - out);
    let clip: [f32; 4] = std::array::from_fn(|index| lerp(out.clip[index], in_.clip[index]));
    let outputs = std::array::from_fn(|index| lerp(out.outputs[index], in_.outputs[index]));
    let half_width = width as f32 * 0.5;
    let half_height = height as f32 * 0.5;
    let scale = [half_width, -half_height, 0.5];
    let translate = [half_width, half_height, 0.5];
    let oow = 1.0 / clip[3];
    let window = [
        clip[0] * oow * scale[0] + translate[0],
        clip[1] * oow * scale[1] + translate[1],
        clip[2] * oow * scale[2] + translate[2],
        oow,
    ];
    DrawVertex {
        clip,
        window,
        outputs,
    }
}

/// `dot4` against one clip plane, summed left to right.
fn plane_distance(vertex: &DrawVertex, plane: &[f32; 4]) -> f32 {
    vertex.clip[0] * plane[0]
        + vertex.clip[1] * plane[1]
        + vertex.clip[2] * plane[2]
        + vertex.clip[3] * plane[3]
}

/// `do_clip_tri`: clip against every plane in `clipmask`, then fan the
/// polygon into triangles in GL's provoking-vertex-last order.
fn clip_triangle(
    vertices: [DrawVertex; 3],
    mut clipmask: u32,
    width: u32,
    height: u32,
    mut emit: impl FnMut([SetupVertex; 3]),
) {
    let mut polygon: Vec<DrawVertex> = vertices.to_vec();
    while clipmask != 0 && polygon.len() >= 3 {
        let plane = &PLANES[clipmask.trailing_zeros() as usize];
        clipmask &= clipmask - 1;
        let mut previous = polygon[0];
        let mut previous_distance = plane_distance(&previous, plane);
        if !previous_distance.is_finite() {
            return;
        }
        let mut output = Vec::with_capacity(polygon.len() + 1);
        for index in 1..=polygon.len() {
            let vertex = polygon[index % polygon.len()];
            let distance = plane_distance(&vertex, plane);
            if !distance.is_finite() {
                return;
            }
            let different_sign = if previous_distance >= 0.0 {
                output.push(previous);
                distance < 0.0
            } else {
                // `!(dp < 0)`; both distances are finite here.
                distance >= 0.0
            };
            if different_sign {
                let denominator = distance - previous_distance;
                let new_vertex = if distance < 0.0 {
                    if -distance < previous_distance {
                        interpolate(distance / denominator, &vertex, &previous, width, height)
                    } else {
                        interpolate(
                            -previous_distance / denominator,
                            &previous,
                            &vertex,
                            width,
                            height,
                        )
                    }
                } else if -previous_distance < distance {
                    interpolate(
                        -previous_distance / denominator,
                        &previous,
                        &vertex,
                        width,
                        height,
                    )
                } else {
                    interpolate(distance / denominator, &vertex, &previous, width, height)
                };
                output.push(new_vertex);
            }
            previous = vertex;
            previous_distance = distance;
        }
        polygon = output;
    }
    for index in 2..polygon.len() {
        emit([
            polygon[index - 1].setup(),
            polygon[index].setup(),
            polygon[0].setup(),
        ]);
    }
}

/// `subpixel_snap` after the half-pixel offset: SSE's `cvtps2dq` rounds to
/// nearest even.
fn snap(coordinate: f32) -> i32 {
    ((coordinate - 0.5) * FIXED_ONE).round_ties_even() as i32
}

/// The plane coefficients `(a0, dadx, dady)` of one attribute, computed like
/// `calc_coef4` against the triangle's origin terms.
#[derive(Clone, Copy)]
struct Plane {
    a0: f32,
    dadx: f32,
    dady: f32,
}

impl Plane {
    /// The attribute at pixel `(x, y)` (`interp_attrib_linear`: two fused
    /// multiply-adds from the origin value).
    #[inline(always)]
    fn at(self, x: f32, y: f32) -> f32 {
        self.dady.mul_add(y, self.dadx.mul_add(x, self.a0))
    }
}

struct Gradients {
    x0_center: f32,
    y0_center: f32,
    dx01_ooa: f32,
    dy01_ooa: f32,
    dx20_ooa: f32,
    dy20_ooa: f32,
}

impl Gradients {
    fn new(v0: [f32; 4], v1: [f32; 4], v2: [f32; 4]) -> Self {
        let dx01 = v0[0] - v1[0];
        let dy01 = v0[1] - v1[1];
        let dx20 = v2[0] - v0[0];
        let dy20 = v2[1] - v0[1];
        let e = dx01 * dy20;
        let f = dy01 * dx20;
        let ooa = 1.0 / (e - f);
        Self {
            x0_center: v0[0] - 0.5,
            y0_center: v0[1] - 0.5,
            dx01_ooa: dx01 * ooa,
            dy01_ooa: dy01 * ooa,
            dx20_ooa: dx20 * ooa,
            dy20_ooa: dy20 * ooa,
        }
    }

    fn plane(&self, a0: f32, a1: f32, a2: f32) -> Plane {
        let da01 = a0 - a1;
        let da20 = a2 - a0;
        let dadx = da01 * self.dy20_ooa - da20 * self.dy01_ooa;
        let dady = da20 * self.dx01_ooa - da01 * self.dx20_ooa;
        let origin = dadx * self.x0_center + dady * self.y0_center;
        Plane {
            a0: a0 - origin,
            dadx,
            dady,
        }
    }
}

/// One fixed-point half-edge function, `c - dcdx * X + dcdy * Y > 0` inside.
struct Edge {
    c: i64,
    dcdx: i64,
    dcdy: i64,
}

impl Edge {
    fn new(from: [i32; 2], to: [i32; 2]) -> Self {
        let dcdx = i64::from(from[1]) - i64::from(to[1]);
        let dcdy = i64::from(from[0]) - i64::from(to[0]);
        let mut c = dcdx * i64::from(from[0]) - dcdy * i64::from(from[1]);
        // The bottom-left fill convention (`bottom_edge_rule`): left edges and
        // horizontal edges running right to left own their samples.
        if dcdx < 0 || (dcdx == 0 && dcdy < 0) {
            c += 1;
        }
        Self { c, dcdx, dcdy }
    }

    #[inline(always)]
    fn inside(&self, x: i64, y: i64) -> bool {
        self.c - self.dcdx * (x << FIXED_ORDER) + self.dcdy * (y << FIXED_ORDER) > 0
    }

    /// The pixels of row `y` inside the edge, `lo..=hi` ([`Edge::inside`]
    /// solved for x): `c + dcdy * Y - dcdx * X > 0` is linear in x.
    #[inline(always)]
    fn span(&self, y: i64) -> (i64, i64) {
        let k = self.c + self.dcdy * (y << FIXED_ORDER);
        let d = self.dcdx << FIXED_ORDER;
        match d.signum() {
            0 if k > 0 => (i64::MIN, i64::MAX),
            0 => (i64::MAX, i64::MIN),
            // `d * x < k`.
            1 => (i64::MIN, (k - 1).div_euclid(d)),
            // `-d * x > -k`.
            _ => ((-k).div_euclid(-d) + 1, i64::MAX),
        }
    }
}

/// Rasterize one triangle into a `width` x `height` target, calling
/// `fragment` once per covered pixel.
pub fn draw_triangle(
    vertices: &[GlVertex; 3],
    width: u32,
    height: u32,
    fragment: impl FnMut(Fragment),
) {
    draw_triangle_depth(vertices, width, height, false, fragment);
}

/// [`draw_triangle`], with each pixel's depth from its own view Z when
/// `view_depth` is set: `TmdDepthNdc` of the perspective-correct `w` in
/// place of the vertex depths' plane. That is the depth a GPU writes from a
/// perspective-interpolated view Z, which stays right at the corners a near
/// clip makes; RE2's lit models draw this way (`clip_triangle_near`).
pub fn draw_triangle_depth(
    vertices: &[GlVertex; 3],
    width: u32,
    height: u32,
    view_depth: bool,
    fragment: impl FnMut(Fragment),
) {
    draw::<true>(vertices, width, height, view_depth, fragment);
}

/// [`draw_triangle`] for a fragment that reads only `u` and `v`: its
/// `depth` and `color` are left 0.
pub fn draw_triangle_uv(
    vertices: &[GlVertex; 3],
    width: u32,
    height: u32,
    fragment: impl FnMut(Fragment),
) {
    draw::<false>(vertices, width, height, false, fragment);
}

/// [`draw_triangle_depth`], interpolating the depth and colour only when
/// `FULL`.
fn draw<const FULL: bool>(
    vertices: &[GlVertex; 3],
    width: u32,
    height: u32,
    view_depth: bool,
    mut fragment: impl FnMut(Fragment),
) {
    let transformed = vertices
        .each_ref()
        .map(|vertex| transform(vertex, width, height));
    let masks = transformed.map(|vertex| vertex.clipmask());
    let clipmask = masks[0] | masks[1] | masks[2];
    if clipmask == 0 {
        rasterize::<FULL>(
            transformed.map(|vertex| vertex.setup()),
            width,
            height,
            view_depth,
            &mut fragment,
        );
    } else if masks[0] & masks[1] & masks[2] == 0 {
        clip_triangle(transformed, clipmask, width, height, |setup| {
            rasterize::<FULL>(setup, width, height, view_depth, &mut fragment);
        });
    }
}

#[cfg(test)]
thread_local! {
    /// Walk each row's whole bounding box and test every pixel against the
    /// edges, the reference the row spans are checked against.
    static PER_PIXEL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Triangle setup and rasterisation of one post-clip triangle.
///
/// Its planes are fused multiply-adds, as llvmpipe's are: on a CPU with FMA
/// it runs through a copy compiled for it, so they are single instructions
/// rather than calls to `fmaf`. A fused multiply-add rounds once either way,
/// so both copies give the same bits.
fn rasterize<const FULL: bool>(
    setup: [SetupVertex; 3],
    width: u32,
    height: u32,
    view_depth: bool,
    fragment: &mut impl FnMut(Fragment),
) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("fma") {
        // SAFETY: the CPU has FMA.
        unsafe { rasterize_fma::<FULL>(setup, width, height, view_depth, fragment) };
        return;
    }
    rasterize_planes::<FULL>(setup, width, height, view_depth, fragment);
}

/// [`rasterize_planes`] compiled for FMA.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "fma")]
unsafe fn rasterize_fma<const FULL: bool>(
    setup: [SetupVertex; 3],
    width: u32,
    height: u32,
    view_depth: bool,
    fragment: &mut impl FnMut(Fragment),
) {
    rasterize_planes::<FULL>(setup, width, height, view_depth, fragment);
}

#[inline(always)]
fn rasterize_planes<const FULL: bool>(
    mut setup: [SetupVertex; 3],
    width: u32,
    height: u32,
    view_depth: bool,
    fragment: &mut impl FnMut(Fragment),
) {
    if setup
        .iter()
        .any(|vertex| vertex.position.iter().any(|value| !value.is_finite()))
    {
        return;
    }
    let mut fixed = setup.map(|vertex| [snap(vertex.position[0]), snap(vertex.position[1])]);
    let area = (i64::from(fixed[0][0]) - i64::from(fixed[1][0]))
        * (i64::from(fixed[2][1]) - i64::from(fixed[0][1]))
        - (i64::from(fixed[2][0]) - i64::from(fixed[0][0]))
            * (i64::from(fixed[0][1]) - i64::from(fixed[1][1]));
    if area == 0 {
        return;
    }
    if area < 0 {
        // `triangle_both` rotates a clockwise triangle to counter-clockwise by
        // swapping its first two vertices (the provoking vertex is the last).
        setup.swap(0, 1);
        fixed.swap(0, 1);
    }

    let gradients = Gradients::new(setup[0].position, setup[1].position, setup[2].position);
    let position_plane = |index: usize| {
        gradients.plane(
            setup[0].position[index],
            setup[1].position[index],
            setup[2].position[index],
        )
    };
    let depth_plane = position_plane(2);
    let w_plane = position_plane(3);
    let attribute_planes: [Plane; 6] = std::array::from_fn(|index| {
        gradients.plane(
            setup[0].attributes[index],
            setup[1].attributes[index],
            setup[2].attributes[index],
        )
    });

    let edges = [
        Edge::new(fixed[0], fixed[1]),
        Edge::new(fixed[1], fixed[2]),
        Edge::new(fixed[2], fixed[0]),
    ];

    // The bounding box in whole pixels (`do_triangle_ccw`, bottom-left rule).
    let min_x = fixed.iter().map(|p| p[0]).min().unwrap_or(0) >> FIXED_ORDER;
    let max_x = (fixed.iter().map(|p| p[0]).max().unwrap_or(0) - 1) >> FIXED_ORDER;
    let min_y = (fixed.iter().map(|p| p[1]).min().unwrap_or(0) + 1) >> FIXED_ORDER;
    let max_y = fixed.iter().map(|p| p[1]).max().unwrap_or(0) >> FIXED_ORDER;
    let min_x = i64::from(min_x).max(0);
    let min_y = i64::from(min_y).max(0);
    let max_x = i64::from(max_x).min(i64::from(width) - 1);
    let max_y = i64::from(max_y).min(i64::from(height) - 1);

    // A flat `w` (a sprite's) is the same at every pixel: its plane is its
    // origin value exactly, so `1 / w` is worked out once.
    let flat_recip = (w_plane.dadx == 0.0 && w_plane.dady == 0.0).then_some(1.0 / w_plane.a0);
    for y in min_y..=max_y {
        let (lo, hi) = edges.iter().fold((min_x, max_x), |(lo, hi), edge| {
            let (from, to) = edge.span(y);
            (lo.max(from), hi.min(to))
        });
        #[cfg(test)]
        let (lo, hi) = if PER_PIXEL.get() {
            (min_x, max_x)
        } else {
            (lo, hi)
        };
        for x in lo..=hi {
            #[cfg(test)]
            if PER_PIXEL.get() && !edges.iter().all(|edge| edge.inside(x, y)) {
                continue;
            }
            debug_assert!(edges.iter().all(|edge| edge.inside(x, y)));
            let (fx, fy) = (x as f32, y as f32);
            let recip = flat_recip.unwrap_or_else(|| 1.0 / w_plane.at(fx, fy));
            let value = |index: usize| attribute_planes[index].at(fx, fy) * recip;
            let (depth, color) = if FULL {
                let depth = if view_depth {
                    crate::render::depth_ndc(recip)
                } else {
                    depth_plane.at(fx, fy).clamp(0.0, 1.0)
                };
                (
                    (depth * DEPTH_CLEAR as f32).round_ties_even() as u32,
                    [value(2), value(3), value(4), value(5)],
                )
            } else {
                (0, [0.0; 4])
            };
            fragment(Fragment {
                x: x as usize,
                y: y as usize,
                depth,
                u: value(0),
                v: value(1),
                color,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vertex(x: f32, y: f32) -> GlVertex {
        GlVertex {
            x,
            y,
            depth: 0.5,
            w: 1000.0,
            u: x / 320.0,
            v: y / 240.0,
            color: [1.0; 4],
        }
    }

    fn covered(vertices: [GlVertex; 3]) -> Vec<(usize, usize)> {
        let mut pixels = Vec::new();
        draw_triangle(&vertices, 320, 240, |fragment| {
            pixels.push((fragment.x, fragment.y))
        });
        pixels.sort_unstable();
        pixels
    }

    /// With `view_depth` a pixel's depth is `TmdDepthNdc` of its
    /// perspective-correct view Z, not the vertex depths' screen-linear
    /// plane: halfway across on screen from Z 130 to Z 390, the surface is at
    /// Z 195 (1/Z is linear on screen), where the plane gives 260's depth.
    #[test]
    fn view_depth_takes_each_pixels_depth_from_its_own_view_z() {
        let corner = |x: f32, y: f32, w: f32| GlVertex {
            depth: crate::render::depth_ndc(w),
            w,
            ..vertex(x, y)
        };
        let vertices = [
            corner(0.0, 0.0, 130.0),
            corner(200.0, 0.0, 390.0),
            corner(0.0, 200.0, 130.0),
        ];
        let at = |view_depth: bool| {
            let mut depth = None;
            draw_triangle_depth(&vertices, 320, 240, view_depth, |fragment| {
                if (fragment.x, fragment.y) == (100, 0) {
                    depth = Some(fragment.depth);
                }
            });
            depth.expect("pixel (100, 0) is covered")
        };
        let scaled = |z: f32| (crate::render::depth_ndc(z) * DEPTH_CLEAR as f32).round() as i64;
        // Pixel centre 100.5 of 200: 1/Z = 1/130 + 0.5025 * (1/390 - 1/130).
        let surface = 1.0 / (1.0 / 130.0 + 0.5025 * (1.0 / 390.0 - 1.0 / 130.0));
        assert!((i64::from(at(true)) - scaled(surface)).abs() <= 2);
        assert!((i64::from(at(false)) - scaled(130.0 + 0.5025 * 260.0)).abs() <= 2);
    }

    #[test]
    fn an_edges_span_is_the_pixels_inside_it() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 20_000) as i32 - 10_000
        };
        for _ in 0..2000 {
            let edge = Edge::new([next(), next()], [next(), next()]);
            for y in -40..40 {
                let (lo, hi) = edge.span(y);
                for x in -40..40 {
                    assert_eq!(edge.inside(x, y), (lo..=hi).contains(&x), "({x}, {y})");
                }
            }
        }
    }

    #[test]
    fn the_row_spans_cover_what_the_per_pixel_test_does() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move |range: f32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f32 / (1u64 << 53) as f32 * 2.0 * range - range
        };
        let fragments = |vertices: &[GlVertex; 3], per_pixel: bool| {
            PER_PIXEL.set(per_pixel);
            let mut out = Vec::new();
            draw_triangle_depth(vertices, 160, 120, false, |f| {
                out.push((
                    f.x,
                    f.y,
                    f.depth,
                    f.u.to_bits(),
                    f.v.to_bits(),
                    f.color.map(f32::to_bits),
                ));
            });
            PER_PIXEL.set(false);
            out
        };
        let mut drawn = 0;
        for case in 0..3000 {
            // Small, large, off-screen and behind-the-eye corners, so the
            // clipper's pieces are walked too.
            let range = [40.0, 200.0, 2000.0][case % 3];
            let vertices = std::array::from_fn(|_| GlVertex {
                x: 80.0 + next(range),
                y: 60.0 + next(range),
                depth: 0.5 + next(0.5),
                w: if case % 7 == 0 {
                    next(500.0)
                } else {
                    1.0 + next(0.5).abs() * 500.0
                },
                u: next(1.0),
                v: next(1.0),
                color: [0.5 + next(0.5), 1.0, 0.25, 1.0],
            });
            let spans = fragments(&vertices, false);
            assert_eq!(spans, fragments(&vertices, true), "case {case}");
            drawn += spans.len();
        }
        assert!(drawn > 100_000, "{drawn}");
    }

    #[test]
    fn covers_pixel_centres_inside_the_triangle_either_winding() {
        let clockwise = covered([vertex(0.0, 0.0), vertex(4.0, 0.0), vertex(0.0, 4.0)]);
        let counter = covered([vertex(0.0, 0.0), vertex(0.0, 4.0), vertex(4.0, 0.0)]);
        assert_eq!(clockwise, counter);
        // Centres strictly inside x + y < 4, plus the owned diagonal samples.
        assert!(clockwise.contains(&(0, 0)));
        assert!(clockwise.contains(&(2, 0)));
        assert!(!clockwise.contains(&(3, 3)));
        assert!(!clockwise.is_empty());
    }

    #[test]
    fn a_shared_edge_assigns_each_sample_to_exactly_one_triangle() {
        // A quad split along its diagonal through pixel centres.
        let a = covered([vertex(0.5, 0.5), vertex(8.5, 0.5), vertex(8.5, 8.5)]);
        let b = covered([vertex(0.5, 0.5), vertex(8.5, 8.5), vertex(0.5, 8.5)]);
        for pixel in &a {
            assert!(!b.contains(pixel), "{pixel:?} drawn twice");
        }
        assert_eq!(a.len() + b.len(), 64);
    }

    #[test]
    fn attributes_interpolate_to_their_vertex_values() {
        let mut seen = None;
        let vertices = [vertex(0.0, 0.0), vertex(16.0, 0.0), vertex(0.0, 16.0)];
        draw_triangle(&vertices, 320, 240, |fragment| {
            if fragment.x == 2 && fragment.y == 3 {
                seen = Some(fragment);
            }
        });
        let fragment = seen.expect("pixel (2, 3) is inside");
        assert!((fragment.u - 2.5 / 320.0).abs() < 1e-6);
        assert!((fragment.v - 3.5 / 240.0).abs() < 1e-6);
        assert!((fragment.color[0] - 1.0).abs() < 1e-6);
    }
}
