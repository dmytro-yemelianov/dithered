#version 330 core

// Original voxel wireframe effect (no third-party code). Traverses a 3D grid with DDA,
// fills cells using value noise as terrain, and renders wireframe edges with glow.

uniform vec2 u_resolution;
uniform float u_time;
uniform sampler2D iChannel0;

// Controls
uniform float u_speed;            // camera motion speed
uniform float u_zoom;             // FOV factor
uniform float u_cam_height;       // camera base height
uniform float u_cam_amp;          // camera path amplitude
uniform float u_line_thickness;   // base line thickness in voxel local space
uniform float u_line_glow;        // glow intensity
uniform float u_brightness;       // overall brightness
uniform float u_input_mix;        // input blending
uniform float u_noise_scale;      // noise frequency
uniform float u_noise_threshold;  // occupancy threshold
uniform float u_tile;             // tiling size (world units)
uniform int   u_steps;            // max DDA steps

in vec2 v_texcoord;
out vec4 fragColor;

// Simple hash and value noise
float hash31(vec3 p){
    p = fract(p * vec3(0.1031, 0.11369, 0.13787));
    p += dot(p, p.yzx + 19.19);
    return fract((p.x + p.y) * p.z);
}

float valueNoise(vec3 p){
    vec3 i = floor(p);
    vec3 f = fract(p);
    f = f*f*(3.0-2.0*f);
    float n000 = hash31(i + vec3(0,0,0));
    float n100 = hash31(i + vec3(1,0,0));
    float n010 = hash31(i + vec3(0,1,0));
    float n110 = hash31(i + vec3(1,1,0));
    float n001 = hash31(i + vec3(0,0,1));
    float n101 = hash31(i + vec3(1,0,1));
    float n011 = hash31(i + vec3(0,1,1));
    float n111 = hash31(i + vec3(1,1,1));
    float nx00 = mix(n000, n100, f.x);
    float nx10 = mix(n010, n110, f.x);
    float nx01 = mix(n001, n101, f.x);
    float nx11 = mix(n011, n111, f.x);
    float nxy0 = mix(nx00, nx10, f.y);
    float nxy1 = mix(nx01, nx11, f.y);
    return mix(nxy0, nxy1, f.z);
}

// Occupancy function for a voxel at integer coord c
bool voxelSolid(ivec3 c, float time, float noiseScale, float threshold, float tile){
    vec3 pc = (vec3(c) + vec3(0.5)) / max(tile, 0.001);
    float h = valueNoise(pc * noiseScale + vec3(0.0, time * 0.15, 0.0));
    // Simple terrain: keep voxels whose height exceeds a threshold minus altitude falloff
    float alt = float(c.y) / (tile * 0.5);
    float t = threshold - 0.25 * alt;
    return h > t;
}

// DDA traversal. Returns hit info and param t when a solid cell is found
bool ddaTraverse(vec3 ro, vec3 rd, int maxSteps, out float tHit, out ivec3 cellHit){
    vec3 pos = floor(ro);
    ivec3 cell = ivec3(pos);
    vec3 rSign = sign(rd);
    vec3 invRd = 1.0 / max(abs(rd), vec3(1e-4));
    vec3 tMax = ((pos + 0.5 + 0.5 * rSign) - ro) * (invRd * rSign);
    vec3 tDelta = invRd;
    tHit = 0.0;
    for(int i=0;i<1024;i++){
        if(i>=maxSteps) break;
        // Advance to next cell boundary
        if(tMax.x < tMax.y){
            if(tMax.x < tMax.z){ cell.x += int(rSign.x); tHit = tMax.x; tMax.x += tDelta.x; }
            else{ cell.z += int(rSign.z); tHit = tMax.z; tMax.z += tDelta.z; }
        } else {
            if(tMax.y < tMax.z){ cell.y += int(rSign.y); tHit = tMax.y; tMax.y += tDelta.y; }
            else{ cell.z += int(rSign.z); tHit = tMax.z; tMax.z += tDelta.z; }
        }
        cellHit = cell;
        return true; // caller will decide if it is solid; we report the stepped cell
    }
    return false;
}

