#version 330 core

// Uniforms
uniform sampler2D u_pixel_texture;
uniform vec2 u_resolution;
uniform ivec2 u_source_resolution; // original pixel buffer resolution
uniform float u_time;

// Effect toggles
uniform bool u_enable_scanlines;
uniform int u_scanlines_mode;
uniform bool u_enable_pillow;
uniform bool u_enable_vignette;
uniform bool u_enable_glass;
uniform bool u_enable_noise;
uniform bool u_enable_analog;
uniform bool u_enable_afterglow;
uniform bool u_enable_wiggling;
uniform bool u_enable_pixel_separation;
uniform int u_pixel_separation_mode;
uniform bool u_enable_chromatic_aberration;
uniform bool u_enable_screen_flicker;
uniform bool u_enable_rolling_bars;
uniform bool u_enable_frame_ghosting;
uniform bool u_enable_vhs_tracking;
uniform bool u_enable_rf_interference;
uniform bool u_enable_dropout_lines;
uniform bool u_enable_color_bleeding;
uniform bool u_enable_bloom_glow;
uniform bool u_enable_screen_burnin;
uniform bool u_enable_interlacing;
// Master toggle for tape-style screen effects
uniform bool u_old_screen_enabled;

// Tape-specific effect toggles
uniform bool u_enable_tape_desync;
uniform bool u_enable_horizontal_sync_loss;
uniform bool u_enable_tape_speed_variation;  // Not used in visual shader
uniform bool u_enable_tracking_lines;
uniform bool u_enable_chroma_shift;
uniform bool u_enable_head_clogging;

// Textures
uniform sampler2D u_afterglow_texture;
uniform sampler2D u_ghosting_texture;
uniform sampler2D u_burnin_texture;

// Effect strengths
uniform float u_scanline_intensity;
uniform float u_pillow_strength;
uniform float u_vignette_strength;
uniform float u_glass_strength;
uniform float u_noise_strength;
uniform float u_analog_strength;
uniform float u_afterglow_strength;
uniform float u_wiggling_strength;
uniform float u_pixel_separation_strength;

// Matrix display uniforms
uniform float u_matrix_spacing;
uniform vec3 u_matrix_background_color;
uniform bool u_matrix_inner_square_enabled;
uniform float u_matrix_inner_square_size;

uniform float u_chromatic_aberration_strength;
uniform float u_screen_flicker_strength;
uniform float u_rolling_bars_strength;
uniform float u_frame_ghosting_strength;
uniform float u_vhs_tracking_strength;
uniform float u_rf_interference_strength;
uniform float u_dropout_lines_strength;
uniform float u_color_bleeding_strength;
uniform float u_bloom_glow_strength;
uniform float u_screen_burnin_strength;
uniform float u_interlacing_strength;

// Tape-specific effect strengths and parameters
uniform float u_tape_desync_strength;
uniform float u_tape_desync_offset;
uniform float u_horizontal_sync_loss_strength;
uniform float u_horizontal_sync_loss_offset;
uniform float u_tape_speed_variation_strength;  // Not used in visual shader
uniform float u_tracking_lines_strength;
uniform float u_tracking_lines_position;
uniform float u_chroma_shift_strength;
uniform float u_chroma_shift_horizontal;
uniform float u_chroma_shift_vertical;
uniform float u_head_clogging_strength;

in vec2 v_texcoord;
out vec4 fragColor;

// Include utility functions
#include "utils/random.glsl"
#include "utils/tv_noise.glsl"

// Include effect functions
#include "effects/chromatic_aberration.glsl"
#include "effects/screen_flicker.glsl"
#include "effects/rolling_bars.glsl"
#include "effects/frame_ghosting.glsl"
#include "effects/vhs_tracking.glsl"
#include "effects/rf_interference.glsl"
#include "effects/dropout_lines.glsl"
#include "effects/color_bleeding.glsl"
#include "effects/bloom_glow.glsl"
#include "effects/screen_burnin.glsl"
#include "effects/interlacing.glsl"
// Demo overlay effect removed from effects pipeline; moved to shader assets.

