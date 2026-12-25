#version 460

// The final pass (ADR-0213): the blended image, through the view's final steps in their fixed
// order, into the output. Gains act on encoded values; a filter decodes gamma 2.2 first and encodes
// after. Each pixel depends on its own alone, so the pass covers the output's damage.

layout(push_constant) uniform Steps {
    vec2 to_clip;
    // The output's highest code: 255 in 8 bits, 1,023 in 10.
    float highest;
    // Whether the filter applies.
    uint filtered;
    // Night light's gains on red, green and blue, then dimming's.
    vec4 gains;
    // The filter's rows: three factors and a constant each.
    vec4 rows[3];
};

layout(set = 0, binding = 0) uniform sampler2D blended;

layout(location = 0) out vec4 result;

// An ordered dither (Bayer's 8 by 8), above 0 and below 1: what a value's fraction must reach to go
// up to the next code, so that a value between two codes gives both, in proportion, and a value
// that is a code stays it. It depends on the pixel's place alone, so that a pixel drawn again is
// the same.
float dither(uvec2 pixel) {
    uint x = pixel.x ^ pixel.y;
    uint y = pixel.y;
    uint rank = ((x & 1u) << 5) | ((y & 1u) << 4) | ((x & 2u) << 2) | ((y & 2u) << 1)
        | ((x & 4u) >> 1) | ((y & 4u) >> 2);
    return (float(rank) + 0.5) / 64.0;
}

void main() {
    ivec2 pixel = ivec2(gl_FragCoord.xy);
    vec3 value = texelFetch(blended, pixel, 0).rgb * gains.rgb;
    if (filtered != 0u) {
        vec4 light = vec4(pow(value, vec3(2.2)), 1.0);
        vec3 mapped = vec3(dot(rows[0], light), dot(rows[1], light), dot(rows[2], light));
        value = pow(clamp(mapped, 0.0, 1.0), vec3(1.0 / 2.2));
    }
    value *= gains.a;
    // Rounded here: Vulkan lets a device round to either of the two nearest codes, and llvmpipe
    // rounds down in 10 bits, which would undo the dither.
    result = vec4(floor(value * highest + dither(uvec2(pixel))) / highest, 1.0);
}
