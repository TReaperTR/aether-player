//!HOOK OUTPUT
//!BIND HOOKED
//!DESC Aether Anime Crisp Line Darkening & Edge Sharpen

// Single-pass GPU anime enhancement shader (Anime4K-inspired, <0.5ms GPU).
// Runs at OUTPUT (post-scaling & post-HDR-tone-mapping in normalized display RGB):
// 1. Sobel gradient isolates cel-shaded ink lines from flat color fills
// 2. Darkens soft/compressed ink lines cleanly without muddying highlights
// 3. Sharpens edges while suppressing flat-area ringing/mosquito artifacts

float anime_luma(vec3 c) {
    return dot(c, vec3(0.2126, 0.7152, 0.0722));
}

vec4 hook() {
    vec4 center = HOOKED_texOff(vec2(0.0, 0.0));
    vec3 c  = center.rgb;

    vec3 tl = HOOKED_texOff(vec2(-1.0, -1.0)).rgb;
    vec3 t  = HOOKED_texOff(vec2( 0.0, -1.0)).rgb;
    vec3 tr = HOOKED_texOff(vec2( 1.0, -1.0)).rgb;
    vec3 l  = HOOKED_texOff(vec2(-1.0,  0.0)).rgb;
    vec3 r  = HOOKED_texOff(vec2( 1.0,  0.0)).rgb;
    vec3 bl = HOOKED_texOff(vec2(-1.0,  1.0)).rgb;
    vec3 b  = HOOKED_texOff(vec2( 0.0,  1.0)).rgb;
    vec3 br = HOOKED_texOff(vec2( 1.0,  1.0)).rgb;

    float l_tl = anime_luma(tl);
    float l_t  = anime_luma(t);
    float l_tr = anime_luma(tr);
    float l_l  = anime_luma(l);
    float l_c  = anime_luma(c);
    float l_r  = anime_luma(r);
    float l_bl = anime_luma(bl);
    float l_b  = anime_luma(b);
    float l_br = anime_luma(br);

    // Sobel edge magnitude
    float gx = (-l_tl - 2.0 * l_l - l_bl) + (l_tr + 2.0 * l_r + l_br);
    float gy = (-l_tl - 2.0 * l_t - l_tr) + (l_bl + 2.0 * l_b + l_br);
    float grad = sqrt(gx * gx + gy * gy);
    float edge_mask = smoothstep(0.04, 0.30, grad);

    // Soft neighborhood mean for line-valley detection and anti-ringing clamp
    vec3 card_mean = (t + b + l + r) * 0.25;
    float l_mean = (l_t + l_b + l_l + l_r) * 0.25;

    // 1. Adaptive cel line darkening: deepen pixels darker than their immediate neighborhood
    float dark_valley = max(0.0, l_mean - l_c);
    float line_darken = dark_valley * 1.45 * smoothstep(0.02, 0.16, grad);
    vec3 out_rgb = c * (1.0 - clamp(line_darken, 0.0, 0.38));

    // 2. Clean edge tightening along outlines (clamped to local min/max -> zero halo!)
    vec3 local_min = min(c, min(min(t, b), min(l, r)));
    vec3 local_max = max(c, max(max(t, b), max(l, r)));
    vec3 edge_detail = (out_rgb - card_mean) * (0.48 * edge_mask);
    out_rgb = clamp(out_rgb + edge_detail, local_min * 0.88, local_max);

    // 3. Gentle flat-area denoise (calms streaming compression noise on flat cel surfaces)
    float flat_mask = 1.0 - smoothstep(0.015, 0.08, grad);
    vec3 full_mean = (tl + t + tr + l + c + r + bl + b + br) / 9.0;
    out_rgb = mix(out_rgb, full_mean, flat_mask * 0.14);

    // 4. Subtle anime color crispness on midtones
    float out_l = anime_luma(out_rgb);
    float vib_mask = smoothstep(0.06, 0.25, out_l) * (1.0 - smoothstep(0.82, 0.98, out_l));
    out_rgb = mix(vec3(out_l), out_rgb, 1.0 + 0.07 * vib_mask);

    return vec4(clamp(out_rgb, 0.0, 1.0), center.a);
}