float wireIntensity(vec3 localPos, float thickness){
    // localPos in [0,1)^3 within voxel
    float dx = min(localPos.x, 1.0 - localPos.x);
    float dy = min(localPos.y, 1.0 - localPos.y);
    float dz = min(localPos.z, 1.0 - localPos.z);
    float dEdge = min(dx, min(dy, dz));
    return smoothstep(thickness, 0.0, dEdge);
}

void main(){
    vec2 fragCoord = v_texcoord * u_resolution;
    float speed      = (u_speed == 0.0) ? 1.0 : u_speed;
    float zoom       = (u_zoom == 0.0) ? 2.5 : u_zoom;
    float camH       = (u_cam_height == 0.0) ? 18.0 : u_cam_height;
    float camAmp     = (u_cam_amp == 0.0) ? 4.0 : u_cam_amp;
    float thickness  = (u_line_thickness == 0.0) ? 0.06 : u_line_thickness;
    float glow       = (u_line_glow == 0.0) ? 1.5 : u_line_glow;
    float bright     = (u_brightness == 0.0) ? 1.0 : u_brightness;
    float mixIn      = clamp(u_input_mix, 0.0, 1.0);
    float nscale     = (u_noise_scale == 0.0) ? 2.5 : u_noise_scale;
    float nthr       = (u_noise_threshold == 0.0) ? 0.45 : u_noise_threshold;
    float tile       = (u_tile == 0.0) ? 64.0 : u_tile;
    int   steps      = (u_steps <= 0) ? 96 : u_steps;

    // Camera path and ray
    vec2 p = (2.0 * fragCoord - u_resolution) / max(u_resolution.y, 1.0);
    float t = u_time * speed;
    vec2 path = 100.0 * sin(0.02 * t * vec2(1.0, 1.2) + vec2(0.1, 0.9));
    path += 50.0 * sin(0.04 * t * vec2(1.3, 1.0) + vec2(1.0, 4.5));
    vec3 ro = vec3(path.x, camH + camAmp * sin(0.05 * t), path.y);

    // Simple camera towards forward on path
    vec2 pathNext = 100.0 * sin(0.02 * (t + 5.0) * vec2(1.0, 1.2) + vec2(0.1, 0.9));
    pathNext += 50.0 * sin(0.04 * (t + 5.0) * vec2(1.3, 1.0) + vec2(1.0, 4.5));
    vec3 ta = vec3(pathNext.x, camH, pathNext.y) - vec3(0.0, 6.0, 0.0);
    vec3 fw = normalize(ta - ro);
    vec3 rt = normalize(cross(fw, vec3(0.0,1.0,0.0)));
    vec3 up = normalize(cross(rt, fw));
    vec3 rd = normalize(rt * p.x + up * p.y - fw * zoom);

    // DDA traversal and wireframe rendering
    vec3 col = vec3(0.0);
    vec3 pos = ro;
    ivec3 cell; float tcell;
    float accum = 0.0;
    for(int i=0;i<1024;i++){
        if(i>=steps) break;
        if(!ddaTraverse(pos, rd, 1, tcell, cell)) break;
        pos = pos + rd * max(tcell, 1e-4);
        // Occupancy check
        if(voxelSolid(cell, t, nscale, nthr, tile)){
            vec3 hit = pos;
            vec3 local = fract(hit);
            float w = wireIntensity(local, thickness);
            float g = pow(w, 0.5) * glow;
            col += vec3(0.5, 0.9, 1.5) * g;
            accum += w;
        }
    }

    // Tone and vignette
    vec2 q = fragCoord / max(u_resolution, vec2(1.0));
    float vig = 0.5 + 0.5 * pow(16.0 * q.x*q.y * (1.0-q.x) * (1.0-q.y), 0.1);
    vec3 shaderColor = clamp(col * 0.4 * bright * vig, 0.0, 1.0);

    vec3 inputColor = texture(iChannel0, v_texcoord).rgb;
    vec3 outColor = mix(shaderColor, inputColor, mixIn);
    fragColor = vec4(outColor, 1.0);
}