// Analog artifacts (color bleeding, ghosting)
vec3 analogArtifacts(sampler2D tex, vec2 uv, float time, float strength) {
    vec3 color = texture(tex, uv).rgb;
    
    // Horizontal color bleeding/ghosting
    float offset = 0.002 * strength;
    vec3 ghost1 = texture(tex, uv + vec2(offset, 0.0)).rgb * 0.3;
    vec3 ghost2 = texture(tex, uv - vec2(offset, 0.0)).rgb * 0.2;
    
    // Chroma shift (separate R, G, B channels slightly)
    float chromaShift = 0.001 * strength;
    float r = texture(tex, uv + vec2(chromaShift, 0.0)).r;
    float g = texture(tex, uv).g;
    float b = texture(tex, uv - vec2(chromaShift, 0.0)).b;
    vec3 chromaColor = vec3(r, g, b);
    
    // Signal interference (horizontal rolling bars)
    float interference = sin(uv.y * 100.0 + time * 20.0) * 0.02 * strength;
    
    // Combine effects
    color = mix(color, chromaColor, 0.5);
    color += ghost1 + ghost2;
    color += vec3(interference);
    
    // Analog saturation/contrast variations
    float analogMod = sin(time * 3.0 + uv.y * 50.0) * 0.1 * strength;
    color = mix(color, color * 1.2, analogMod);
    
    return color;
}

// Sample the source with chromatic aberration and/or analog artifacts
vec3 sampleSource(vec2 uv) {
    vec3 color;
    if (u_old_screen_enabled && u_enable_chromatic_aberration && u_enable_analog) {
        // Apply both effects: chromatic aberration first, then analog artifacts
        color = chromaticAberration(u_pixel_texture, uv, u_chromatic_aberration_strength);
        // Note: analog artifacts would need to be applied to the already aberrated color
        // For now, just use chromatic aberration when both are enabled
    } else if (u_old_screen_enabled && u_enable_chromatic_aberration) {
        color = chromaticAberration(u_pixel_texture, uv, u_chromatic_aberration_strength);
    } else if (u_old_screen_enabled && u_enable_analog) {
        color = analogArtifacts(u_pixel_texture, uv, u_time, u_analog_strength);
    } else {
        color = texture(u_pixel_texture, uv).rgb;
    }
    return color;
}

// Tape transport errors: vertical desync drift and horizontal sync loss shift the
// coordinate, wrapping around like a looping tape signal
vec2 tapeTransport(vec2 uv) {
    if (u_old_screen_enabled && u_enable_tape_desync) {
        uv.y += u_tape_desync_offset / u_resolution.y;
        if (uv.y > 1.0) uv.y -= 1.0;
        if (uv.y < 0.0) uv.y += 1.0;
    }
    if (u_old_screen_enabled && u_enable_horizontal_sync_loss) {
        uv.x += u_horizontal_sync_loss_offset / u_resolution.x;
        if (uv.x > 1.0) uv.x -= 1.0;
        if (uv.x < 0.0) uv.x += 1.0;
    }
    return uv;
}

