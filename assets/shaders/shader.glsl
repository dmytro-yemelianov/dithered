#version 330 core

uniform vec2 u_resolution;
uniform float u_time;
uniform float u_input_mix;
uniform sampler2D iChannel0;

in vec2 v_texcoord;
out vec4 fragColor;

void main() {
    vec2 uv = v_texcoord * 2.0 - 1.0;

    float lenv = length(uv);

    vec3 color = mix(
        vec3(1.0, 0.0, 0.0),
        vec3(0.0, 0.0, 1.0),
        smoothstep(0.0, 1.0, lenv)
    );

    float mixIn = clamp(u_input_mix, 0.0, 1.0);
    vec3 inputColor = texture(iChannel0, v_texcoord).rgb;
    vec3 finalColor = mix(color, inputColor, mixIn);
    fragColor = vec4(finalColor, 1.0);
}