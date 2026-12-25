#version 330 core

uniform sampler2D u_texture;
uniform vec3 u_palette[16];
uniform int u_dither_mode;
uniform int u_pattern_id;
uniform vec2 u_resolution;
uniform float u_zoom;
uniform vec2 u_pan;
uniform float u_aspect_ratio;

in vec2 v_texcoord;
out vec4 fragColor;

// Bayer 4x4 dithering matrix
const float bayer4[16] = float[](
    0.0,  8.0,  2.0, 10.0,
    12.0, 4.0, 14.0,  6.0,
    3.0, 11.0,  1.0,  9.0,
    15.0, 7.0, 13.0,  5.0
);

// Bayer 8x8 dithering matrix for higher quality
const float bayer8[64] = float[](
     0.0, 32.0,  8.0, 40.0,  2.0, 34.0, 10.0, 42.0,
    48.0, 16.0, 56.0, 24.0, 50.0, 18.0, 58.0, 26.0,
    12.0, 44.0,  4.0, 36.0, 14.0, 46.0,  6.0, 38.0,
    60.0, 28.0, 52.0, 20.0, 62.0, 30.0, 54.0, 22.0,
     3.0, 35.0, 11.0, 43.0,  1.0, 33.0,  9.0, 41.0,
    51.0, 19.0, 59.0, 27.0, 49.0, 17.0, 57.0, 25.0,
    15.0, 47.0,  7.0, 39.0, 13.0, 45.0,  5.0, 37.0,
    63.0, 31.0, 55.0, 23.0, 61.0, 29.0, 53.0, 21.0
);

float bayerThreshold4x4(vec2 coord) {
    int x = int(mod(coord.x, 4.0));
    int y = int(mod(coord.y, 4.0));
    return bayer4[y * 4 + x] / 16.0 - 0.5;
}

float bayerThreshold8x8(vec2 coord) {
    int x = int(mod(coord.x, 8.0));
    int y = int(mod(coord.y, 8.0));
    return bayer8[y * 8 + x] / 64.0 - 0.5;
}

// Blue noise approximation using hash function
float blueNoise(vec2 coord) {
    vec2 p = floor(coord);
    // Multiple hash stages for better blue noise characteristics
    float h1 = fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453);
    float h2 = fract(sin(dot(p + vec2(1.0, 0.0), vec2(269.5, 183.3))) * 43758.5453);
    float h3 = fract(sin(dot(p + vec2(0.0, 1.0), vec2(419.2, 371.9))) * 43758.5453);
    float h4 = fract(sin(dot(p + vec2(1.0, 1.0), vec2(541.3, 653.7))) * 43758.5453);
    
    vec2 f = fract(coord);
    float a = mix(h1, h2, f.x);
    float b = mix(h3, h4, f.x);
    return mix(a, b, f.y) - 0.5;
}

// Halftone pattern dithering
float halftoneThreshold(vec2 coord) {
    vec2 center = floor(coord / 4.0) * 4.0 + 2.0;
    float dist = length(coord - center);
    return (dist - 2.0) / 4.0;
}

// Random noise dithering
float randomNoise(vec2 coord) {
    return fract(sin(dot(coord, vec2(12.9898, 78.233))) * 43758.5453) - 0.5;
}

// Atkinson dithering approximation (error diffusion style)
float atkinsonThreshold(vec2 coord) {
    // Simplified version using screen position for variation
    vec2 p = coord * 0.5;
    float h1 = fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453);
    float h2 = fract(sin(dot(p + vec2(0.5, 0.5), vec2(269.5, 183.3))) * 43758.5453);
    return (h1 + h2) * 0.5 - 0.5;
}

// Burkes dithering approximation
float burkesThreshold(vec2 coord) {
    // Different hash pattern for Burkes style
    vec2 p = coord * 0.3;
    return fract(sin(dot(p, vec2(91.3, 217.8))) * 17943.2173) - 0.5;
}

// Pattern-based dithering using predefined patterns
// Small patterns (2x2 to 4x4) for efficient GPU computation
float patternThreshold(vec2 coord, int patternId) {
    vec2 p = floor(coord);
    
    if (patternId == 0) {
        // Based on "Оберегова смуга" - 2x1 pattern
        int x = int(mod(coord.x, 2.0));
        int y = int(mod(coord.y, 1.0));
        return (x == 0) ? -0.3 : 0.3; // B, R pattern
    } else if (patternId == 1) {
        // Based on "Шахматка Поділля" - 2x2 pattern
        int x = int(mod(coord.x, 2.0));
        int y = int(mod(coord.y, 2.0));
        if (y == 0) {
            return (x == 0) ? -0.4 : 0.4; // B, W
        } else {
            return 0.2; // R, R
        }
    } else if (patternId == 2) {
        // Based on "Козацький хрестик" - 2x2 pattern
        int x = int(mod(coord.x, 2.0));
        int y = int(mod(coord.y, 2.0));
        if (y == 0) {
            return (x == 0) ? 0.2 : 0.4; // R, W
        } else {
            return 0.2; // R, R
        }
    } else if (patternId == 3) {
        // Based on "Чорнобривцева стрічка" - 3x2 pattern
        int x = int(mod(coord.x, 3.0));
        int y = int(mod(coord.y, 2.0));
        if (y == 0) {
            return (x == 1) ? 0.2 : 0.4; // W, R, W
        } else {
            return (x == 1) ? 0.4 : -0.4; // B, W, B
        }
    } else if (patternId == 4) {
        // Based on "Подільська хвилька" - 4x4 pattern
        int x = int(mod(coord.x, 4.0));
        int y = int(mod(coord.y, 4.0));
        // Create wave-like pattern
        float wave = sin(float(x) * 1.5707) * sin(float(y) * 1.5707);
        return wave * 0.3;
    }
    
    // Default fallback
    return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453) - 0.5;
}

