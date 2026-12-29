#version 450
// An RE 2 scene's model texels, as `Framebuffer::rasterize` draws them: the
// Direct3D texture Marni makes of the page (`render::MarniSampling`),
// bilinear-filtered and wrapped, and Marni's blends. A triangle drawn
// `blended` (a semi-transparent packet, or a texture with transparent
// texels) is mixed by the texel's alpha (`D3DTBLEND_MODULATEALPHA`) through
// a premultiplied blend, or the source-colour one; any other is opaque.
// With an HD replacement (hires) the colour comes from its layer for the
// texel's CLUT row while the original texel still decides transparency and
// STP.

layout(location = 0) in vec2 in_uv;
layout(location = 1) in vec4 in_colour;
// sampling (0 flat, 1 nearest, 2 filtered) | character << 2 | blend << 3 |
// twin << 4 | mix << 5 (0 weighted, 1 add, 2 add a quarter, 3 source colour) |
// blended << 7 | half pixel << 8 | the packet's CLUT row << 16
layout(location = 2) flat in uint in_packed;
layout(location = 3) flat in uint in_rows;
layout(location = 4) flat in uint in_surface;

layout(location = 0) out vec4 out_colour;

layout(set = 2, binding = 0) uniform usampler2D indices;
// Alpha: 1 an STP entry, above a half an entry a blending packet blends
// (`scene::palette_rgba`).
layout(set = 2, binding = 1) uniform sampler2D palette;
// One layer per replaced CLUT row, each in its top-left corner.
layout(set = 2, binding = 2) uniform sampler2DArray hd;
// Per CLUT row: (layer + 1 or 0, original texels covered x, y, origin x) at
// x = 0 and (replacement width, height, origin y, 0) at x = 1.
layout(set = 2, binding = 3) uniform usampler2D hd_rows;

layout(std140, set = 3, binding = 0) uniform Material {
    // x = 1 when `hd` and `hd_rows` hold this page's replacements,
    // y = 1 in the source-colour pass
    vec4 params;
};

// `lerp_unorm8`: llvmpipe's 8-bit lerp in 16-bit lanes.
uvec4 lerp_unorm8(uint weight, uvec4 from, uvec4 to) {
    uvec4 product = (uvec4(weight) * ((to - from) & 0xFFFFu)) & 0xFFFFu;
    product = (product + 0x7Fu + ((product & 0x100u) >> 8)) & 0xFFFFu;
    return (from + (product >> 8)) & 0xFFu;
}

// Entry `index` of CLUT `row` and whether it is an STP one; black past the
// palette's rows.
vec4 palette_entry(int row, uint index) {
    if (row >= textureSize(palette, 0).y) {
        return vec4(0.0);
    }
    return texelFetch(palette, ivec2(int(index), row), 0);
}

// The CLUT row the page's `column` went through.
int strip_row(int column) {
    return int((in_rows >> (8u * uint(clamp(column / 128, 0, 3)))) & 0xFFu);
}

// `MarniSurface::colour`: the page's texel as its Direct3D texture holds it.
// Black is the transparent texel, but a character's STP black past entry 0.
// So are a character's columns past the page's (`render::marni_surface`).
uvec4 marni_texel(ivec2 at, out bool stp) {
    if (at.x >= textureSize(indices, 0).x) {
        stp = false;
        return uvec4(0u);
    }
    uint index = texelFetch(indices, at, 0).r;
    vec4 entry = palette_entry(strip_row(at.x), index);
    stp = entry.a > 0.9;
    uvec3 rgb = uvec3(roundEven(entry.rgb * 255.0));
    if (rgb == uvec3(0u)) {
        bool character = (in_packed & 4u) != 0u;
        return character && stp && index != 0u ? uvec4(8u, 0u, 0u, 255u) : uvec4(0u);
    }
    return uvec4(rgb, 255u);
}

// The HD texel over original texel position `source` for CLUT `row`, when
// the row has one.
bool replacement(vec2 source, int row, out vec3 rgb) {
    if (params.x < 0.5 || row >= textureSize(hd_rows, 0).y) {
        return false;
    }
    uvec4 place = texelFetch(hd_rows, ivec2(0, row), 0);
    if (place.x == 0u) {
        return false;
    }
    uvec4 size = texelFetch(hd_rows, ivec2(1, row), 0);
    ivec2 extent = ivec2(size.xy);
    vec2 origin = vec2(float(place.w), float(size.z));
    vec2 at = floor((source - origin) * vec2(extent) / vec2(place.yz));
    ivec2 coord = clamp(ivec2(at), ivec2(0), extent - 1);
    rgb = texelFetch(hd, ivec3(coord, int(place.x) - 1), 0).rgb * 255.0;
    return true;
}

// `texel` wrapped onto `0..size` (`D3DTADDRESS_WRAP`).
ivec2 wrap(ivec2 texel, ivec2 size) {
    return texel - size * ivec2(floor(vec2(texel) / vec2(size)));
}

