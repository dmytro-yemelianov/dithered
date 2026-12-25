// Random noise function
#ifndef UTILS_RANDOM_GLSL
#define UTILS_RANDOM_GLSL

float rand(vec2 co) {
    return fract(sin(dot(co.xy, vec2(12.9898, 78.233))) * 43758.5453);
}

#endif // UTILS_RANDOM_GLSL