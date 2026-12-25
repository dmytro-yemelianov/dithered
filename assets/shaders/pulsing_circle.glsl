#version 330 core

uniform vec2 u_resolution;
uniform float u_time;
uniform float u_pulse_speed;
uniform float u_base_radius;
uniform float u_pulse_amplitude;
uniform float u_edge_softness;
uniform float u_color_speed_r;
uniform float u_color_speed_g;
uniform float u_color_speed_b;
uniform float u_brightness;
uniform float u_input_mix;
uniform sampler2D iChannel0;

in vec2 v_texcoord;
out vec4 fragColor;

void main() {
    vec2 uv = v_texcoord;
    vec2 center = vec2(0.5, 0.5);

    float spd = (u_pulse_speed == 0.0) ? 3.0 : u_pulse_speed;
    float baseR = (u_base_radius == 0.0) ? 0.2 : u_base_radius;
    float amp = (u_pulse_amplitude == 0.0) ? 0.1 : u_pulse_amplitude;
    float edge = (u_edge_softness == 0.0) ? 0.02 : u_edge_softness;
    float cr = (u_color_speed_r == 0.0) ? 1.0 : u_color_speed_r;
    float cg = (u_color_speed_g == 0.0) ? 1.3 : u_color_speed_g;
    float cb = (u_color_speed_b == 0.0) ? 0.7 : u_color_speed_b;
    float bright = (u_brightness == 0.0) ? 1.0 : u_brightness;
    float mixIn = clamp(u_input_mix, 0.0, 1.0);

    float dist = distance(uv, center);
    float pulse = sin(u_time * spd) * amp + baseR;
    float circle = smoothstep(pulse, pulse + edge, dist);

    vec3 color = vec3(
        0.5 + 0.5 * sin(u_time * cr),
        0.5 + 0.5 * cos(u_time * cg),
        0.5 + 0.5 * sin(u_time * cb)
    ) * bright;

    color *= (1.0 - circle);

    vec3 inputColor = texture(iChannel0, v_texcoord).rgb;
    vec3 finalColor = mix(color, inputColor, mixIn);
    fragColor = vec4(finalColor, 1.0);
}