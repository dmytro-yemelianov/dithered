// Color Bleeding (NTSC/PAL color artifacts where colors bleed horizontally)
vec3 colorBleeding(sampler2D tex, vec2 uv, float strength, vec2 resolution) {
    vec3 color = texture(tex, uv).rgb;
    float pixelWidth = 1.0 / resolution.x;
    vec3 left1 = texture(tex, uv - vec2(pixelWidth, 0.0)).rgb;
    vec3 left2 = texture(tex, uv - vec2(pixelWidth * 2.0, 0.0)).rgb;
    vec3 right1 = texture(tex, uv + vec2(pixelWidth, 0.0)).rgb;
    vec3 right2 = texture(tex, uv + vec2(pixelWidth * 2.0, 0.0)).rgb;
    float lumaCenter = dot(color, vec3(0.299, 0.587, 0.114));
    float lumaLeft = dot(left1, vec3(0.299, 0.587, 0.114));
    float lumaRight = dot(right1, vec3(0.299, 0.587, 0.114));
    float edgeStrength = max(abs(lumaCenter - lumaLeft), abs(lumaCenter - lumaRight));
    vec3 bleedWeights = vec3(1.2, 0.6, 1.1);
    vec3 bleedLeft = left1 * 0.25 + left2 * 0.1;
    vec3 bleedRight = right1 * 0.25 + right2 * 0.1;
    vec3 bleedColor = color;
    bleedColor += (bleedLeft + bleedRight) * bleedWeights * edgeStrength * strength;
    if (edgeStrength > 0.3) {
        float fringeOffset = pixelWidth * 1.5;
        vec3 fringeColor = vec3(
            texture(tex, uv + vec2(fringeOffset, 0.0)).r,
            color.g,
            texture(tex, uv - vec2(fringeOffset, 0.0)).b
        );
        bleedColor = mix(bleedColor, fringeColor, strength * 0.3);
    }
    float artifact = sin(uv.x * resolution.x * 3.14159) * 0.02;
    bleedColor.rb += vec2(artifact, -artifact) * strength;
    return bleedColor;
}
