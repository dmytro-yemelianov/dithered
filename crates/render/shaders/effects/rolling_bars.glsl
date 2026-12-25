// Rolling bars interference (realistic power line and sync interference)
vec3 rollingBars(vec3 color, vec2 uv, float time, float strength) {
    float powerLine50Hz = 50.0 / 60.0;
    float powerLine60Hz = 1.0;
    float harmonic120Hz = 2.0;
    float harmonic180Hz = 3.0;
    float rollSpeed1 = time * powerLine50Hz * 0.25;
    float rollSpeed2 = time * powerLine60Hz * 0.15;
    float rollSpeed3 = time * harmonic120Hz * 0.08;
    float barPhase1 = (uv.y - rollSpeed1);
    float barPhase2 = (uv.y - rollSpeed2 + 0.3);
    float barPhase3 = (uv.y - rollSpeed3 + 0.7);
    float barPattern1 = sin(barPhase1 * 80.0) * 0.5 + 0.5;
    float barPattern2 = sin(barPhase2 * 120.0 + 1.5) * 0.5 + 0.5;
    float barPattern3 = sin(barPhase3 * 200.0 + 3.0) * 0.5 + 0.5;
    float bar1 = smoothstep(0.92, 0.98, barPattern1) * strength * 0.8;
    float bar2 = smoothstep(0.94, 0.99, barPattern2) * strength * 0.6;
    float bar3 = smoothstep(0.96, 0.995, barPattern3) * strength * 0.4;
    float powerVariation = sin(time * 0.8) * 0.3 + 0.7;
    bar1 *= powerVariation;
    bar2 *= (1.0 - powerVariation * 0.2);
    float syncPulse = step(0.95, sin(time * 3.2 + uv.y * 15.0)) * strength * 0.5;
    float totalBars = bar1 + bar2 + bar3;
    float verticalFade = 0.8 + 0.2 * sin(uv.y * 3.14);
    totalBars *= verticalFade;
    float brightnessShift = totalBars * 0.4;
    float contrastShift = totalBars * 0.3;
    vec3 barEffect = vec3(
        totalBars * 0.7 - syncPulse * 0.3,
        totalBars * 0.5 - syncPulse * 0.4,
        totalBars * 0.8 - syncPulse * 0.2
    );
    float ghostPhase = barPhase1 * 80.0 - 2.0;
    float ghost = smoothstep(0.93, 0.97, sin(ghostPhase) * 0.5 + 0.5) * strength * 0.2;
    barEffect += vec3(ghost * 0.6, ghost * 0.4, ghost * 0.8);
    vec3 modulatedColor = color * (1.0 + contrastShift) + brightnessShift;
    return modulatedColor + barEffect;
}
