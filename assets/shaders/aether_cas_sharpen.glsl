//!HOOK OUTPUT
//!BIND HOOKED
//!DESC Aether AMD FidelityFX CAS Sharpen

// Fast single-pass Contrast Adaptive Sharpening inspired by AMD FidelityFX CAS.
// Runs at OUTPUT (post-scaling & post-HDR-tone-mapping in normalized display RGB)
// so both SDR and HDR10/Dolby Vision streams sharpen cleanly without clipping.
// Cost: 5 texture taps (<0.3ms GPU at 1080p/4K).

vec4 hook() {
    const float SHARPNESS = 0.78;

    vec4 center = HOOKED_texOff(vec2(0.0, 0.0));
    vec3 e = center.rgb;
    vec3 b = HOOKED_texOff(vec2( 0.0, -1.0)).rgb;
    vec3 d = HOOKED_texOff(vec2(-1.0,  0.0)).rgb;
    vec3 f = HOOKED_texOff(vec2( 1.0,  0.0)).rgb;
    vec3 h = HOOKED_texOff(vec2( 0.0,  1.0)).rgb;

    // 5-tap cross soft min/max bounds
    vec3 mn = min(min(min(d, e), min(f, b)), h);
    vec3 mx = max(max(max(d, e), max(f, b)), h);

    // Contrast-adaptive gain: high on subtle detail, near-zero on already sharp edges
    vec3 rcp_mx = vec3(1.0) / max(mx, vec3(1e-5));
    vec3 amp = clamp(min(mn, vec3(1.0) - mx) * rcp_mx, 0.0, 1.0);
    amp = sqrt(amp);

    // Negative filter lobe scaled by sharpness setting
    float peak = -1.0 / mix(8.0, 5.0, SHARPNESS);
    vec3 w = amp * peak;
    vec3 rcp_w = vec3(1.0) / max(vec3(1.0) + 4.0 * w, vec3(1e-5));

    vec3 sharpened = clamp(((b + d + f + h) * w + e) * rcp_w, 0.0, 1.0);
    return vec4(sharpened, center.a);
}
