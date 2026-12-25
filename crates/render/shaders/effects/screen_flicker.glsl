// Screen flicker (unstable brightness levels)
float screenFlicker(float time, float strength) {
    float flicker1 = sin(time * 15.0) * 0.05;
    float flicker2 = sin(time * 3.7 + 1.2) * 0.08;
    float flicker3 = sin(time * 0.8 + 2.5) * 0.12;
    float powerDrop = step(0.95, sin(time * 2.3 + 3.7)) * -0.3;
    float totalFlicker = (flicker1 + flicker2 + flicker3 + powerDrop) * strength;
    return 1.0 + totalFlicker;
}
