// Magnetic Distortion (color distortion from electromagnetic fields)
vec3 magneticDistortion(vec3 color, vec2 uv, float time, float strength) {
    vec2 center = vec2(0.5, 0.5);
    float dist = length(uv - center);
    float angle = atan(uv.y - 0.5, uv.x - 0.5) + time * 0.5;
    float field = sin(angle * 3.0 + dist * 10.0) * 0.5 + 0.5;
    vec3 distortedColor = color;
    float redShift = field * strength * 0.02 * dist;
    vec2 redUV = mix(uv, center, -redShift);
    float blueShift = field * strength * 0.015 * dist;
    vec2 blueUV = mix(uv, center, blueShift);
    distortedColor.r = texture(u_pixel_texture, redUV).r;
    distortedColor.b = texture(u_pixel_texture, blueUV).b;
    float hueShift = field * strength * 0.3;
    vec3 hsv = rgb2hsv(distortedColor);
    hsv.x = fract(hsv.x + hueShift);
    distortedColor = hsv2rgb(hsv);
    return mix(color, distortedColor, strength);
}

vec3 rgb2hsv(vec3 c) {
    vec4 K = vec4(0.0, -1.0 / 3.0, 2.0 / 3.0, -1.0);
    vec4 p = mix(vec4(c.bg, K.wz), vec4(c.gb, K.xy), step(c.b, c.g));
    vec4 q = mix(vec4(p.xyw, c.r), vec4(c.r, p.yzx), step(p.x, c.r));
    float d = q.x - min(q.w, q.y);
    float e = 1.0e-10;
    return vec3(abs(q.z + (q.w - q.y) / (6.0 * d + e)), d / (q.x + e), q.x);
}

vec3 hsv2rgb(vec3 c) {
    vec4 K = vec4(1.0, 2.0 / 3.0, 1.0 / 3.0, 3.0);
    vec3 p = abs(fract(c.xxx + K.xyz) * 6.0 - K.www);
    return c.z * mix(K.xxx, clamp(p - K.xxx, 0.0, 1.0), c.y);
}
