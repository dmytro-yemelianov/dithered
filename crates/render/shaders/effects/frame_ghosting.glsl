// Frame ghosting (motion blur trailing effect, different from afterglow)
vec3 frameGhosting(vec3 currentColor, vec2 uv, float strength, sampler2D ghostingTexture) {
    vec3 ghostColor = texture(ghostingTexture, uv).rgb;
    float currentLuma = dot(currentColor, vec3(0.299, 0.587, 0.114));
    float ghostLuma = dot(ghostColor, vec3(0.299, 0.587, 0.114));
    float motionFactor = abs(currentLuma - ghostLuma) * 2.0;
    motionFactor = clamp(motionFactor, 0.0, 1.0);
    float ghostMix = strength * (0.3 + motionFactor * 0.4);
    return mix(currentColor, max(currentColor, ghostColor * ghostMix), ghostMix);
}
