// RGB Chromatic Aberration (separate R, G, B channels)
vec3 chromaticAberration(sampler2D tex, vec2 uv, float strength) {
    vec2 center = vec2(0.5, 0.5);
    vec2 delta = uv - center;
    float distance = length(delta);
    vec2 offsetR = delta * strength * 0.002 * distance;
    vec2 offsetG = delta * strength * 0.001 * distance;
    vec2 offsetB = delta * strength * 0.003 * distance;
    float r = texture(tex, uv + offsetR).r;
    float g = texture(tex, uv + offsetG).g;
    float b = texture(tex, uv - offsetB).b;
    return vec3(r, g, b);
}
