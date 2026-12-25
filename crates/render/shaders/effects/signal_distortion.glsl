// Signal Distortion (horizontal sync issues and signal degradation)
vec2 signalDistortion(vec2 uv, float time, float strength) {
    vec2 distortedUV = uv;
    float syncSlip = sin(time * 2.3 + uv.y * 5.0) * 0.02;
    syncSlip *= step(0.95, rand(vec2(floor(uv.y * 30.0), time)));
    float wave = sin(uv.y * 50.0 + time * 10.0) * 0.005;
    wave *= sin(time * 0.7) * 0.5 + 0.5;
    float jitter = (rand(vec2(time * 10.0, uv.y)) - 0.5) * 0.002;
    jitter *= step(0.98, rand(vec2(floor(time * 20.0), 0.0)));
    distortedUV.x += (syncSlip + wave + jitter) * strength;
    float vHold = step(0.995, rand(vec2(time * 0.1, 0.0)));
    distortedUV.y += vHold * sin(time * 50.0) * 0.1 * strength;
    return distortedUV;
}
