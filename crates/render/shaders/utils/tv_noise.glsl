// TV static noise
float tvNoise(vec2 uv, float time) {
    float noise = rand(uv + time);
    // Add some rolling noise bands
    float bands = sin(uv.y * 800.0 + time * 50.0) * 0.1;
    return noise + bands;
}