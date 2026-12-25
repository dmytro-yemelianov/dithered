// Interlacing effect (alternating scan lines typical of old displays)
vec3 interlacing(vec3 color, vec2 uv, float time, float strength, vec2 resolution) {
    float line = floor(gl_FragCoord.y);
    float field = mod(floor(time * 30.0), 2.0);
    float isEvenLine = mod(line, 2.0);
    float showLine = (isEvenLine == field) ? 1.0 : 0.0;
    vec3 interlacedColor = color;
    if (showLine < 0.5) {
        interlacedColor *= 0.3;
    }
    float fieldSwitch = abs(field - mod(floor(time * 30.0 - 0.1), 2.0));
    if (fieldSwitch > 0.5) {
        interlacedColor *= 0.9; // keep deterministic; rand() may be unavailable
    }
    float fieldOffset = (1.0 - field * 2.0) * 0.0002 * strength;
    vec2 offsetUV = vec2(uv.x + fieldOffset, uv.y);
    return mix(color, interlacedColor, strength);
}