vec3 findClosestColor(vec3 color) {
    float minDistance = 999.0;
    vec3 closestColor = u_palette[0];
    
    for (int i = 0; i < 16; i++) {
        float distance = length(color - u_palette[i]);
        if (distance < minDistance) {
            minDistance = distance;
            closestColor = u_palette[i];
        }
    }
    
    return closestColor;
}

void main() {
    // Start with screen coordinates (0,0) to (1,1)
    vec2 screenUV = v_texcoord;
    
    // Handle aspect ratio preservation first
    float screenAspect = u_resolution.x / u_resolution.y;
    vec2 aspectUV = screenUV;
    
    // Calculate the scale needed to fit image in screen while preserving aspect
    if (u_aspect_ratio > screenAspect) {
        // Image is wider than screen - letterbox (black bars top/bottom)
        float scale = screenAspect / u_aspect_ratio;
        aspectUV.y = (aspectUV.y - 0.5) / scale + 0.5;
    } else {
        // Image is taller than screen - pillarbox (black bars left/right)
        float scale = u_aspect_ratio / screenAspect;
        aspectUV.x = (aspectUV.x - 0.5) / scale + 0.5;
    }
    
    // Apply zoom (zoom towards center)
    vec2 zoomedUV = (aspectUV - 0.5) * u_zoom + 0.5;
    
    // Apply pan
    vec2 finalUV = zoomedUV + u_pan;
    
    // Check if we're outside the image bounds
    if (finalUV.x < 0.0 || finalUV.x > 1.0 || finalUV.y < 0.0 || finalUV.y > 1.0) {
        // Black background. The source pass (mode -1) marks it with alpha 0 instead, so the
        // CPU error diffusion leaves it out.
        fragColor = vec4(0.0, 0.0, 0.0, u_dither_mode < 0 ? 0.0 : 1.0);
        return;
    }
    
    // Flip Y coordinate to fix upside-down image
    vec2 flippedUV = vec2(finalUV.x, 1.0 - finalUV.y);
    
    vec3 originalColor = texture(u_texture, flippedUV).rgb;
    if (u_dither_mode < 0) {
        // Source pass for the CPU error diffusion: the fitted colour, not quantised.
        fragColor = vec4(originalColor, 1.0);
        return;
    }
    vec3 finalColor;
    
    vec2 screenCoord = gl_FragCoord.xy;
    float threshold = 0.0;
    
    if (u_dither_mode == 0) {
        // Floyd-Steinberg approximation (simplified for GPU)
        float noise = fract(sin(dot(screenCoord, vec2(12.9898, 78.233))) * 43758.5453);
        threshold = (noise - 0.5) * 0.1;
    } else if (u_dither_mode == 1) {
        // Bayer 4x4 dithering
        threshold = bayerThreshold4x4(screenCoord) * 0.2;
    } else if (u_dither_mode == 2) {
        // Bayer 8x8 dithering (higher quality)
        threshold = bayerThreshold8x8(screenCoord) * 0.15;
    } else if (u_dither_mode == 3) {
        // Blue noise dithering
        threshold = blueNoise(screenCoord) * 0.18;
    } else if (u_dither_mode == 4) {
        // Halftone pattern dithering
        threshold = halftoneThreshold(screenCoord) * 0.25;
    } else if (u_dither_mode == 5) {
        // Random noise dithering
        threshold = randomNoise(screenCoord) * 0.12;
    } else if (u_dither_mode == 6) {
        // Atkinson dithering approximation
        threshold = atkinsonThreshold(screenCoord) * 0.16;
    } else if (u_dither_mode == 7) {
        // Burkes dithering approximation
        threshold = burkesThreshold(screenCoord) * 0.14;
    } else if (u_dither_mode == 8) {
        // Pattern-based dithering from pattern library
        threshold = patternThreshold(screenCoord, u_pattern_id) * 0.2;
    } else {
        // No dithering - nearest color (mode 9)
        threshold = 0.0;
    }
    
    vec3 adjustedColor = originalColor + vec3(threshold);
    finalColor = findClosestColor(adjustedColor);
    
    fragColor = vec4(finalColor, 1.0);
}