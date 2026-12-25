// VHS tracking errors (horizontal sync issues)
vec2 vhsTracking(vec2 uv, float time, float strength, vec2 resolution) {
    float line = uv.y * resolution.y;
    float trackingError1 = sin(time * 0.5 + line * 0.03) * 0.02;
    float trackingError2 = sin(time * 1.2 + line * 0.01 + 1.5) * 0.015;
    float syncDrop = step(0.97, sin(time * 0.3 + line * 0.005)) * 0.1;
    float syncPush = step(0.98, sin(time * 0.7 + line * 0.008 + 3.0)) * -0.05;
    float severeTracking = step(0.995, sin(time * 0.1 + line * 0.001)) * 0.3;
    float totalTracking = (trackingError1 + trackingError2 + syncDrop + syncPush + severeTracking) * strength;
    return vec2(uv.x + totalTracking, uv.y);
}
