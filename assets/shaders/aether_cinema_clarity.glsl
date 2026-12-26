//!HOOK OUTPUT
//!BIND HOOKED
//!DESC Aether OLED Cinema Clarity

// Lightweight OLED cinema finishing pass (runs at OUTPUT post-scaling & post-HDR-tone-mapping):
// 1. Local micro-contrast clarity (wider diagonal footprint, zero ringing)
// 2. Subtle deep-shadow floor cleanup (reduces compressed grey lift without crushing blacks)
// 3. Natural cinema vibrance & subtle warm midtone balance
// Cost: 5 texture taps (<0.35ms GPU at 1080p/4K).

float aether_luma(vec3 c) {
    return dot(c, vec3(0.2126, 0.7152, 0.0722));
}

vec4 hook() {
    vec4 center = HOOKED_texOff(vec2(0.0, 0.0));
    vec3 rgb = center.rgb;

    // Wider 4-diagonal neighborhood for smooth local contrast estimation
    vec3 tl = HOOKED_texOff(vec2(-1.5, -1.5)).rgb;
    vec3 tr = HOOKED_texOff(vec2( 1.5, -1.5)).rgb;
    vec3 bl = HOOKED_texOff(vec2(-1.5,  1.5)).rgb;
    vec3 br = HOOKED_texOff(vec2( 1.5,  1.5)).rgb;

    float l_c = aether_luma(rgb);
    float l_local = (aether_luma(tl) + aether_luma(tr) + aether_luma(bl) + aether_luma(br) + l_c) * 0.2;

    // Protect deep shadows and specular highlights from clipping
    float midtone_mask = smoothstep(0.03, 0.22, l_c) * (1.0 - smoothstep(0.78, 0.98, l_c));
    float detail = clamp(l_c - l_local, -0.18, 0.18);
    float l_boosted = clamp(l_c + detail * 0.28 * midtone_mask, 0.0, 1.0);

    // Gentle OLED shadow floor tightening for compressed streaming sources
    float shadow_clean = smoothstep(0.0, 0.14, l_boosted);
    float l_final = mix(l_boosted * 0.90, l_boosted, shadow_clean);

    // Ratio-preserving luminance re-projection keeps hues accurate
    float l_ratio = (l_c > 1e-4) ? (l_final / l_c) : 1.0;
    vec3 out_rgb = clamp(rgb * clamp(l_ratio, 0.75, 1.35), 0.0, 1.0);

    // Subtle cinema vibrance: gently lifts muted midtones without oversaturating skin/reds
    float c_max = max(out_rgb.r, max(out_rgb.g, out_rgb.b));
    float c_min = min(out_rgb.r, min(out_rgb.g, out_rgb.b));
    float sat = c_max - c_min;
    float vib_amount = 0.085 * (1.0 - sat) * midtone_mask;
    vec3 luma_vec = vec3(aether_luma(out_rgb));
    out_rgb = mix(luma_vec, out_rgb, 1.0 + vib_amount);

    // Very subtle warm cinema highlight kiss (D65 cinema feel)
    vec3 warm_tint = vec3(1.012, 1.003, 0.986);
    out_rgb = mix(out_rgb, out_rgb * warm_tint, midtone_mask * 0.45);

    return vec4(clamp(out_rgb, 0.0, 1.0), center.a);
}
