#version 450
// An RE 2 scene's model triangles. The CPU has transformed, lit, clipped and
// ordered them as the software rasterizer does (`render::MarniScene`), so
// this stage only places them: the clip position holds the corner's place on
// the frame and Marni's `sz`, times its view Z.

layout(location = 0) in vec4 in_clip;
layout(location = 1) in vec2 in_uv;
layout(location = 2) in vec4 in_colour;  // the shade, and a blending texel's alpha
layout(location = 3) in uint in_packed;  // `scene::MarniVertex::packed`
layout(location = 4) in uint in_rows;    // the CLUT row of each 128-column strip
layout(location = 5) in uint in_surface; // first column | width << 12

// The coordinates and the shade are interpolated perspective-correct, as
// Direct3D interpolates them by `rhw`.
layout(location = 0) out vec2 out_uv;
layout(location = 1) out vec4 out_colour;
layout(location = 2) flat out uint out_packed;
layout(location = 3) flat out uint out_rows;
layout(location = 4) flat out uint out_surface;

layout(std140, set = 1, binding = 0) uniform Frame {
    vec4 pixel; // xy = half a pixel of the target, in clip units
};

void main() {
    gl_Position = in_clip;
    // Direct3D's pixel centres are on whole coordinates (bit 8).
    if ((in_packed & 0x100u) != 0u) {
        gl_Position.xy += pixel.xy * in_clip.w;
    }
    out_uv = in_uv;
    out_colour = in_colour;
    out_packed = in_packed;
    out_rows = in_rows;
    out_surface = in_surface;
}
