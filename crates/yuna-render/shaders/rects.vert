#version 460

// The corners of a rectangle of the target's pixels, one instance each. Whole pixels: which
// pixels a rectangle covers never depends on how a region was cut into rectangles.

// The first member of both fragment shaders' constants: 2 over the target's size.
layout(push_constant) uniform Constants {
    vec2 to_clip;
};

// Its corner, then its size, in pixels.
layout(location = 0) in uvec4 rect;

void main() {
    uvec2 corner = uvec2(gl_VertexIndex & 1, gl_VertexIndex >> 1);
    gl_Position = vec4(vec2(rect.xy + corner * rect.zw) * to_clip - 1.0, 0.0, 1.0);
}
