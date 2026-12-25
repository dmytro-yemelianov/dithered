#version 330 core

// Star Nest by Pablo Roman Andrioli (Kali), https://www.shadertoy.com/view/XlfGRj
// This content is under the MIT License (see THIRD_PARTY.md).
// Adapted: engine uniforms, controls instead of constants and mouse, input blending.

uniform vec2 u_resolution;
uniform float u_time;
uniform sampler2D iChannel0; // optional input texture

// Controls (adapted from original constants and mouse)
uniform int   u_iterations;     // was 17
uniform float u_formuparam;     // was 0.53
uniform int   u_volsteps;       // was 20
uniform float u_stepsize;       // was 0.1
uniform float u_zoom;           // was 0.8
uniform float u_tile;           // was 0.85
uniform float u_speed;          // was 0.01
uniform float u_brightness;     // was 0.0015 (coloring)
uniform float u_darkmatter;     // was 0.3
uniform float u_distfading;     // was 0.73
uniform float u_saturation;     // was 0.85
uniform float u_rot_x;          // replaces mouse.x factor (0..2)
uniform float u_rot_y;          // replaces mouse.y factor (0..2)
uniform float u_input_mix;      // input blend 0..1

in vec2 v_texcoord;
out vec4 fragColor;

mat2 rot2(float a) { float c = cos(a), s = sin(a); return mat2(c, s, -s, c); }

void main() {
    vec2 fragCoord = v_texcoord * u_resolution;

    int iterations = (u_iterations <= 0) ? 17 : u_iterations;
    iterations = int(clamp(float(iterations), 1.0, 64.0));
    float formuparam = (u_formuparam == 0.0) ? 0.53 : u_formuparam;
    int volsteps = (u_volsteps <= 0) ? 20 : u_volsteps;
    volsteps = int(clamp(float(volsteps), 1.0, 128.0));
    float stepsize = (u_stepsize == 0.0) ? 0.1 : u_stepsize;
    float zoom = (u_zoom == 0.0) ? 0.8 : u_zoom;
    float tile = (u_tile == 0.0) ? 0.85 : u_tile;
    float speed = (u_speed == 0.0) ? 0.01 : u_speed;
    float brightness = (u_brightness == 0.0) ? 0.0015 : u_brightness;
    float darkmatter = (u_darkmatter == 0.0) ? 0.3 : u_darkmatter;
    float distfading = (u_distfading == 0.0) ? 0.73 : u_distfading;
    float saturation = (u_saturation == 0.0) ? 0.85 : u_saturation;
    float mixIn = clamp(u_input_mix, 0.0, 1.0);

    // get coords and direction
    vec2 uv = fragCoord / max(u_resolution, vec2(1.0)) - 0.5;
    uv.y *= u_resolution.y / max(u_resolution.x, 1.0);
    vec3 dir = vec3(uv * zoom, 1.0);
    float time = u_time * speed + 0.25;

    // rotation from controls (replacing mouse)
    float a1 = 0.5 + u_rot_x; // 0..~2
    float a2 = 0.8 + u_rot_y; // 0..~2
    mat2 rot1 = rot2(a1);
    mat2 rot2m = rot2(a2);
    dir.xz *= rot1;
    dir.xy *= rot2m;
    vec3 from = vec3(1.0, 0.5, 0.5);
    from += vec3(time * 2.0, time, -2.0);
    from.xz *= rot1;
    from.xy *= rot2m;

    // volumetric rendering
    float s = 0.1;
    float fade = 1.0;
    vec3 v = vec3(0.0);
    for (int r = 0; r < 256; r++) {
        if (r >= volsteps) break;
        vec3 p = from + s * dir * 0.5;
        p = abs(vec3(tile) - mod(p, vec3(tile * 2.0)));
        float pa = 0.0;
        float a = 0.0;
        for (int i = 0; i < 128; i++) {
            if (i >= iterations) break;
            p = abs(p) / dot(p, p) - formuparam;
            a += abs(length(p) - pa);
            pa = length(p);
        }
        float dm = max(0.0, darkmatter - a * a * 0.001);
        a *= a * a;
        if (r > 6) fade *= 1.0 - dm;
        v += fade;
        v += vec3(s, s * s, s * s * s * s) * a * brightness * fade;
        fade *= distfading;
        s += stepsize;
    }
    v = mix(vec3(length(v)), v, saturation);
    vec3 shaderColor = clamp(v * 0.01, 0.0, 1.0);
    vec3 inputColor = texture(iChannel0, v_texcoord).rgb;
    vec3 finalColor = mix(shaderColor, inputColor, mixIn);
    fragColor = vec4(finalColor, 1.0);
}


