// Bloom/Glow effect (bright pixels bleeding into surrounding areas)
vec3 bloomGlow(sampler2D tex, vec2 uv, float strength, vec2 resolution) {
    vec3 color = texture(tex, uv).rgb;
    vec2 pixelSize = 1.0 / resolution;
    vec3 bloom = vec3(0.0);
    float totalWeight = 0.0;
    for (int x = -2; x <= 2; x++) {
        for (int y = -2; y <= 2; y++) {
            vec2 offset = vec2(float(x), float(y)) * pixelSize;
            vec3 tap = texture(tex, uv + offset).rgb;
            float brightness = dot(tap, vec3(0.299, 0.587, 0.114));
            vec3 brightPixels = tap * smoothstep(0.6, 0.8, brightness);
            float dist = length(vec2(float(x), float(y)));
            float weight = exp(-dist * dist * 0.5);
            bloom += brightPixels * weight;
            totalWeight += weight;
        }
    }
    bloom /= totalWeight;
    vec3 bloom2 = vec3(0.0);
    totalWeight = 0.0;
    for (int x = -4; x <= 4; x += 2) {
        for (int y = -4; y <= 4; y += 2) {
            vec2 offset = vec2(float(x), float(y)) * pixelSize * 1.5;
            vec3 tap = texture(tex, uv + offset).rgb;
            float brightness = dot(tap, vec3(0.299, 0.587, 0.114));
            vec3 brightPixels = tap * smoothstep(0.7, 0.9, brightness);
            float dist = length(vec2(float(x), float(y))) / 2.0;
            float weight = exp(-dist * dist * 0.3);
            bloom2 += brightPixels * weight;
            totalWeight += weight;
        }
    }
    bloom2 /= totalWeight;
    vec3 totalBloom = bloom * 0.7 + bloom2 * 0.3;
    vec3 bloomColor = vec3(totalBloom.r * 1.1, totalBloom.g, totalBloom.b * 1.05);
    return color + bloomColor * strength;
}

// Bloom/Glow effect for processed color (no texture sampling required)
vec3 bloomGlowProcessed(vec3 processedColor, vec2 uv, float strength, vec2 resolution) {
    // Extract brightness from processed color
    float brightness = dot(processedColor, vec3(0.299, 0.587, 0.114));
    // Create bloom effect based on brightness threshold
    float bloomAmount = smoothstep(0.6, 0.9, brightness);
    // Multiple glow frequencies for realistic bloom
    float localGlow = 0.0;
    localGlow += sin(uv.x * resolution.x * 0.1) * sin(uv.y * resolution.y * 0.1) * 0.1;
    localGlow += sin(uv.x * resolution.x * 0.05) * sin(uv.y * resolution.y * 0.05) * 0.05;
    // Distance-based falloff around screen center
    vec2 center = vec2(0.5, 0.5);
    float distFromCenter = length(uv - center);
    float falloff = exp(-distFromCenter * 2.0);
    localGlow *= falloff;
    // Create bloom color with slight chromatic separation
    vec3 bloomColor = vec3(
        processedColor.r * (1.0 + localGlow * 0.2),
        processedColor.g * (1.0 + localGlow * 0.1),
        processedColor.b * (1.0 + localGlow * 0.15)
    ) * bloomAmount;
    // Blend with original processed color
    return processedColor + bloomColor * strength * 0.5;
}
