// RF Interference (realistic radio frequency interference patterns)
vec3 rfInterference(vec3 color, vec2 uv, float time, float strength) {
    float carrier1 = 27.5;
    float carrier2 = 45.3;
    float carrier3 = 183.25;
    float carrier4 = 67.8;
    float beat1 = sin((uv.x + uv.y * 0.8) * carrier1 + time * 3.2);
    float beat2 = sin((uv.x * 1.2 - uv.y) * carrier2 + time * 5.7);
    float beat3 = sin((uv.x * 0.6 + uv.y * 1.4) * carrier3 + time * 8.1);
    float beat4 = sin((uv.x - uv.y * 0.3) * carrier4 + time * 2.8);
    float am1 = (1.0 + 0.3 * sin(time * 1.8 + uv.y * 12.0)) * beat1;
    float am2 = (1.0 + 0.4 * sin(time * 2.3 + uv.x * 8.0)) * beat2;
    float am3 = (1.0 + 0.2 * sin(time * 3.7 + (uv.x + uv.y) * 15.0)) * beat3;
    float burstPhase1 = sin(time * 0.7) * 0.5 + 0.5;
    float burstPhase2 = sin(time * 1.1 + 2.3) * 0.5 + 0.5;
    float burst1 = step(0.85, burstPhase1) * am1 * strength * 0.6;
    float burst2 = step(0.9, burstPhase2) * am2 * strength * 0.4;
    float continuous = (am3 + beat4) * 0.15 * strength;
    float fade = 0.7 + 0.3 * sin(time * 0.3 + uv.y * 3.0);
    float multipath = sin((uv.x + uv.y) * 120.0 + time * 4.0) * 0.1;
    float totalRF = (burst1 + burst2 + continuous + multipath) * fade;
    vec3 rfEffect = vec3(totalRF * 0.9, totalRF * 0.7, totalRF * 1.1);
    float sparkle = step(0.97, sin((uv.x + uv.y) * 200.0 + time * 12.0)) * strength * 0.2;
    rfEffect += vec3(sparkle);
    return color + rfEffect * strength;
}
