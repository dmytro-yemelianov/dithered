// Screen Burn-in (persistent ghost images from static content)
vec3 screenBurnin(vec3 color, vec2 uv, float strength, sampler2D burninTexture) {
    vec3 burninColor = texture(burninTexture, uv).rgb;
    float burninIntensity = dot(burninColor, vec3(0.299, 0.587, 0.114));
    vec3 phosphorBurn = vec3(0.9, 0.85, 0.7);
    vec3 burnedColor = color;
    float burnReduction = burninIntensity * strength * 0.3;
    burnedColor *= (1.0 - burnReduction);
    if (burninIntensity > 0.5) {
        vec3 discoloration = mix(
            color,
            color * phosphorBurn,
            (burninIntensity - 0.5) * strength * 0.4
        );
        burnedColor = mix(burnedColor, discoloration, 0.5);
    }
    burnedColor += burninColor * strength * 0.05;
    return burnedColor;
}
