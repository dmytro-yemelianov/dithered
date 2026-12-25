#version 330 core
uniform sampler2D u_current_texture;
uniform sampler2D u_previous_texture;
uniform float u_accumulation_rate;

in vec2 v_texcoord;
out vec4 fragColor;

void main() {
    vec3 current = texture(u_current_texture, v_texcoord).rgb;
    vec3 previous = texture(u_previous_texture, v_texcoord).rgb;
    
    // Very slow accumulation for burn-in effect
    // Only bright static content contributes to burn-in
    float brightness = dot(current, vec3(0.299, 0.587, 0.114));
    vec3 contribution = current * smoothstep(0.5, 0.8, brightness);
    
    // Very slow exponential moving average: static bright content burns in,
    // content that moves or changes averages out over time
    vec3 accumulated = mix(previous, contribution, u_accumulation_rate);
    
    // Clamp to prevent overflow
    accumulated = clamp(accumulated, 0.0, 1.0);
    
    fragColor = vec4(accumulated, 1.0);
}