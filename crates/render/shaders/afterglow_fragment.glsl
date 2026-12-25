#version 330 core
uniform sampler2D u_current_texture;
uniform sampler2D u_previous_texture;
uniform float u_decay_rate;

in vec2 v_texcoord;
out vec4 fragColor;

void main() {
    vec3 current = texture(u_current_texture, v_texcoord).rgb;
    vec3 previous = texture(u_previous_texture, v_texcoord).rgb;
    
    // Decay previous frame and mix with current
    vec3 decayed = previous * u_decay_rate;
    vec3 result = max(current, decayed);
    
    fragColor = vec4(result, 1.0);
}