// Dropout Lines (missing or corrupted horizontal scan lines)
vec3 dropoutLines(vec3 color, vec2 uv, float time, float strength, vec2 resolution) {
    float line = floor(uv.y * resolution.y);
    float dropout1 = step(0.99, sin(time * 1.3 + line * 0.7)) * step(0.5, rand(vec2(line, floor(time * 2.0))));
    float blockStart = floor(sin(time * 0.5) * resolution.y * 0.5 + resolution.y * 0.5);
    float blockSize = 3.0 + sin(time * 0.3) * 5.0;
    float dropout2 = step(blockStart, line) * step(line, blockStart + blockSize) * step(0.8, sin(time * 3.7));
    float dropout3 = step(0.98, sin(time * 25.0 + line * 0.1)) * step(0.95, rand(vec2(line * 0.1, time)));
    float totalDropout = clamp(dropout1 + dropout2 + dropout3, 0.0, 1.0) * strength;
    vec3 corruptedColor = color;
    if (totalDropout > 0.0) {
        float corruptionType = rand(vec2(line, time * 0.1));
        if (corruptionType < 0.3) {
            corruptedColor = vec3(0.0);
        } else if (corruptionType < 0.6) {
            corruptedColor = vec3(rand(vec2(uv.x * 100.0, time)));
        } else if (corruptionType < 0.8) {
            corruptedColor = vec3(
                rand(vec2(line, time)),
                rand(vec2(line + 1.0, time)),
                rand(vec2(line + 2.0, time))
            );
        } else {
            float prevLine = max(0.0, line - 1.0) / resolution.y;
            corruptedColor = texture(u_pixel_texture, vec2(uv.x, prevLine)).rgb;
        }
    }
    return mix(color, corruptedColor, totalDropout);
}