void main() {
    vec2 uv = v_texcoord;
    
    // Ensure tape effect uniforms are not optimized away by compiler
    // When master is disabled, do not inject any UV bias at all
    if (u_old_screen_enabled) {
        uv += (u_tape_desync_strength + u_horizontal_sync_loss_strength + 
               u_tape_speed_variation_strength + u_tracking_lines_strength + 
               u_chroma_shift_strength + u_head_clogging_strength +
               u_tape_desync_offset + u_horizontal_sync_loss_offset +
               u_tracking_lines_position + u_chroma_shift_horizontal + 
               u_chroma_shift_vertical) * 0.0000001;
    }


    // Ensure matrix/pixel-separation uniforms are not optimized away by compiler
    uv += (
        u_matrix_spacing +
        u_matrix_inner_square_size +
        float(u_pixel_separation_mode) +
        u_pixel_separation_strength +
        (u_matrix_inner_square_enabled ? 1.0 : 0.0) +
        (u_matrix_background_color.r + u_matrix_background_color.g + u_matrix_background_color.b)
    ) * 0.0000001;
    

    // Pillow distortion (barrel/pincushion distortion) - Applied first to create curved coordinate space
    if (u_enable_pillow) {
        vec2 center = vec2(0.5, 0.5);
        vec2 delta = uv - center;
        float distance = length(delta);
        float distortion = 1.0 + u_pillow_strength * distance * distance;
        uv = center + delta * distortion;
        
        // Clamp to valid texture coordinates
        if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
            fragColor = vec4(0.0, 0.0, 0.0, 1.0);
            return;
        }
    }
    
    // Tape desync / horizontal sync loss displace the sampling UV (inside the pillow-distorted
    // space) before anything is sampled, so all later effects still apply on top
    uv = tapeTransport(uv);
    
    // VHS tracking errors (now applied within pillow-distorted coordinate space)
    if (u_old_screen_enabled && u_enable_vhs_tracking) {
        uv = vhsTracking(uv, u_time, u_vhs_tracking_strength, u_resolution);
        
        // Handle tracking errors that push UV outside bounds
        if (uv.x < 0.0 || uv.x > 1.0) {
            // Create signal loss/noise effect
            float noise = rand(vec2(uv.y, u_time));
            fragColor = vec4(vec3(noise * 0.2), 1.0);
            return;
        }
    }
    
    // Analog wiggling (now applied within pillow-distorted coordinate space)
    if (u_old_screen_enabled && u_enable_wiggling) {
        // Create horizontal displacement that varies by line and time
        float line = uv.y * u_resolution.y;
        
        // Multiple frequency interference patterns
        float wiggle1 = sin(u_time * 3.0 + line * 0.1) * 0.003;
        float wiggle2 = sin(u_time * 7.0 + line * 0.05) * 0.002;
        float wiggle3 = sin(u_time * 1.5 + line * 0.2) * 0.001;
        
        // Random horizontal sync issues
        float syncProblem = sin(u_time * 2.0 + line * 0.01) * 0.005;
        
        // Occasional strong displacement (like signal drop-out)
        float dropout = step(0.98, sin(u_time * 0.8 + line * 0.003)) * 0.02;
        
        // Combine all wiggling effects
        float totalWiggle = (wiggle1 + wiggle2 + wiggle3 + syncProblem + dropout) * u_wiggling_strength;
        
        uv.x += totalWiggle;
        
        // Handle edge cases where wiggling pushes UV outside bounds
        if (uv.x < 0.0 || uv.x > 1.0) {
            // Create signal loss effect (darker color with noise)
            float noise = rand(vec2(uv.y, u_time));
            fragColor = vec4(vec3(noise * 0.1), 1.0);
            return;
        }
    }
    
    // Sample the base color with chromatic aberration and/or analog artifacts
    vec3 color = sampleSource(uv);
    
    // Chroma shift (tape chroma misalignment): re-sample R and B at shifted coordinates
    // through the same source path, before any other effect runs
    if (u_old_screen_enabled && u_enable_chroma_shift) {
        float horizontalShift = u_chroma_shift_horizontal / u_resolution.x * u_chroma_shift_strength;
        float verticalShift = u_chroma_shift_vertical / u_resolution.y * u_chroma_shift_strength;
        
        color.r = sampleSource(uv + vec2(horizontalShift, verticalShift)).r;
        color.b = sampleSource(uv - vec2(horizontalShift, -verticalShift)).b;
    }

    // Color bleeding (NTSC/PAL artifacts): only the difference it makes is added, so the effects
    // above stay (the Python shader overwrote them). It comes before pixel separation, which
    // masks the bled colour like any other signal.
    if (u_old_screen_enabled && u_enable_color_bleeding) {
        color += colorBleeding(u_pixel_texture, uv, u_color_bleeding_strength, u_resolution) - texture(u_pixel_texture, uv).rgb;
    }
    
    // MOVED: Pixel separation effects (simulate different screen types)
    // Applied here so that distortion effects (pillow, wiggling, VHS) can affect the matrix pattern
    if (u_old_screen_enabled && u_enable_pixel_separation) {
        // Compute per-source-pixel fractional coords in the (possibly distorted) UV space
        vec2 srcRes = vec2(u_source_resolution);
        vec2 withinPixel = fract(uv * srcRes);
        // Convert desired border thickness from screen pixels to fractional-per-source-pixel
        vec2 scale = u_resolution / srcRes; // screen px per source px in each axis
        float borderPx = clamp(u_pixel_separation_strength, 0.0, 1.0) * 1.5; // up to ~1.5 screen px
        vec2 t = borderPx / max(scale, vec2(1.0));
        float pixelMask = 1.0;
        
        if (u_pixel_separation_mode == 1) {
            // Pixel Borders - crisp borders coincident with source pixel boundaries
            float edge = (withinPixel.x < t.x || withinPixel.x > 1.0 - t.x ||
                          withinPixel.y < t.y || withinPixel.y > 1.0 - t.y) ? 1.0 : 0.0;
            // Darken borders proportionally to strength
            pixelMask = mix(1.0, 1.0 - clamp(u_pixel_separation_strength * 1.0, 0.0, 1.0), edge);
            
        } else if (u_pixel_separation_mode == 2) {
            // CRT Dots anchored per source pixel
            vec2 p = withinPixel - 0.5;
            float r = length(p);
            float dotMask = smoothstep(0.45, 0.35, r);
            pixelMask = mix(1.0 - u_pixel_separation_strength, 1.0, dotMask);
            
        } else if (u_pixel_separation_mode == 3) {
            // Retro Square gaps around each source pixel
            float edgeX = (withinPixel.x < t.x || withinPixel.x > 1.0 - t.x) ? 1.0 : 0.0;
            float edgeY = (withinPixel.y < t.y || withinPixel.y > 1.0 - t.y) ? 1.0 : 0.0;
            float edge = max(edgeX, edgeY);
            pixelMask = mix(1.0, 1.0 - u_pixel_separation_strength * 0.8, edge);
            
        } else if (u_pixel_separation_mode == 4) {
            // Tetris Matrix - square pixels with inner squares and custom spacing
            // Base on per-pixel local coords for tight alignment
            float pixelSize = 1.0; // withinPixel is already 0..1
            vec2 pixelCenter = withinPixel - 0.5;
            float outerSize = 0.4;
            if (abs(pixelCenter.x) > outerSize || abs(pixelCenter.y) > outerSize) {
                // Background color
                color = u_matrix_background_color;
                pixelMask = 1.0;
            } else if (u_matrix_inner_square_enabled) {
                // Inner square effect
                float innerSize = outerSize * u_matrix_inner_square_size;
                if (abs(pixelCenter.x) < innerSize && abs(pixelCenter.y) < innerSize) {
                    pixelMask = 1.0; // Keep original color in inner square
                } else {
                    pixelMask = 0.7; // Dim the border area
                }
            }
            
        } else if (u_pixel_separation_mode == 5) {
            // LED Matrix - circular pixels with custom spacing and background
            vec2 pixelCenter = withinPixel - 0.5;
            float distanceFromCenter = length(pixelCenter);
            
            float maxRadius = 0.35;
            if (distanceFromCenter > maxRadius) {
                // Background color
                color = u_matrix_background_color;
                pixelMask = 1.0;
            } else {
                // Circular LED with smooth falloff
                float ledMask = smoothstep(maxRadius, maxRadius * 0.8, distanceFromCenter);
                pixelMask = mix(0.3, 1.0, ledMask);
                
                if (u_matrix_inner_square_enabled) {
                    // Add bright center for LED effect
                    float centerRadius = maxRadius * u_matrix_inner_square_size * 0.5;
                    float centerBrightness = smoothstep(centerRadius, 0.0, distanceFromCenter);
                    pixelMask += centerBrightness * 0.5;
                }
            }
            
        } else if (u_pixel_separation_mode == 6) {
            // Gameboy Matrix - square pixels with rounded corners and green tint
            vec2 pixelCenter = withinPixel - 0.5;
            
            float cornerRadius = 0.15;
            float outerSize = 0.35;
            
            // Calculate distance to rounded square
            vec2 cornerDist = max(abs(pixelCenter) - outerSize + cornerRadius, 0.0);
            float roundedSquareDist = length(cornerDist) + min(max(abs(pixelCenter).x - outerSize + cornerRadius, 
                                                                  abs(pixelCenter).y - outerSize + cornerRadius), 0.0) - cornerRadius;
            
            if (roundedSquareDist > 0.0) {
                // Gameboy-style background (dark green)
                color = u_matrix_background_color.g > 0.1 ? u_matrix_background_color : vec3(0.0, 0.1, 0.0);
                pixelMask = 1.0;
            } else {
                // Inner area - apply gameboy-style color mapping if enabled
                pixelMask = 1.0;
                if (u_matrix_inner_square_enabled) {
                    // Add subtle inner shading for authentic gameboy look
                    float innerDist = max(abs(pixelCenter).x, abs(pixelCenter).y) / outerSize;
                    pixelMask = mix(1.0, 0.85, innerDist * u_matrix_inner_square_size);
                }
            }
        }
        
        color *= pixelMask;
    }
    
    // After-glow effect (phosphor persistence)
    if (u_old_screen_enabled && u_enable_afterglow) {
        vec3 afterglow = texture(u_afterglow_texture, uv).rgb;
        // Mix current frame with decaying previous frames
        color = max(color, afterglow * u_afterglow_strength);
    }
    
    // Frame ghosting (motion blur trails)
    if (u_old_screen_enabled && u_enable_frame_ghosting) {
        color = frameGhosting(color, uv, u_frame_ghosting_strength, u_ghosting_texture);
    }
    
    // Video noise
    if (u_old_screen_enabled && u_enable_noise) {
        float noise = tvNoise(v_texcoord, u_time);
        // Mix noise into the color
        color = mix(color, vec3(noise), u_noise_strength * 0.1);
        
        // Add some grain
        float grain = (rand(v_texcoord + u_time) - 0.5) * u_noise_strength * 0.3;
        color += vec3(grain);
    }
    
    // Rolling bars interference
    if (u_old_screen_enabled && u_enable_rolling_bars) {
        color = rollingBars(color, v_texcoord, u_time, u_rolling_bars_strength);
    }
    
    // RF interference (diagonal patterns)
    if (u_old_screen_enabled && u_enable_rf_interference) {
        color = rfInterference(color, v_texcoord, u_time, u_rf_interference_strength);
    }
    
    // Dropout lines (missing scan lines)
    if (u_old_screen_enabled && u_enable_dropout_lines) {
        color = dropoutLines(color, v_texcoord, u_time, u_dropout_lines_strength, u_resolution);
    }
    
    // Interlacing effect (applied before other effects for proper field simulation)
    if (u_old_screen_enabled && u_enable_interlacing) {
        color = interlacing(color, v_texcoord, u_time, u_interlacing_strength, u_resolution);
    }
    
    // Scanlines effect
    if (u_old_screen_enabled && u_enable_scanlines) {
        if (u_scanlines_mode == 1) {
            // Light scanlines (original method)
            float scanline = sin(v_texcoord.y * u_resolution.y * 2.0) * 0.5 + 0.5;
            float scanlineEffect = mix(1.0, scanline, u_scanline_intensity);
            color *= scanlineEffect;
        } else if (u_scanlines_mode == 2) {
            // Intensive scanlines (even/odd lines) - based on screen pixel position
            float screenY = gl_FragCoord.y;
            int lineNumber = int(floor(screenY));
            
            // Even lines are darker, odd lines are normal
            if (lineNumber % 2 == 0) {
                color *= 0.25;  // Much darker for even lines
            }
            // Odd lines remain at full brightness
        }
    }
    
    // Bloom/Glow effect (bright pixels bleed) - applied to processed color
    if (u_old_screen_enabled && u_enable_bloom_glow) {
        // Apply bloom using the already processed color instead of the original texture
        // This ensures bloom works with all other effects
        color = bloomGlowProcessed(color, v_texcoord, u_bloom_glow_strength, u_resolution);
    }
    
    // Screen burn-in (permanent ghost images)
    if (u_old_screen_enabled && u_enable_screen_burnin) {
        color = screenBurnin(color, v_texcoord, u_screen_burnin_strength, u_burnin_texture);
    }
    
    // Vignette effect
    if (u_enable_vignette) {
        vec2 center = vec2(0.5, 0.5);
        float distance = length(v_texcoord - center);
        float vignette = 1.0 - smoothstep(0.3, 0.8, distance * u_vignette_strength);
        color *= vignette;
    }
    
    // Glass glossiness effect (subtle reflection/highlight)
    if (u_enable_glass) {
        vec2 center = vec2(0.5, 0.3);  // Highlight position
        float dist = length(v_texcoord - center);
        float highlight = exp(-dist * 8.0) * u_glass_strength;
        
        // Add animated glint
        float glint = sin(u_time * 2.0 + v_texcoord.x * 10.0) * 0.1 + 0.9;
        highlight *= glint;
        
        color += vec3(highlight * 0.3, highlight * 0.4, highlight * 0.5);
    }
    
    
    // Tape overlay effects follow the tape position (desync / sync loss applied above to the sampling UV)
    vec2 tapeUV = tapeTransport(v_texcoord);
    
    // VHS tracking lines (moving horizontal noise bands)
    if (u_old_screen_enabled && u_enable_tracking_lines) {
        float trackingLine = abs(sin((tapeUV.y + u_tracking_lines_position) * 50.0));
        if (trackingLine > 0.95) {
            float noise = rand(vec2(tapeUV.y * 100.0, u_time));
            color = mix(color, vec3(noise), u_tracking_lines_strength * 0.3);
        }
    }
    
    // Head clogging simulation (periodic interference bands)
    if (u_old_screen_enabled && u_enable_head_clogging) {
        float band1 = step(0.98, sin(tapeUV.y * 30.0 + u_time * 0.1));
        float band2 = step(0.98, sin(tapeUV.y * 45.0 + u_time * 0.15));
        float band3 = step(0.98, sin(tapeUV.y * 60.0 + u_time * 0.2));
        
        float interference = (band1 + band2 + band3) * u_head_clogging_strength;
        if (interference > 0.0) {
            float noise = rand(vec2(tapeUV.y * 200.0, u_time * 10.0));
            color = mix(color, vec3(noise * 0.5), interference * 0.4);
        }
    }
    
    // Screen flicker (applied last to affect entire screen)
    if (u_enable_screen_flicker) {
        float flickerMultiplier = screenFlicker(u_time, u_screen_flicker_strength);
        color *= flickerMultiplier;
    }

    // Demo wireframe overlay removed from this shader. See shader asset player.
    
    fragColor = vec4(color, 1.0);
}