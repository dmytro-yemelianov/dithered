#version 330 core
uniform sampler2D u_current_texture;
uniform sampler2D u_previous_texture;
uniform float u_decay_rate;

in vec2 v_texcoord;
out vec4 fragColor;

void main() {
    vec3 current = texture(u_current_texture, v_texcoord).rgb;
    vec3 previous = texture(u_previous_texture, v_texcoord).rgb;
    
    // Calculate motion-based decay (faster decay than afterglow)
    vec3 decayed = previous * u_decay_rate;
    
    // Blend current with decayed previous (additive for ghosting effect)
    vec3 result = current + decayed * 0.6;
    
    fragColor = vec4(result, 1.0);
}