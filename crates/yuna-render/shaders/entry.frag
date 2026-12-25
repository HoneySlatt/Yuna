#version 460

// One pixel of an entry of a render list: a client's buffer or a solid fill, premultiplied, in the
// gamma 2.2 it is blended in (ADR-0213). Everything is computed from the pixel's place, never
// interpolated, so that a pixel's colour does not depend on the rectangle it was drawn in: a frame
// drawn inside its damage equals the frame drawn whole.

// Compiled twice: with `FILL` defined for a fill, which has no texture, and without for a buffer.

// How a buffer is read (`Contents` in plan.rs).
layout(constant_id = 0) const int CONTENTS = 1;
// A texel a pixel.
const int COPY = 1;
// The sampler's bilinear filter: a buffer drawn larger.
const int LINEAR = 2;
// The average of the texels a pixel covers: a buffer drawn smaller (ADR-0124).
const int AREA = 3;

// How the pixel joins what is behind it (`Join` in plan.rs).
layout(constant_id = 1) const int JOIN = 0;
// Replaces it: alpha 1, whatever the buffer's.
const int REPLACE = 0;
// Blended over it.
const int BLEND = 1;
// Blended over it, inside rounded corners: its own, its group's, or both.
const int ROUNDED = 2;

layout(push_constant) uniform Entry {
    vec2 to_clip;
    // The pixel whose corner shows `texel`: positions are counted from it, so that a 32-bit float
    // holds them whatever the entry's place.
    vec2 pixel;
    // The destination's left, top, right and bottom edges, in pixels.
    vec4 edges;
    // A fill's colour, premultiplied.
    vec4 colour;
    // The texels from one pixel to the next: along x in xy, along y in zw.
    vec4 stride;
    // The part of the buffer read, in texels: its near corner, then its far one. For the bilinear
    // filter, the centres of the source's outermost texels: no texel outside it is ever read.
    vec4 bounds;
    vec2 texel;
    // Its own, times its groups'.
    float opacity;
    float radius;
    // The rounded box of the group whose corners cut it (ADR-0217).
    vec4 group_edges;
    float group_radius;
    // 1 where the entry is opaque, whatever its texels' alpha; else 0.
    float solid;
};

layout(location = 0) out vec4 result;

#ifdef FILL

vec4 content(vec2 place) {
    // A colour is never above 1: the bound changes nothing, but keeps llvmpipe off its shortcut for
    // shaders this simple, which reads every constant from the block's start (Mesa 26.3.2,
    // `emit_load_const` in lp_bld_nir_aos.c takes an offset for a colour). A number above 1 in the
    // shader is what makes it unfit for that shortcut.
    return min(colour, vec4(2.0));
}

#else

layout(set = 0, binding = 0) uniform sampler2D buffer_texture;

// The widest footprint averaged whole, in texels: a ratio of 1/4. A wider one is narrowed to its
// middle 4 texels on that axis, so that a pixel's cost is bounded.
const float WIDEST = 4.0;

vec4 area(vec2 centre) {
    vec2 half_span = 0.5 * min(abs(stride.xy) + abs(stride.zw), vec2(WIDEST));
    vec2 start = max(centre - half_span, bounds.xy);
    vec2 end = min(centre + half_span, bounds.zw);
    vec4 sum = vec4(0.0);
    for (float y = floor(start.y); y < end.y; y += 1.0) {
        float weight_y = min(end.y, y + 1.0) - max(start.y, y);
        vec4 row = vec4(0.0);
        for (float x = floor(start.x); x < end.x; x += 1.0) {
            float weight_x = min(end.x, x + 1.0) - max(start.x, x);
            row += weight_x * texelFetch(buffer_texture, ivec2(x, y), 0);
        }
        sum += weight_y * row;
    }
    // The weights add up to the footprint's area: dividing by it makes them add up to 1.
    vec2 span = max(end - start, vec2(1e-6));
    return sum / (span.x * span.y);
}

vec4 content(vec2 place) {
    vec2 from = place - pixel;
    vec2 centre = texel + from.x * stride.xy + from.y * stride.zw;
    if (CONTENTS == COPY) {
        return texelFetch(buffer_texture, ivec2(floor(centre)), 0);
    }
    if (CONTENTS == LINEAR) {
        vec2 inside = clamp(centre, bounds.xy, bounds.zw);
        return textureLod(buffer_texture, inside / vec2(textureSize(buffer_texture, 0)), 0.0);
    }
    return area(centre);
}

#endif

// How much of the pixel lies inside the rounded corners of `box`, from 0 to 1. The distances to its
// edges come first, which are exact: the same in the output and in a picture's image.
float coverage(vec2 place, vec4 box, float rounding) {
    vec2 past = max(rounding - (place - box.xy), rounding - (box.zw - place));
    return clamp(rounding + 0.5 - length(max(past, 0.0)), 0.0, 1.0);
}

void main() {
    vec2 place = gl_FragCoord.xy;
    vec4 shown = content(place);
    if (JOIN == REPLACE) {
        result = vec4(shown.rgb, 1.0);
        return;
    }
    float weight = opacity;
    if (JOIN == ROUNDED) {
        weight *= coverage(place, edges, radius) * coverage(place, group_edges, group_radius);
    }
    shown.a = max(shown.a, solid);
    result = shown * weight;
}