void main() {
    uint mode = in_packed & 3u;
    bool packet_blend = (in_packed & 8u) != 0u;
    bool twin = (in_packed & 16u) != 0u;
    uint mix = (in_packed >> 5) & 3u;
    bool blended = (in_packed & 128u) != 0u;
    // The texel's colour in 0..255 and its coverage.
    vec3 texel = vec3(255.0);
    uint coverage = 255u;
    bool stp = false;
    ivec2 page = textureSize(indices, 0);
    if (mode == 2u) {
        // `MarniTexels::sample`: 8.8 fixed-point coordinates centred on the
        // texels, as llvmpipe forms them.
        int base = int(in_surface & 0xFFFu);
        ivec2 size = ivec2(max(int(in_surface >> 12), 1), page.y);
        vec2 scaled = clamp(roundEven(in_uv * (vec2(size) * 256.0)), -16777216.0, 16777216.0);
        ivec2 fixed_point = ivec2(scaled) - 128;
        uvec2 weight = uvec2(fixed_point & 0xFF);
        ivec2 c0 = wrap(fixed_point >> 8, size);
        ivec2 c1 = wrap((fixed_point >> 8) + 1, size);
        bool s00, s10, s01, s11;
        uvec4 t00 = marni_texel(ivec2(base + c0.x, c0.y), s00);
        uvec4 t10 = marni_texel(ivec2(base + c1.x, c0.y), s10);
        uvec4 t01 = marni_texel(ivec2(base + c0.x, c1.y), s01);
        uvec4 t11 = marni_texel(ivec2(base + c1.x, c1.y), s11);
        uvec4 top = lerp_unorm8(weight.x, t00, t10);
        uvec4 bottom = lerp_unorm8(weight.x, t01, t11);
        uvec4 filtered = lerp_unorm8(weight.y, top, bottom);
        // The STP bit is the nearest texel's.
        bvec2 second = greaterThanEqual(weight, uvec2(0x80u));
        stp = second.y ? (second.x ? s11 : s01) : (second.x ? s10 : s00);
        texel = vec3(filtered.rgb);
        coverage = filtered.a;
        ivec2 nearest = ivec2(second.x ? c1.x : c0.x, second.y ? c1.y : c0.y);
        vec2 source = vec2(float(base), 0.0) + mod(in_uv * vec2(size), vec2(size));
        vec3 hd_texel;
        if (replacement(source, strip_row(base + nearest.x), hd_texel)) {
            texel = hd_texel;
            uvec4 original = second.y ? (second.x ? t11 : t01) : (second.x ? t10 : t00);
            coverage = original.a;
        }
    } else if (mode == 1u) {
        // GL_NEAREST under CLAMP_TO_EDGE (`clamp_texel`); entry 0 is the
        // colour key.
        vec2 source = in_uv * vec2(page);
        ivec2 coord = clamp(ivec2(floor(source)), ivec2(0), page - 1);
        uint index = texelFetch(indices, coord, 0).r;
        if (index == 0u) {
            discard;
        }
        int row = int((in_packed >> 16) & 0xFFu);
        vec4 entry = palette_entry(row, index);
        texel = entry.rgb * 255.0;
        stp = entry.a > 0.9;
        vec3 hd_texel;
        if (replacement(source, row, hd_texel)) {
            texel = hd_texel;
        }
    }
    // The target's unorm conversion rounds `texel * shade` like `unorm8`.
    vec3 rgb = clamp(texel * (1.0 / 255.0) * in_colour.rgb, 0.0, 1.0);
    bool source_pass = params.y > 0.5;
    if (!blended) {
        // No blend: the texel's colour, whatever its alpha.
        out_colour = vec4(rgb, 1.0);
        return;
    }
    if (coverage == 0u) {
        discard;
    }
    // A blending packet blends every texel unless the knock-out twin paints
    // its non-STP texels back opaque; an untextured one always.
    bool blend = packet_blend && (mode == 0u || !twin || stp);
    // `SRCCOLOR` on both sides reads no alpha at all.
    bool source_colour = blend && mix == 3u;
    if (source_colour != source_pass) {
        discard;
    }
    if (source_colour) {
        out_colour = vec4(rgb, 1.0);
        return;
    }
    float alpha = float(coverage) * (1.0 / 255.0);
    if (blend && mix == 1u) {
        // An additive part's texels are scaled by their alpha (`SRCALPHA`,
        // `ONE`): alpha 0 has the premultiplied blend add them.
        out_colour = vec4(rgb * alpha, 0.0);
        return;
    }
    if (blend && mix == 2u) {
        out_colour = vec4(rgb * (64.0 / 255.0) * alpha, 0.0);
        return;
    }
    if (blend) {
        alpha *= roundEven(in_colour.a * 255.0) * (1.0 / 255.0);
    }
    out_colour = vec4(rgb * alpha, alpha);
}
