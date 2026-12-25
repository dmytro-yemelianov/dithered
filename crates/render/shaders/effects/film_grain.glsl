// Film Grain (authentic film grain with size variation)
vec3 filmGrain(vec3 color, vec2 uv, float time, float strength) {
    float grain1 = rand(uv * 100.0 + time) - 0.5;
    float grain2 = rand(uv * 50.0 + time * 1.1) - 0.5;
    float grain3 = rand(uv * 200.0 + time * 0.9) - 0.5;
    float grain = grain1 * 0.5 + grain2 * 0.3 + grain3 * 0.2;
    float luma = dot(color, vec3(0.299, 0.587, 0.114));
    float grainIntensity = 1.0 - abs(luma - 0.5) * 2.0;
    vec3 grainColor = vec3(
        grain,
        grain * 0.95,
        grain * 1.05
    );
    return color + grainColor * strength * grainIntensity * 0.1;
}
