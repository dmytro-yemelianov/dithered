#version 330 core

uniform vec2 u_resolution;
uniform float u_time;
uniform float u_speed;
uniform float u_frequency_x;
uniform float u_frequency_y;
uniform float u_brightness;

in vec2 v_texcoord;
out vec4 fragColor;

void main() {
    vec2 uv = v_texcoord;
    // Parameter fallbacks to sensible defaults when uniforms are unset (0)
    float speed = (u_speed == 0.0) ? 1.0 : u_speed;
    float fx = (u_frequency_x == 0.0) ? 3.14159 : u_frequency_x;
    float fy = (u_frequency_y == 0.0) ? 3.14159 : u_frequency_y;
    float brightness = (u_brightness == 0.0) ? 1.0 : u_brightness;

    // Create a time-based gradient
    float t = u_time * speed;
    vec3 color = vec3(
        0.5 + 0.5 * sin(t + uv.x * fx),
        0.5 + 0.5 * cos(t + uv.y * fy),
        0.5 + 0.5 * sin(t * 2.0)
    ) * brightness;
    fragColor = vec4(color, 1.0);
}