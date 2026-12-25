#version 330 core

uniform vec2 u_resolution;
uniform float u_time;
uniform float u_scale;
uniform float u_speed;
uniform float u_speed_x;
uniform float u_speed_y;
uniform float u_speed_diag;
uniform float u_speed_radial;
uniform float u_color_speed;
uniform float u_brightness;
uniform float u_input_mix;
uniform sampler2D iChannel0;

in vec2 v_texcoord;
out vec4 fragColor;

void main() {
    vec2 uvn = v_texcoord * 2.0 - 1.0;
    uvn.x *= u_resolution.x / max(u_resolution.y, 1.0);

    float scale = (u_scale == 0.0) ? 10.0 : u_scale;
    float speed = (u_speed == 0.0) ? 1.0 : u_speed;
    float sx = (u_speed_x == 0.0) ? 1.0 : u_speed_x;
    float sy = (u_speed_y == 0.0) ? 1.2 : u_speed_y;
    float sd = (u_speed_diag == 0.0) ? 0.8 : u_speed_diag;
    float sr = (u_speed_radial == 0.0) ? 1.5 : u_speed_radial;
    float csp = (u_color_speed == 0.0) ? 1.0 : u_color_speed;
    float bright = (u_brightness == 0.0) ? 1.0 : u_brightness;
    float mixIn = clamp(u_input_mix, 0.0, 1.0);

    float t = u_time * speed;

    float radial = length(uvn);

    float plasma = 0.0;
    plasma += sin(uvn.x * scale + t * sx);
    plasma += sin(uvn.y * scale + t * sy);
    plasma += sin((uvn.x + uvn.y) * scale + t * sd);
    plasma += sin(radial * scale + t * sr);
    plasma *= 0.25;

    vec3 color = vec3(
        0.5 + 0.5 * sin(plasma * 6.28318 + t * csp),
        0.5 + 0.5 * sin(plasma * 6.28318 + t * csp + 2.094),
        0.5 + 0.5 * sin(plasma * 6.28318 + t * csp + 4.188)
    ) * bright;

    vec3 inputColor = texture(iChannel0, v_texcoord).rgb;
    vec3 finalColor = mix(color, inputColor, mixIn);
    fragColor = vec4(finalColor, 1.0);
}