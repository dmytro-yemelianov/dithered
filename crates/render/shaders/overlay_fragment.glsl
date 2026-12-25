#version 330 core
uniform sampler2D u_overlay_texture;
uniform int u_flip_y; // 0 = normal, 1 = flip vertically
in vec2 v_texcoord;
out vec4 fragColor;

void main() {
    vec2 uv = v_texcoord;
    if (u_flip_y == 1) {
        uv.y = 1.0 - uv.y;
    }
    vec4 color = texture(u_overlay_texture, uv);
    // Force fully opaque pixels where text/box exist to avoid unintended transparency
    if (color.a > 0.0) {
        fragColor = vec4(color.rgb, 1.0);
    } else {
        fragColor = color;
    }
}